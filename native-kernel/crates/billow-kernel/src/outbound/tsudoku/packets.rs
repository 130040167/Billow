// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Native Sudoku fragments are independent packed datagrams carrying QUIC.
use super::{codec::Datagrams, Key};
use std::collections::HashMap;

pub(super) const MAX_WIRE: usize = 1400;
const MAX_PENDING: u16 = 32;

struct Partial {
    parts: Vec<Option<Vec<u8>>>,
    received: usize,
}

pub(super) struct Packets {
    outgoing: Datagrams,
    incoming: Datagrams,
    room: usize,
    id: u16,
    pending: HashMap<u16, Partial>,
}

impl Packets {
    pub fn new(up: &Key, down: &Key, entropy: bool, rate: u32) -> Self {
        Self {
            outgoing: Datagrams::new(up, None, entropy, rate),
            incoming: Datagrams::new(up, Some(down), entropy, 0),
            // Reserve the selector, alignment and padder slack.
            room: (MAX_WIRE / 5 * 4 - 7) * 65536 / (65536 + rate as usize),
            id: 0,
            pending: HashMap::new(),
        }
    }

    pub fn encode(&mut self, msg: &[u8]) -> Vec<Vec<u8>> {
        if msg.len() < self.room {
            let mut plain = vec![0];
            plain.extend_from_slice(msg);
            return vec![self.outgoing.encode(&plain)];
        }
        let count = msg.len().div_ceil(self.room - 3);
        if count > 15 {
            return vec![];
        }
        self.id = self.id.wrapping_add(1);
        msg.chunks(msg.len().div_ceil(count))
            .enumerate()
            .map(|(i, chunk)| {
                let mut plain = vec![(count << 4 | i) as u8];
                plain.extend(self.id.to_be_bytes());
                plain.extend_from_slice(chunk);
                self.outgoing.encode(&plain)
            })
            .collect()
    }

    pub fn decode(&mut self, wire: &[u8]) -> Option<Vec<u8>> {
        if wire.len() > MAX_WIRE {
            return None;
        }
        let mut body = self.incoming.decode(wire)?;
        let head = *body.first()?;
        if head == 0 {
            body.remove(0);
            return Some(body);
        }
        let count = (head >> 4) as usize;
        let index = (head & 15) as usize;
        if count < 2 || index >= count || body.len() <= 3 {
            return None;
        }
        let id = u16::from_be_bytes([body[1], body[2]]);
        if !self.pending.contains_key(&id) {
            self.pending.remove(&id.wrapping_sub(MAX_PENDING));
            if self.pending.len() >= MAX_PENDING as usize {
                self.pending.clear()
            }
        }
        let partial = self.pending.entry(id).or_insert_with(|| Partial {
            parts: vec![None; count],
            received: 0,
        });
        if partial.parts.len() != count {
            self.pending.remove(&id);
            return None;
        }
        if partial.parts[index].is_some() {
            return None;
        }
        partial.parts[index] = Some(body.split_off(3));
        partial.received += 1;
        if partial.received < count {
            return None;
        }
        let complete = self.pending.remove(&id)?;
        Some(complete.parts.into_iter().flatten().flatten().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn datagrams_survive_reordering_duplicates_and_unrelated_loss() {
        for entropy in [true, false] {
            for rate in [0, 35542, 65536] {
                let mut p = Packets::new(&[1; 32], &[2; 32], entropy, rate);
                p.incoming = Datagrams::new(&[1; 32], None, entropy, 0);
                let msg: Vec<_> = (0..=255).cycle().take(1452).collect();
                for _ in 0..80 {
                    let lost = p.encode(&msg);
                    assert!(p.decode(&lost[0]).is_none());
                }
                assert!(p.pending.len() <= MAX_PENDING as usize);
                for n in [1, 550, 553, 555, 556, 900, 1113, 1452] {
                    let mut parts = p.encode(&msg[..n]);
                    assert!(parts.iter().all(|b| b.len() <= MAX_WIRE));
                    let first = parts.remove(0);
                    for part in parts.into_iter().rev() {
                        assert!(p.decode(&part).is_none());
                        assert!(p.decode(&part).is_none());
                    }
                    assert_eq!(p.decode(&first).unwrap(), msg[..n]);
                }
                assert!(p.decode(&[1; MAX_WIRE + 1]).is_none());
            }
        }
    }
}
