// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Acknowledge contiguous packets, and tell the peer how many source and
//! repair symbols arrived for each outstanding stripe. Keep out-of-order
//! data bounded even when a peer never advances its advertised base.
use super::{
    codec::{var, Frame, Packet, Repair},
    wire::recover_symbols,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io;

const MAX_STRIPES: usize = 1024;
const MAX_BUFFERED: usize = 16 << 20;
const SPAN: u64 = 1 << 18;

#[derive(Default)]
struct Stripe {
    sources: Vec<Option<Vec<u8>>>,
    repairs: Vec<(u32, Vec<u8>)>,
    count: usize,
    held: usize,
    bytes: usize,
    whole: bool,
}

impl Stripe {
    fn complete(&self) -> bool {
        self.count != 0 && self.held == self.count
    }

    fn insert(&mut self, index: usize, data: Vec<u8>) {
        if self.complete() || (self.count > 0 && index >= self.count) {
            return;
        }
        if self.sources.len() <= index {
            self.sources.resize(index + 1, None);
        }
        if self.sources[index].is_none() {
            self.held += 1;
            self.bytes += data.len();
            self.sources[index] = Some(data);
        }
    }

    fn repair(&mut self, r: Repair) {
        if self.complete()
            || self.sources.len() > r.count
            || self.count != 0 && self.count != r.count
        {
            return;
        }
        if self.count != 0 && self.whole != r.whole {
            if !self.whole {
                return;
            }
            for (_, data) in self.repairs.drain(..) {
                self.bytes -= data.len();
            }
        }
        self.count = r.count;
        self.whole = r.whole;
        self.sources.resize(self.count, None);
        if self.repairs.len() < 2 * self.count + 8
            && self
                .repairs
                .first()
                .is_none_or(|(_, d)| d.len() == r.data.len())
            && !self.repairs.iter().any(|(seed, _)| *seed == r.seed)
        {
            self.bytes += r.data.len();
            self.repairs.push((r.seed, r.data));
        }
    }

    fn recover(&mut self, first: u64) -> Vec<Packet> {
        if self.count == 0 {
            return vec![];
        }
        if self.complete() {
            self.release();
            return vec![];
        }
        let width = if self.whole { 1 } else { 2 };
        let missing = (self.count - self.held) * width;
        if self.repairs.len() < missing || missing > 64 {
            return vec![];
        }
        let mut symbols = if self.whole {
            self.sources.clone()
        } else {
            self.sources
                .iter()
                .flat_map(|data| match data {
                    None => [None, None],
                    Some(d) => {
                        let (a, b) = d.split_at(d.len().div_ceil(2));
                        [Some(a.to_vec()), Some(b.to_vec())]
                    }
                })
                .collect()
        };
        if !recover_symbols(&mut symbols, &self.repairs, false) {
            return vec![];
        }
        let mut packets = Vec::new();
        for (i, symbol) in symbols.chunks(width).enumerate() {
            if self.sources[i].is_some() {
                continue;
            }
            let data = symbol
                .iter()
                .flatten()
                .flatten()
                .copied()
                .collect::<Vec<u8>>();
            let Some(p) = Packet::parse(&data) else {
                return vec![];
            };
            if p.body.len() != data.len() || p.member != Some((first, i)) {
                return vec![];
            }
            packets.push(p);
        }
        self.held = self.count;
        self.release();
        packets
    }

    fn release(&mut self) {
        self.bytes = 0;
        self.sources.clear();
        self.repairs.clear();
    }
}

#[derive(Default)]
pub(super) struct Receiver {
    next: u64,
    base: u64,
    largest: u64,
    seen: BTreeSet<u64>,
    stripes: BTreeMap<u64, Stripe>,
    bytes: usize,
}

impl Receiver {
    fn mark(&mut self, n: u64) -> bool {
        if n < self.next || n - self.base >= SPAN || !self.seen.insert(n) {
            return false;
        }
        self.largest = self.largest.max(n);
        while self.seen.remove(&self.next) {
            self.next += 1;
        }
        true
    }

    fn update(&mut self, first: u64, change: impl FnOnce(&mut Stripe), out: &mut Vec<Frame>) {
        let stripe = self.stripes.entry(first).or_default();
        self.bytes -= stripe.bytes;
        change(stripe);
        let recovered = stripe.recover(first);
        self.bytes += stripe.bytes;
        for packet in recovered {
            if self.mark(packet.number) {
                out.extend(packet.frames);
            }
        }
    }

    pub fn accept(&mut self, p: Packet) -> io::Result<Vec<Frame>> {
        // Reject an impossible span before moving the ACK cursor. Otherwise
        // a discarded packet could acknowledge bytes we never received.
        if p.number.saturating_sub(p.base) >= SPAN {
            return Ok(vec![]);
        }
        if p.base > self.base {
            self.base = p.base;
            if self.next < self.base {
                self.next = self.base;
                while self.seen.first().is_some_and(|n| *n < self.next) {
                    self.seen.pop_first();
                }
                while self.seen.remove(&self.next) {
                    self.next += 1;
                }
            }
            while self
                .stripes
                .first_key_value()
                .is_some_and(|(&n, _)| n < self.base)
            {
                self.bytes -= self.stripes.pop_first().unwrap().1.bytes;
            }
        }
        if !self.mark(p.number) {
            return Ok(vec![]);
        }
        let mut out = p.frames;
        if let Some((first, index)) = p.member.filter(|(first, _)| *first >= self.base) {
            self.update(first, |s| s.insert(index, p.body), &mut out);
        }
        if let Some(r) = p.repair.filter(|r| r.first >= self.base) {
            self.update(r.first, |s| s.repair(r), &mut out);
        }
        if self.stripes.len() > MAX_STRIPES || self.bytes > MAX_BUFFERED {
            return Err(io::Error::other("tsubasa receive window exceeded"));
        }
        Ok(out)
    }

    pub fn report(&self) -> Vec<u8> {
        let mut tally = vec![13];
        var(&mut tally, self.largest);
        // Settle outstanding holes so the peer can start sending repair symbols.
        var(&mut tally, 0);
        var(&mut tally, self.largest + 1 - self.next);
        let count = self.stripes.len().min(16);
        var(
            &mut tally,
            (count * 2 + usize::from(self.stripes.len() > count)) as u64,
        );
        let mut previous = 0;
        for (&first, stripe) in self.stripes.iter().take(count) {
            var(
                &mut tally,
                if previous == 0 {
                    self.largest - first
                } else {
                    first - previous
                },
            );
            previous = first;
            if stripe.complete() {
                var(&mut tally, 0);
            } else {
                var(&mut tally, stripe.held as u64 + 1);
                var(&mut tally, stripe.repairs.len() as u64);
            }
        }
        let mut out = vec![0];
        var(&mut out, tally.len() as u64);
        out.extend(tally);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excessive_span_does_not_advance_or_corrupt_feedback() {
        let mut receiver = Receiver::default();
        receiver
            .accept(Packet {
                number: 1,
                base: 1,
                ..Default::default()
            })
            .unwrap();
        let report = receiver.report();
        assert_eq!(Packet::parse(&report).unwrap().ack, Some(2));
        receiver
            .accept(Packet {
                number: SPAN + 42,
                base: 42,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(receiver.report(), report);
        receiver
            .accept(Packet {
                number: 2,
                base: 1,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(Packet::parse(&receiver.report()).unwrap().ack, Some(3));
    }

    #[test]
    fn late_members_do_not_recreate_retired_stripes() {
        let mut receiver = Receiver::default();
        receiver
            .accept(Packet {
                number: 4,
                base: 3,
                ..Default::default()
            })
            .unwrap();
        receiver
            .accept(Packet {
                number: 3,
                base: 1,
                member: Some((1, 2)),
                body: vec![1; 256],
                frames: vec![Frame::Credit(1, 123)],
                ..Default::default()
            })
            .map(|frames| assert_eq!(frames, [Frame::Credit(1, 123)]))
            .unwrap();
        assert!(receiver.stripes.is_empty());
        assert_eq!(receiver.bytes, 0);
    }
}
