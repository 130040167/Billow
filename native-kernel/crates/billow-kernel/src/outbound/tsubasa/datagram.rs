// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Dedicated DATA and FRAGMENT records, with optional v2 grouped repairs.
//! The datagram sequence space is separate from reliable stream numbering.
//! See Mihomo Alpha 4629332 transport/tsubasa/datagram{,_group,_order}.go.
use super::{
    codec::{self, Frame},
    wire,
};
use crate::proxies::tsubasa::Packets;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Duration,
};
use tokio::time::Instant;

const DATA: u8 = 1;
const FRAGMENT: u8 = 2;
const SOURCE: u8 = 7;
const REPAIR: u8 = 8;
const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 4 << 20;
pub(super) const MAX_DATAGRAM: usize = 65507;
const EXPIRE: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Encoder {
    options: Packets,
    bytes: usize,
    sequence: u32,
    generation: u32,
    symbols: Vec<Vec<u8>>,
    start: Option<Instant>,
}

impl Encoder {
    pub fn new(options: Packets) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn encode(&mut self, token: u32, id: u64, data: &[u8], budget: usize) -> Vec<Vec<u8>> {
        let fec = self.options.fec;
        let mut payload = vec![1];
        payload.extend_from_slice(&token.to_be_bytes());
        codec::var(&mut payload, id);
        payload.extend_from_slice(data);
        let budget = if fec { budget - 15 } else { budget };
        let split = payload.len() + 7 > budget;
        // Preserve the peer's QUIC path MTU discovery behavior.
        if split && data.len() > 1200 && data[0] & 0x40 != 0 {
            return Vec::new();
        }
        let seq = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        let mut packets = Vec::new();
        let chunk = budget - if split { 13 } else { 7 };
        for (i, part) in payload.chunks(chunk).enumerate() {
            let mut frame = Vec::with_capacity(part.len() + 13);
            if split {
                frame.push(FRAGMENT);
                frame.extend_from_slice(&(seq as u16).to_be_bytes());
                frame.extend_from_slice(&seq.to_be_bytes());
                for n in [i * chunk, payload.len(), part.len()] {
                    frame.extend_from_slice(&(n as u16).to_be_bytes());
                }
            } else {
                frame.push(DATA);
                frame.extend_from_slice(&(part.len() as u16).to_be_bytes());
                frame.extend_from_slice(&seq.to_be_bytes());
            }
            frame.extend_from_slice(part);
            if fec {
                self.start.get_or_insert_with(Instant::now);
                let mut source = self.header(SOURCE);
                source.extend_from_slice(&frame);
                packets.push(source);
                self.bytes += frame.len();
                self.symbols.push(frame);
                if self.symbols.len() == self.options.group || self.bytes >= MAX_BYTES {
                    packets.extend(self.finish());
                }
            } else {
                packets.push(frame);
            }
        }
        packets
    }

    fn header(&self, kind: u8) -> Vec<u8> {
        let mut data = vec![kind];
        data.extend_from_slice(&self.generation.to_be_bytes());
        data.extend_from_slice(&(self.symbols.len() as u16).to_be_bytes());
        data
    }

    fn finish(&mut self) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        for _ in 0..self.options.repairs.min(self.symbols.len()) {
            let seed = rand::random();
            let parity = wire::encode_repair(&self.symbols, seed, true);
            let mut data = self.header(REPAIR);
            data.extend_from_slice(&(parity.len() as u16).to_be_bytes());
            data.extend_from_slice(&seed.to_be_bytes());
            data.extend(parity);
            packets.push(data);
        }
        self.start = None;
        self.generation = self.generation.wrapping_add(1);
        self.symbols.clear();
        self.bytes = 0;
        packets
    }

    pub fn pending_flush(&self) -> bool {
        self.start.is_some()
    }

    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        if self
            .start
            .is_some_and(|t| t.elapsed() >= self.options.flush)
        {
            self.finish()
        } else {
            Vec::new()
        }
    }
}

struct Assembly {
    at: Instant,
    data: Vec<u8>,
    ranges: BTreeMap<usize, usize>,
    used: usize,
}

impl Assembly {
    fn add(&mut self, total: usize, start: usize, data: &[u8]) -> bool {
        let end = start + data.len();
        if data.is_empty()
            || end > total
            || total != self.data.len()
            || self.ranges.len() >= 256
            || self
                .ranges
                .range(..end)
                .next_back()
                .is_some_and(|(_, &last)| last > start)
        {
            return false;
        }
        self.data[start..end].copy_from_slice(data);
        self.ranges.insert(start, end);
        self.used += data.len();
        self.used == total
    }
}

struct Group {
    at: Instant,
    symbols: Vec<Option<Vec<u8>>>,
    repairs: Vec<(u32, Vec<u8>)>,
    count: Option<usize>,
    held: usize,
    bytes: usize,
}

impl Group {
    fn new() -> Self {
        Self {
            at: Instant::now(),
            symbols: Vec::new(),
            repairs: Vec::new(),
            count: None,
            held: 0,
            bytes: 0,
        }
    }

    fn add(&mut self, kind: u8, index: usize, body: &[u8]) -> Option<Vec<Vec<u8>>> {
        let mut output = vec![];
        if kind == SOURCE {
            if index >= self.count.unwrap_or(1024) || body.is_empty() {
                return None;
            }
            if self.symbols.len() <= index {
                self.symbols.resize(index + 1, None);
            }
            if self.symbols[index].is_some() {
                return None;
            }
            self.symbols[index] = Some(body.to_vec());
            self.bytes += body.len();
            self.held += 1;
            output.push(body.to_vec());
        } else {
            let size = word(body)?;
            let seed = dword(&body[2..])?;
            let data = body.get(6..6 + size)?;
            if size < 2
                || !(1..=1024).contains(&index)
                || self.symbols.len() > index
                || self.count.is_some_and(|n| n != index)
                || self.repairs.len() >= 64
                || self
                    .repairs
                    .iter()
                    .any(|(s, p)| *s == seed || p.len() != size)
            {
                return None;
            }
            self.count = Some(index);
            self.symbols.resize(index, None);
            self.repairs.push((seed, data.to_vec()));
            self.bytes += data.len();
        }
        if let Some(n) = self.count {
            let missing = n - self.held;
            if missing > 0 && missing <= self.repairs.len() {
                let mut reconstructed = self.symbols.clone();
                if wire::recover_symbols(&mut reconstructed, &self.repairs, true) {
                    for (old, data) in self.symbols.iter().zip(reconstructed) {
                        if old.is_none() {
                            output.extend(data);
                        }
                    }
                    self.held = n;
                }
            }
        }
        Some(output)
    }
}

fn word(b: &[u8]) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(..2)?.try_into().ok()?) as usize)
}

fn dword(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

#[derive(Default)]
pub(super) struct Decoder {
    options: Packets,
    // Non-overlapping half-open ranges. A single jump across the entire
    // sequence space only inserts one range, irrespective of its size.
    gaps: BTreeMap<u64, (u64, Instant)>,

    arrivals: BTreeSet<(Instant, u64)>,
    fragments: HashMap<(u32, u16), Assembly>,
    groups: HashMap<u32, Group>,
    // Completed generations can receive extra parity or a late original.
    // A direct-mapped history bounds memory even when IDs jump or wrap.
    finished: Vec<Option<u32>>,
    memory: usize,
    next: u64,
    waiting: BTreeMap<u64, (Instant, Vec<u8>)>,
    delayed: usize,
}

impl Decoder {
    pub fn new(options: Packets) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    fn gap(&self, n: u64) -> Option<(u64, u64, Instant)> {
        let (&start, &(end, at)) = self.gaps.range(..=n).next_back()?;
        (n < end
            && self.next - n <= 4 * self.options.depth as u64
            && at.elapsed() <= Duration::from_secs(1))
        .then_some((start, end, at))
    }

    fn skip(&mut self, end: u64) {
        if end <= self.next {
            return;
        }
        self.gaps.insert(self.next, (end, Instant::now()));
        self.next = end;
        let low = end.saturating_sub(4 * self.options.depth as u64);
        while self
            .gaps
            .first_key_value()
            .is_some_and(|(_, (to, at))| *to <= low || at.elapsed() > Duration::from_secs(1))
        {
            self.gaps.pop_first();
        }
    }

    pub fn receive(&mut self, kind: u8, b: &[u8]) {
        match kind {
            DATA | FRAGMENT => {
                self.message(kind, b);
            }
            SOURCE | REPAIR => {
                self.protected(kind, b);
            }
            _ => {}
        }
    }

    fn protected(&mut self, kind: u8, b: &[u8]) -> Option<()> {
        let id = dword(b)?;
        let index = word(&b[4..])?;
        let slot = id as usize % (MAX_ENTRIES * 4);
        if self.finished.get(slot) == Some(&Some(id)) {
            return None;
        }
        if self.memory + b.len() > MAX_BYTES
            || self.groups.len() >= MAX_ENTRIES && !self.groups.contains_key(&id)
        {
            return None;
        }
        let group = self.groups.entry(id).or_insert_with(Group::new);
        let old = group.bytes;
        let output = group.add(kind, index, &b[6..])?;
        self.memory += group.bytes - old;
        if group.count == Some(group.held) {
            self.memory -= group.bytes;
            self.groups.remove(&id);
            if self.finished.is_empty() {
                self.finished.resize(MAX_ENTRIES * 4, None);
            }
            self.finished[slot] = Some(id);
        }
        for record in output {
            if let Some((&tag, data)) = record.split_first() {
                self.message(tag & 63, data);
            }
        }
        Some(())
    }

    fn message(&mut self, kind: u8, b: &[u8]) -> Option<()> {
        let tag = word(b)?;
        let sequence = dword(&b[2..])?;
        // Extend the 32-bit packet sequence around our current receive cursor.
        let delta = sequence.wrapping_sub(self.next as u32) as i32;
        let n = self.next.checked_add_signed(i64::from(delta))?;
        if n < self.next && self.gap(n).is_none() {
            return None;
        }
        if self.waiting.contains_key(&n) {
            return None;
        }
        let data = match kind {
            DATA => b.get(6..6 + tag)?.to_vec(),
            FRAGMENT => {
                let start = word(&b[6..])?;
                let total = word(&b[8..])?;
                let len = word(&b[10..])?;
                let data = b.get(12..12 + len)?;
                let key = (sequence, tag as u16);
                if !self.fragments.contains_key(&key) {
                    if total == 0
                        || self.memory + total > MAX_BYTES
                        || self.fragments.len() >= MAX_ENTRIES
                    {
                        return None;
                    }
                    self.memory += total;
                    self.fragments.insert(
                        key,
                        Assembly {
                            at: Instant::now(),
                            data: vec![0; total],
                            ranges: BTreeMap::new(),
                            used: 0,
                        },
                    );
                }
                if !self.fragments.get_mut(&key)?.add(total, start, data) {
                    return None;
                }
                self.memory -= total;
                self.fragments.remove(&key)?.data
            }
            _ => return None,
        };
        if self.delayed + data.len() > MAX_BYTES || self.waiting.len() > self.options.depth {
            return None;
        }
        self.delayed += data.len();
        let now = Instant::now();
        self.arrivals.insert((now, n));
        self.waiting.insert(n, (now, data));
        Some(())
    }

    pub fn pending_release(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub fn release(&mut self) -> Vec<(u32, Frame)> {
        let mut out = Vec::new();
        let floor = self
            .waiting
            .last_key_value()
            .map_or(0, |(&n, _)| n.saturating_sub(self.options.depth as u64 - 1));
        while let Some((&number, _)) = self.waiting.first_key_value() {
            if number > self.next
                && number > floor
                && self.options.reorder
                && self
                    .arrivals
                    .first()
                    .is_some_and(|(t, _)| t.elapsed() < self.options.hold)
            {
                self.skip(floor);
                break;
            }
            let (_, (at, data)) = self.waiting.pop_first().unwrap();
            self.delayed -= data.len();
            self.arrivals.remove(&(at, number));
            if number < self.next {
                let Some((start, end, skipped)) = self.gap(number) else {
                    continue;
                };
                self.gaps.remove(&start);
                if start < number {
                    self.gaps.insert(start, (number, skipped));
                }
                if number + 1 < end {
                    self.gaps.insert(number + 1, (end, skipped));
                }
            } else {
                self.skip(number);
                self.next = number + 1;
            }
            if let Some(datagram) = codec::parse_datagram(&data) {
                out.push(datagram);
            }
        }
        out
    }

    pub fn expire(&mut self) {
        self.fragments.retain(|_, v| {
            if v.at.elapsed() < EXPIRE {
                return true;
            }
            self.memory -= v.data.len();
            false
        });
        self.groups.retain(|_, v| {
            if v.at.elapsed() < EXPIRE {
                return true;
            }
            self.memory -= v.bytes;
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tsubasa_recovers_lost_and_reordered_fragments_once() {
        let mut encoder = Encoder::new(Packets {
            fec: true,
            ..Default::default()
        });
        let mut receiver = Decoder::default();
        let data = vec![0x22; 8192];
        let mut frames = encoder.encode(123, 3, &data, 1350);
        let delayed = frames.remove(1);
        frames.extend(encoder.finish());
        for frame in frames.iter().rev() {
            receiver.receive(frame[0], &frame[1..]);
        }
        assert_eq!(receiver.release(), [(123, Frame::Datagram(3, data))]);
        receiver.receive(delayed[0], &delayed[1..]);
        assert!(receiver.release().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn tsubasa_expires_incomplete_or_overlapping_fragments_and_releases_later_packets() {
        let mut encoder = Encoder::default();
        let mut receiver = Decoder::default();
        let mut frames = encoder.encode(2, 5, &vec![0; 9000], 1300);
        frames[1][7..9].copy_from_slice(&1u16.to_be_bytes());
        for f in frames {
            receiver.receive(f[0], &f[1..]);
        }
        for f in encoder.encode(2, 5, b"ok", 1300) {
            receiver.receive(f[0], &f[1..]);
        }
        assert!(receiver.release().is_empty());
        tokio::time::advance(Packets::default().hold).await;
        assert_eq!(
            receiver.release(),
            [(2, Frame::Datagram(5, b"ok".to_vec()))]
        );
        assert!(receiver.memory > 0);
        tokio::time::advance(EXPIRE).await;
        receiver.expire();
        assert_eq!(receiver.memory, 0);
    }

    #[test]
    fn tsubasa_rejects_truncated_records_and_roundtrips_maximum_datagram() {
        let mut tx = Encoder::default();
        let mut rx = Decoder::default();
        let payload = vec![0; MAX_DATAGRAM];
        let frames = tx.encode(123, 27, &payload, 450);
        for f in frames.iter().rev() {
            for n in 1..f.len().min(16) {
                rx.receive(f[0], &f[1..n]);
            }
            rx.receive(f[0], &f[1..]);
        }
        assert_eq!(rx.release(), [(123, Frame::Datagram(27, payload))]);
        assert_eq!(rx.memory, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn reorder_deadline_accepts_a_late_frame_once_and_wraps_sequence() {
        let mut tx = Encoder {
            sequence: u32::MAX,
            ..Default::default()
        };
        let mut rx = Decoder {
            next: u64::from(u32::MAX),
            ..Default::default()
        };
        let late = tx.encode(5, 9, b"late", 1200).pop().unwrap();
        let first = tx.encode(5, 9, b"first", 1200).pop().unwrap();
        rx.receive(first[0], &first[1..]);
        assert!(rx.release().is_empty());
        tokio::time::advance(Duration::from_millis(41)).await;
        assert_eq!(rx.release(), [(5, Frame::Datagram(9, b"first".to_vec()))]);
        rx.receive(late[0], &late[1..]);
        assert_eq!(rx.release(), [(5, Frame::Datagram(9, b"late".to_vec()))]);
        rx.receive(late[0], &late[1..]);
        assert!(rx.release().is_empty());
        assert!(rx.gaps.is_empty());
        assert!(rx.arrivals.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn custom_depth_expires_old_gaps_and_disabled_reordering_does_not_wait() {
        for (depth, reorder) in [(2, true), (256, false)] {
            let mut tx = Encoder::default();
            let mut rx = Decoder::new(Packets {
                depth,
                reorder,
                ..Default::default()
            });
            let lost = tx.encode(3, 5, b"lost", 1200).pop().unwrap();
            for _ in 0..2 {
                let frame = tx.encode(3, 5, b"ok", 1200).pop().unwrap();
                rx.receive(frame[0], &frame[1..]);
                if !reorder {
                    assert_eq!(rx.release().len(), 1);
                }
            }
            if reorder {
                assert_eq!(rx.release().len(), 2);
            }
            tokio::time::advance(Duration::from_secs(2)).await;
            rx.receive(lost[0], &lost[1..]);
            assert!(rx.release().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn grouped_repairs_follow_size_and_flush_settings() {
        let mut tx = Encoder::new(Packets {
            fec: true,
            group: 3,
            repairs: 2,
            flush: Duration::from_millis(12),
            ..Default::default()
        });
        for count in [1, 1, 3, 1, 1] {
            assert_eq!(tx.encode(4, 1, b"msg", 1000).len(), count);
        }
        assert!(tx.flush().is_empty());
        tokio::time::advance(Duration::from_millis(12)).await;
        assert_eq!(tx.flush().len(), 2);
        assert_eq!(tx.bytes, 0);
        assert!(tx.flush().is_empty());
    }

    #[test]
    fn extra_repairs_and_late_originals_never_reopen_completed_generations() {
        let mut tx = Encoder::new(Packets {
            fec: true,
            group: 2,
            repairs: 2,
            ..Default::default()
        });
        let mut rx = Decoder::default();
        for _ in 0..1025 {
            let first = tx.encode(9, 1, b"one", 1280);
            for frame in first
                .iter()
                .chain(tx.encode(9, 1, b"two", 1280).iter())
                .chain(&first)
            {
                rx.receive(frame[0], &frame[1..]);
            }
            assert_eq!(rx.release().len(), 2);
            assert!(rx.groups.is_empty());
            assert_eq!(rx.memory, 0);
        }
    }

    #[test]
    fn recovers_a_missing_source_in_a_large_group() {
        let mut tx = Encoder::new(Packets {
            fec: true,
            group: 1024,
            ..Default::default()
        });
        let mut rx = Decoder::new(Packets {
            depth: 2048,
            ..Default::default()
        });
        for n in 0..1024u32 {
            let frames = tx.encode(1, 1, &n.to_be_bytes(), 1280);
            if n != 8 {
                for frame in frames {
                    rx.receive(frame[0], &frame[1..]);
                }
            }
        }
        let received = rx.release();
        assert_eq!(received.len(), 1024);
        assert_eq!(
            received[8],
            (1, Frame::Datagram(1, 8u32.to_be_bytes().to_vec()))
        );
    }
}
