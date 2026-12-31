// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Sudoku v2 wire tables and byte layouts.
mod ascii;
mod packed;
pub(super) use ascii::Ascii;
pub(super) use packed::{Datagrams, Packed};

use super::Key;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::sync::LazyLock;

static GRIDS: LazyLock<Vec<[u8; 16]>> = LazyLock::new(|| {
    // Both versions enumerate solutions in lexicographic order. V2 numbers
    // cells from zero instead of one.
    crate::outbound::sudoku::table::all_grids()
        .into_iter()
        .map(|g| g.map(|v| v - 1))
        .collect()
});

pub(super) fn mac(key: &Key, parts: &[&[u8]]) -> Key {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts 32 bytes");
    for part in parts {
        m.update(part);
    }
    m.finalize().into_bytes().into()
}

/// Table construction uses a protocol-defined deterministic HMAC stream.
struct Draw {
    key: Key,
    counter: u64,
    block: Key,
    pos: usize,
}

impl Draw {
    fn new(key: &Key, label: &[u8]) -> Self {
        Self {
            key: mac(key, &[label]),
            counter: 0,
            block: [0; 32],
            pos: 32,
        }
    }

    fn below(&mut self, n: usize) -> usize {
        let limit = (1u64 << 32) / n as u64 * n as u64;
        loop {
            if self.pos == 32 {
                self.block = mac(&self.key, &[&self.counter.to_be_bytes()]);
                self.counter += 1;
                self.pos = 0;
            }
            let nbytes = &self.block[self.pos..self.pos + 4];
            self.pos += 4;
            let draw = u32::from_be_bytes(nbytes.try_into().unwrap());
            if u64::from(draw) < limit {
                return draw as usize % n;
            }
        }
    }

    fn permutation(mut self) -> Mapping {
        let mut grid = std::array::from_fn(|i| i as u16);
        for i in (1..288).rev() {
            grid.swap(i, self.below(i + 1))
        }
        let mut byte = [None; 288];
        for (b, &g) in grid[..256].iter().enumerate() {
            byte[g as usize] = Some(b as u8)
        }
        Mapping { grid, byte }
    }
}

struct Mapping {
    grid: [u16; 288],
    byte: [Option<u8>; 288],
}

/// One random padding position per window of 1/rate symbols. Forced
/// alignment counts toward the next window, up to one pad of debt.
struct Padder {
    rate: i64,
    credit: i64,
    next: i64,
}

impl Padder {
    fn new(rate: u32) -> Self {
        Self {
            rate: i64::from(rate),
            credit: 0,
            next: 1 + i64::from(rand::random::<u16>()),
        }
    }
    fn data(&mut self) {
        self.credit += self.rate
    }
    fn due(&self) -> bool {
        self.credit >= self.next
    }
    fn spend(&mut self, x: u16) {
        self.credit = (self.credit - 65536).max(-65536);
        self.next = 1 + i64::from(x);
    }
}
