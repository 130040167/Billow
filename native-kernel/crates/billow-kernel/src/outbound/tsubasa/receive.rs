// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@341c0dd. See native-kernel/THIRD_PARTY_NOTICES.md.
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
const STRIPE_SPAN: u64 = 1024;
// Account for both the equation row and its payload. A normal MTU can
// require 512 half-symbols after a burst loss. Don't allow jumbo datagrams
// and a maximum-sized matrix to multiply the cost without bound.
const MAX_DECODE_WORK: u64 = 512 << 20;
static LARGE_DECODES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Default)]
struct Stripe {
    lane: Option<(u8, bool)>,
    end: Option<u64>,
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
            || self.count != 0 && (self.count != r.count || self.end != Some(r.last + 1))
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
        self.end = Some(r.last + 1);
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

    fn decode_work(&self) -> Option<u64> {
        let width = if self.whole { 1 } else { 2 };
        let missing = (self.count - self.held) * width;
        if missing == 0 || self.repairs.len() < missing {
            return None;
        }
        let row = self.repairs[0].1.len() + missing;
        Some(row as u64 * missing as u64 * (self.count * width) as u64)
    }

    fn recover(&mut self, first: u64) -> Vec<Packet> {
        let width = if self.whole { 1 } else { 2 };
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
            if p.body.len() != data.len()
                || p.member != Some((first, i))
                || self.end.is_some_and(|end| p.number >= end)
            {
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
        self.sources = Vec::new();
        self.repairs = Vec::new();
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
        if n < self.next || n - self.base >= SPAN {
            return false;
        }
        self.largest = self.largest.max(n);
        if n != self.next {
            return self.seen.insert(n);
        }
        self.next += 1;
        while self.seen.remove(&self.next) {
            self.next += 1;
        }
        true
    }

    async fn update(
        &mut self,
        first: u64,
        change: impl FnOnce(&mut Stripe),
        out: &mut Vec<Frame>,
    ) -> io::Result<()> {
        let stripe = self.stripes.entry(first).or_default();
        let before = (
            stripe.held,
            stripe.repairs.len(),
            stripe.whole,
            stripe.count,
        );
        let old_bytes = stripe.bytes;
        change(stripe);
        if before
            == (
                stripe.held,
                stripe.repairs.len(),
                stripe.whole,
                stripe.count,
            )
        {
            return Ok(());
        }
        let recovered = if stripe.complete() {
            stripe.release();
            Vec::new()
        } else if stripe.count == 0 {
            Vec::new()
        } else {
            match stripe.decode_work() {
                None => Vec::new(),
                Some(work) if work > MAX_DECODE_WORK => {
                    return Err(io::Error::other("tsubasa repair exceeds decode budget"));
                }
                Some(work) if work > 4 << 20 => {
                    // Keep CPU-intensive loss recovery off the I/O executor.
                    // Hold the permit through cancellation of the session.
                    let permit = LARGE_DECODES.acquire().await.map_err(io::Error::other)?;
                    let mut group = std::mem::take(stripe);
                    let (group, packets) = tokio::task::spawn_blocking(move || {
                        let _permit = permit;
                        let packets = group.recover(first);
                        (group, packets)
                    })
                    .await
                    .map_err(io::Error::other)?;
                    *stripe = group;
                    packets
                }
                Some(_) => stripe.recover(first),
            }
        };
        self.bytes = self.bytes - old_bytes + stripe.bytes;
        for packet in recovered {
            if self.mark(packet.number) {
                out.extend(packet.frames);
            }
        }
        Ok(())
    }

    // A new original stripe closes the previous one of the same kind on
    // this path. A copy received via a different path cannot do that.
    fn boundary(&mut self, first: u64, lane: (u8, bool)) {
        if self.stripes.get(&first).is_some_and(|s| s.lane.is_some()) {
            return;
        }
        if let Some((_, older)) = self
            .stripes
            .range_mut(..first)
            .rev()
            .find(|(_, s)| s.lane == Some(lane))
        {
            older.end = Some(older.end.map_or(first, |end| end.min(first)));
        }
        let end = self
            .stripes
            .range(first + 1..)
            .find(|(_, s)| s.lane == Some(lane))
            .map(|(&n, _)| n);
        let stripe = self.stripes.entry(first).or_default();
        stripe.lane = Some(lane);
        if stripe.end.is_none() {
            stripe.end = end;
        }
    }

    fn retire(&mut self) {
        // The sender can lag behind our contiguous ACK for many stripes.
        // A known end, or the protocol's maximum stripe span, proves that
        // no pending gap can still need these symbols.
        while self.stripes.first_key_value().is_some_and(|(&first, s)| {
            first < self.base
                || first + STRIPE_SPAN <= self.next
                || s.end.is_some_and(|end| end <= self.next)
        }) {
            self.bytes -= self.stripes.pop_first().unwrap().1.bytes;
        }
    }

    fn fits(&self, p: &Packet) -> bool {
        // Reserve space for recovery of the oldest gap. Reject a future
        // packet *before* marking it, so it can be retransmitted unchanged.
        let mut extra = 0;
        let mut bytes = self.bytes;
        let mut head = false;
        if let Some((first, _)) = p.member.filter(|(first, _)| *first >= self.base) {
            extra += usize::from(!self.stripes.contains_key(&first));
            bytes += p.body.len();
            head = first <= self.next;
        }
        if let Some(r) = p
            .repair
            .as_ref()
            .filter(|r| r.first >= self.base && r.last >= self.next)
        {
            extra += usize::from(!self.stripes.contains_key(&r.first));
            bytes += r.data.len();
            head |= r.first <= self.next;
        }
        if bytes == self.bytes && extra == 0 {
            return true;
        }
        let (slots, space) = if head {
            (MAX_STRIPES, MAX_BUFFERED)
        } else {
            (MAX_STRIPES - 1, MAX_BUFFERED - (1 << 20))
        };
        self.stripes.len() + extra <= slots && bytes <= space
    }

    pub async fn accept_on(&mut self, p: Packet, path: u8) -> io::Result<Vec<Frame>> {
        // A stand-alone repair may arrive after the entire receive window
        // has filled. Apply it only to an existing gap, without acknowledging
        // its own number or letting an out-of-window packet advance the base.
        let outside = p.number.saturating_sub(self.base.max(p.base)) >= SPAN;
        if outside
            && (p.base > self.base
                || p.member.is_some()
                || !p.frames.is_empty()
                || !p.repair.as_ref().is_some_and(|r| {
                    r.first >= self.base
                        && r.first <= self.largest
                        && r.last >= self.next
                        && r.last - self.base < SPAN
                }))
        {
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
            self.retire();
        }
        if !self.fits(&p) || (!outside && !self.mark(p.number)) {
            return Ok(vec![]);
        }
        let mut out = p.frames;
        if let Some((first, index)) = p.member.filter(|(first, _)| *first >= self.base) {
            if !p.copied {
                self.boundary(first, (path, p.brief));
            }
            self.update(first, |s| s.insert(index, p.body), &mut out)
                .await?;
        }
        if let Some(r) = p
            .repair
            .filter(|r| r.first >= self.base && r.last >= self.next)
        {
            self.update(r.first, |s| s.repair(r), &mut out).await?;
        }
        self.retire();
        if self.stripes.len() > MAX_STRIPES || self.bytes > MAX_BUFFERED {
            return Err(io::Error::other("tsubasa receive window exceeded"));
        }
        Ok(out)
    }

    #[cfg(test)]
    async fn accept(&mut self, p: Packet) -> io::Result<Vec<Frame>> {
        self.accept_on(p, 0).await
    }

    pub fn report(&self) -> Vec<u8> {
        let mut tally = vec![13];
        var(&mut tally, self.largest);
        // Settle outstanding holes so the peer can start sending repair symbols.
        var(&mut tally, 0);
        var(&mut tally, (self.largest + 1).saturating_sub(self.next));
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

    fn original(n: u64) -> Packet {
        Packet {
            number: n,
            base: 1,
            member: Some((n, 0)),
            body: vec![42; 32],
            frames: vec![Frame::Credit(1, n)],
            ..Default::default()
        }
    }

    fn ack(receiver: &Receiver) -> u64 {
        Packet::parse(&receiver.report()).unwrap().ack.unwrap()
    }

    #[tokio::test]
    async fn burst_loss_recovers_more_than_64_half_symbols_without_blocking_other_sessions() {
        use super::super::wire::{encode_repair, repair_seed};
        // 40 lost packets require 80 half-symbols. The payload size also
        // exercises the blocking pool on a single-threaded network runtime.
        let mut rx = Receiver::default();
        let mut originals = Vec::new();
        let mut symbols = Vec::new();
        for i in 0..48_u8 {
            let mut body = vec![i + 1, i];
            let frame = Frame::Data(1, u64::from(i) * 1201, vec![i; 1201], false);
            frame.encode(&mut body);
            body.extend([11, i, i]);
            let (a, b) = body.split_at(body.len().div_ceil(2));
            symbols.extend([a.to_vec(), b.to_vec()]);
            if (4..44).contains(&i) {
                originals.push(frame);
            } else {
                let packet = Packet::parse(&body).unwrap();
                assert_eq!(rx.accept(packet).await.unwrap(), [frame]);
            }
        }
        assert_eq!(ack(&rx), 5);
        for index in 0..84 {
            let seed = repair_seed(index);
            let number = 49 + u64::from(index);
            let packet = Packet {
                number,
                base: 1,
                repair: Some(Repair {
                    first: 1,
                    last: 48,
                    count: 48,
                    whole: false,
                    seed,
                    data: encode_repair(&symbols, seed, false),
                }),
                ..Default::default()
            };
            let frames = rx.accept(packet).await.unwrap();
            if !frames.is_empty() {
                assert_eq!(frames, originals);
                assert_eq!(ack(&rx), number + 1);
                assert_eq!(rx.bytes, 0);
                assert!(rx.stripes.is_empty());
                return;
            }
            assert_eq!(ack(&rx), 5);
        }
        panic!("burst was not recovered");
    }

    #[test]
    fn decode_budget_accounts_for_repair_payload_size() {
        let mut stripe = Stripe {
            count: 256,
            repairs: vec![(0, vec![0; 730]); 512],
            ..Default::default()
        };
        assert!(stripe.decode_work().unwrap() <= MAX_DECODE_WORK);
        stripe.repairs[0].1.resize(32 << 10, 0);
        assert!(stripe.decode_work().unwrap() > MAX_DECODE_WORK);
    }

    #[tokio::test]
    async fn contiguous_stripes_are_retired_even_when_the_sender_base_lags() {
        let mut rx = Receiver::default();
        for n in 1..=2 * MAX_STRIPES as u64 + 1 {
            assert_eq!(rx.accept(original(n)).await.unwrap(), [Frame::Credit(1, n)]);
            assert_eq!(ack(&rx), n + 1);
            assert_eq!(rx.stripes.len(), 1);
            assert_eq!(rx.bytes, 32);
        }
    }

    #[tokio::test]
    async fn only_originals_on_the_same_path_and_lane_close_a_stripe() {
        let mut rx = Receiver::default();
        rx.accept(original(1)).await.unwrap();
        rx.accept_on(original(2), 1).await.unwrap();
        rx.accept(Packet {
            brief: true,
            ..original(3)
        })
        .await
        .unwrap();
        rx.accept(Packet {
            copied: true,
            ..original(4)
        })
        .await
        .unwrap();
        assert_eq!(rx.stripes[&1].end, None);
        rx.accept(original(7)).await.unwrap();
        assert_eq!(rx.stripes[&1].end, Some(7));
        assert_eq!(ack(&rx), 5);
        rx.accept(original(6)).await.unwrap();
        assert_eq!(rx.stripes[&1].end, Some(6));
        assert_eq!(rx.stripes[&6].end, Some(7));
        assert_eq!(ack(&rx), 5);
        rx.accept_on(original(5), 1).await.unwrap();
        assert_eq!(ack(&rx), 8);
        assert!(!rx.stripes.contains_key(&1));
        assert!(!rx.stripes.contains_key(&2));
    }

    #[tokio::test]
    async fn full_table_leaves_room_for_the_gap_and_never_acks_discarded_data() {
        let mut rx = Receiver::default();
        let last = MAX_STRIPES as u64;
        for n in 2..=last {
            assert_eq!(rx.accept(original(n)).await.unwrap(), [Frame::Credit(1, n)]);
        }
        assert_eq!(rx.stripes.len(), MAX_STRIPES - 1);
        assert!(rx.accept(original(last + 1)).await.unwrap().is_empty());
        assert_eq!(ack(&rx), 1);
        assert_eq!(rx.accept(original(1)).await.unwrap(), [Frame::Credit(1, 1)]);
        assert_eq!(ack(&rx), last + 1);
        assert_eq!(rx.stripes.len(), 1);
        assert_eq!(rx.bytes, 32);
        assert_eq!(
            rx.accept(original(last + 1)).await.unwrap(),
            [Frame::Credit(1, last + 1)]
        );
        assert_eq!(ack(&rx), last + 2);
    }

    #[tokio::test]
    async fn byte_limit_keeps_headroom_and_reopens_after_filling_the_gap() {
        let mut rx = Receiver::default();
        let size = 32 << 10;
        let last = ((MAX_BUFFERED - (1 << 20)) / size) as u64 + 1;
        for n in 2..=last {
            // Copies cannot establish the next stripe boundary.
            rx.accept(Packet {
                copied: true,
                body: vec![0; size],
                ..original(n)
            })
            .await
            .unwrap();
        }
        assert_eq!(rx.bytes, MAX_BUFFERED - (1 << 20));
        assert!(rx.accept(original(last + 1)).await.unwrap().is_empty());
        assert_eq!(ack(&rx), 1);
        rx.accept(original(1)).await.unwrap();
        assert_eq!(ack(&rx), last + 1);
        assert!(rx.bytes <= MAX_BUFFERED);
        let next = Packet {
            base: last + 1,
            ..original(last + 1)
        };
        assert_eq!(rx.accept(next).await.unwrap(), [Frame::Credit(1, last + 1)]);
        assert_eq!(ack(&rx), last + 2);
        assert_eq!(rx.bytes, 32);
    }

    #[tokio::test]
    async fn standalone_repair_can_fill_the_oldest_gap_from_beyond_the_window() {
        use super::super::wire::{encode_repair, repair_seed};
        let mut rx = Receiver::default();
        for n in 2..=MAX_STRIPES as u64 {
            rx.accept(original(n)).await.unwrap();
        }
        let repair = || {
            let mut data = vec![1, 0];
            Frame::Credit(1, 123).encode(&mut data);
            data.extend([11, 0, 0]);
            let seed = repair_seed(0);
            Packet {
                number: SPAN + 1,
                base: 1,
                repair: Some(Repair {
                    first: 1,
                    last: 1,
                    count: 1,
                    whole: true,
                    seed,
                    data: encode_repair(&[data], seed, false),
                }),
                ..Default::default()
            }
        };
        let before = rx.report();
        for invalid in [
            Packet {
                frames: vec![Frame::Credit(1, 999)],
                ..repair()
            },
            Packet {
                member: Some((SPAN + 1, 0)),
                ..repair()
            },
        ] {
            assert!(rx.accept(invalid).await.unwrap().is_empty());
            assert_eq!(rx.report(), before);
        }
        assert_eq!(rx.accept(repair()).await.unwrap(), [Frame::Credit(1, 123)]);
        assert_eq!(ack(&rx), MAX_STRIPES as u64 + 1);
        assert_eq!(rx.largest, MAX_STRIPES as u64);
        assert!(rx.seen.is_empty());
        assert!(rx.accept(repair()).await.unwrap().is_empty());
        assert_eq!(rx.bytes, 32);
    }

    #[tokio::test]
    async fn excessive_span_does_not_advance_or_corrupt_feedback() {
        let mut receiver = Receiver::default();
        receiver
            .accept(Packet {
                number: 1,
                base: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        let report = receiver.report();
        assert_eq!(Packet::parse(&report).unwrap().ack, Some(2));
        receiver
            .accept(Packet {
                number: SPAN + 42,
                base: 42,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(receiver.report(), report);
        receiver
            .accept(Packet {
                number: 2,
                base: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(Packet::parse(&receiver.report()).unwrap().ack, Some(3));
    }

    #[tokio::test]
    async fn late_members_do_not_recreate_retired_stripes() {
        let mut receiver = Receiver::default();
        receiver
            .accept(Packet {
                number: 4,
                base: 3,
                ..Default::default()
            })
            .await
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
            .await
            .map(|frames| assert_eq!(frames, [Frame::Credit(1, 123)]))
            .unwrap();
        assert!(receiver.stripes.is_empty());
        assert_eq!(receiver.bytes, 0);
    }
}
