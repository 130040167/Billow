// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Four projected grids per group, over a continuous stream or a datagram.
use super::{Draw, Key, Mapping, Padder, GRIDS};
use crate::outbound::tsudoku::invalid;
use rand::Rng;
use std::{io, sync::LazyLock};

const EPOCH_GROUPS: usize = (1 << 14) / 4;
const TEMPLATES: [[usize; 5]; 32] = [
    [0, 1, 4, 10, 15],
    [0, 1, 4, 11, 14],
    [0, 1, 5, 10, 15],
    [0, 1, 5, 11, 14],
    [0, 4, 5, 10, 15],
    [0, 4, 5, 11, 14],
    [0, 5, 10, 11, 14],
    [0, 5, 10, 11, 15],
    [0, 5, 10, 14, 15],
    [0, 5, 11, 14, 15],
    [1, 4, 5, 10, 15],
    [1, 4, 5, 11, 14],
    [1, 4, 10, 11, 14],
    [1, 4, 10, 11, 15],
    [1, 4, 10, 14, 15],
    [1, 4, 11, 14, 15],
    [2, 3, 6, 8, 13],
    [2, 3, 6, 9, 12],
    [2, 3, 7, 8, 13],
    [2, 3, 7, 9, 12],
    [2, 6, 7, 8, 13],
    [2, 6, 7, 9, 12],
    [2, 7, 8, 9, 12],
    [2, 7, 8, 9, 13],
    [2, 7, 8, 12, 13],
    [2, 7, 9, 12, 13],
    [3, 6, 7, 8, 13],
    [3, 6, 7, 9, 12],
    [3, 6, 8, 9, 12],
    [3, 6, 8, 9, 13],
    [3, 6, 8, 12, 13],
    [3, 6, 9, 12, 13],
];

struct Projection {
    symbol: [u16; 288],
    grid: [u16; 1024],
    spare: Vec<u16>,
}

impl Projection {
    fn new(cells: [usize; 5], entropy: bool) -> Self {
        let mut symbols: Vec<_> = GRIDS
            .iter()
            .enumerate()
            .map(|(i, grid)| {
                let s = cells
                    .iter()
                    .rev()
                    .fold(0u16, |acc, &c| acc << 2 | grid[c] as u16);
                (s, i)
            })
            .collect();
        symbols.sort_unstable();
        let mut symbol = [0; 288];
        let mut grid = [288; 1024];
        for (rank, (s, g)) in symbols.into_iter().enumerate() {
            let value = if entropy { rank as u16 } else { s };
            symbol[g] = value;
            grid[value as usize] = g as u16;
        }
        let spare = if entropy {
            vec![]
        } else {
            (0..1024u16).filter(|&s| grid[s as usize] == 288).collect()
        };
        Self {
            symbol,
            grid,
            spare,
        }
    }
}

static TABLES: LazyLock<[Vec<Projection>; 2]> = LazyLock::new(|| {
    [false, true].map(|entropy| {
        TEMPLATES
            .iter()
            .map(|t| Projection::new(*t, entropy))
            .collect()
    })
});

static ALPHABET: LazyLock<(Vec<u8>, [u8; 256])> = LazyLock::new(|| {
    let mut bytes = Vec::new();
    let mut digits = [255; 256];
    for b in 0..=255u8 {
        if b & 0x90 == 0 || matches!(b,0x10..=0x17|0x80..=0x87|0x30..=0x3c) {
            digits[b as usize] = bytes.len() as u8;
            bytes.push(b);
        }
    }
    (bytes, digits)
});

fn pack(group: [u16; 4], entropy: bool) -> [u8; 5] {
    if !entropy {
        let n = group
            .into_iter()
            .rev()
            .fold(0u64, |acc, s| acc << 10 | s as u64);
        return n.to_le_bytes()[..5].try_into().unwrap();
    }
    let mut n = group.into_iter().fold(0u64, |acc, r| acc * 288 + r as u64);
    let mut wire = [0; 5];
    for b in wire.iter_mut().rev() {
        *b = ALPHABET.0[(n % 93) as usize];
        n /= 93
    }
    wire
}

fn unpack(group: &[u8], entropy: bool) -> io::Result<[u16; 4]> {
    if !entropy {
        let n = group.iter().rev().fold(0u64, |acc, &b| acc << 8 | b as u64);
        return Ok(std::array::from_fn(|i| ((n >> (10 * i)) & 1023) as u16));
    }
    let mut n = 0u64;
    for b in group {
        let d = ALPHABET.1[*b as usize];
        if d == 255 {
            return Err(invalid("invalid Sudoku v2 base-93 digit"));
        }
        n = n * 93 + u64::from(d);
    }
    if n >= 288u64.pow(4) {
        return Err(invalid("invalid Sudoku v2 grid rank"));
    }
    let mut ranks = [0; 4];
    for r in ranks.iter_mut().rev() {
        *r = (n % 288) as u16;
        n /= 288
    }
    Ok(ranks)
}

struct Tables {
    mapping: Mapping,
    entropy: bool,
    pads: Padder,
}

impl Tables {
    fn new(key: &Key, label: &[u8], entropy: bool, rate: u32) -> Self {
        Self {
            mapping: Draw::new(key, label).permutation(),
            entropy,
            pads: Padder::new(rate),
        }
    }

    fn projection(&self, t: usize) -> &'static Projection {
        &TABLES[self.entropy as usize][t]
    }

    fn symbol(&self, t: usize, b: u8) -> u16 {
        self.projection(t).symbol[self.mapping.grid[b as usize] as usize]
    }

    fn byte(&self, t: usize, s: u16) -> Option<u8> {
        let g = self.projection(t).grid[s as usize];
        self.mapping.byte.get(g as usize).copied().flatten()
    }

    fn encode(
        &mut self,
        out: &mut Vec<u8>,
        mut plain: &[u8],
        selector: Option<u16>,
        mut tail: usize,
        mut template: impl FnMut() -> usize,
    ) {
        let mut rng = rand::thread_rng();
        let mut group = [0u16; 4];
        let mut pos = 0;
        if let Some(s) = selector {
            group[0] = s;
            pos = 1;
        }
        while !plain.is_empty() || tail != 0 || pos != 0 {
            let t = template();
            for slot in &mut group[pos..] {
                *slot = if plain.is_empty() || self.pads.due() {
                    tail = tail.saturating_sub(usize::from(plain.is_empty()));
                    let proj = self.projection(t);
                    let i = rng.gen_range(0..proj.spare.len() + 32);
                    self.pads.spend(rng.gen());
                    if i < 32 {
                        proj.symbol[self.mapping.grid[256 + i] as usize]
                    } else {
                        proj.spare[i - 32]
                    }
                } else {
                    self.pads.data();
                    let b = plain[0];
                    plain = &plain[1..];
                    self.symbol(t, b)
                }
            }
            out.extend_from_slice(&pack(group, self.entropy));
            pos = 0;
        }
    }
}

struct Templates {
    draw: Draw,
    up: bool,
}
impl Templates {
    fn next(&mut self) -> usize {
        // Both directions consume both draws, including the unused one.
        let a = self.draw.below(32);
        let b = (a + 1 + self.draw.below(31)) % 32;
        if self.up {
            a
        } else {
            b
        }
    }
}

pub(in crate::outbound::tsudoku) struct Packed {
    tables: Tables,
    templates: Templates,
    template: usize,
    left: usize,
}

impl Packed {
    pub fn new(c2s: &Key, s2c: Option<&Key>, entropy: bool, rate: u32) -> Self {
        let label: &[u8] = if s2c.is_some() {
            b"tsudoku packed down"
        } else {
            b"tsudoku packed up"
        };
        Self {
            tables: Tables::new(s2c.unwrap_or(c2s), label, entropy, rate),
            templates: Templates {
                draw: Draw::new(c2s, b"tsudoku packed templates"),
                up: s2c.is_none(),
            },
            template: 0,
            left: 0,
        }
    }

    fn advance(t: &mut Templates, current: &mut usize, left: &mut usize) -> usize {
        if *left == 0 {
            *current = t.next();
            *left = EPOCH_GROUPS;
        }
        *left -= 1;
        *current
    }

    pub fn append(&mut self, out: &mut Vec<u8>, data: &[u8]) {
        let tail = if data.len() <= 32768 {
            rand::random::<u8>() as usize
        } else {
            0
        };
        self.tables.encode(out, data, None, tail, || {
            Self::advance(&mut self.templates, &mut self.template, &mut self.left)
        })
    }

    pub fn decode(&mut self, wire: &[u8], plain: &mut bytes::BytesMut) -> io::Result<()> {
        if wire.len() % 5 != 0 {
            return Err(invalid("truncated Sudoku v2 group"));
        }
        for group in wire.chunks_exact(5) {
            let t = Self::advance(&mut self.templates, &mut self.template, &mut self.left);
            for s in unpack(group, self.tables.entropy)? {
                if let Some(b) = self.tables.byte(t, s) {
                    plain.extend_from_slice(&[b]);
                }
            }
        }
        Ok(())
    }
}

pub(in crate::outbound::tsudoku) struct Datagrams {
    tables: Tables,
    base: usize,
    choices: [usize; 256],
}

impl Datagrams {
    pub fn new(c2s: &Key, s2c: Option<&Key>, entropy: bool, rate: u32) -> Self {
        let label: &[u8] = if s2c.is_some() {
            b"tsudoku datagram down"
        } else {
            b"tsudoku datagram up"
        };
        let mut templates = Templates {
            draw: Draw::new(c2s, b"tsudoku datagram templates"),
            up: s2c.is_none(),
        };
        Self {
            tables: Tables::new(s2c.unwrap_or(c2s), label, entropy, rate),
            base: templates.next(),
            choices: std::array::from_fn(|_| templates.next()),
        }
    }

    pub fn encode(&mut self, data: &[u8]) -> Vec<u8> {
        let b = rand::random::<u8>();
        let selector = self.tables.symbol(self.base, b);
        let mut out = Vec::with_capacity(1400);
        self.tables.encode(&mut out, data, Some(selector), 0, || {
            self.choices[b as usize]
        });
        out
    }

    pub fn decode(&self, wire: &[u8]) -> Option<Vec<u8>> {
        if wire.len() % 5 != 0 {
            return None;
        }
        let mut plain = Vec::with_capacity(wire.len() * 4 / 5);
        let mut selected = None;
        for group in wire.chunks_exact(5) {
            for s in unpack(group, self.tables.entropy).ok()? {
                if let Some(t) = selected {
                    if let Some(b) = self.tables.byte(t, s) {
                        plain.push(b);
                    }
                } else {
                    let selector = self.tables.byte(self.base, s)?;
                    selected = Some(self.choices[selector as usize]);
                }
            }
        }
        selected.map(|_| plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_epochs_and_fragmented_reads() {
        for entropy in [false, true] {
            for rate in [0, 9699, 65536] {
                let mut tx = Packed::new(&[1; 32], Some(&[2; 32]), entropy, rate);
                let mut rx = Packed::new(&[1; 32], Some(&[2; 32]), entropy, rate);
                let data: Vec<_> = (0..=255).cycle().take(47003).collect();
                let mut wire = Vec::new();
                for chunk in data.chunks(2711) {
                    tx.append(&mut wire, chunk);
                }
                let mut plain = bytes::BytesMut::new();
                for chunk in wire.chunks(295) {
                    rx.decode(chunk, &mut plain).unwrap();
                }
                assert_eq!(plain.as_ref(), data);
            }
        }
    }

    #[test]
    fn rejects_invalid_entropy_symbols() {
        assert_eq!(ALPHABET.0.len(), 93);
        assert!(unpack(&[255; 5], true).is_err());
        assert!(unpack(&[ALPHABET.0[92]; 5], true).is_err());
    }
}
