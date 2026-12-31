// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! The handshake represents each byte with four unordered cell hints.
use super::{Draw, Key, Mapping, Padder, GRIDS};
use crate::outbound::tsudoku::invalid;
use rand::{seq::SliceRandom, Rng};
use std::{io, sync::LazyLock};
use tokio::io::{AsyncRead, AsyncReadExt};

type Puzzle = [u8; 4];
struct Puzzles {
    hints: [[u64; 5]; 64],
    by_grid: Vec<Vec<Puzzle>>,
}

impl Puzzles {
    fn unique(&self, p: Puzzle) -> Option<usize> {
        let [a, b, c, d] = p.map(|v| &self.hints[v as usize]);
        let mut found = None;
        for i in 0..5 {
            let mask = a[i] & b[i] & c[i] & d[i];
            if mask != 0 {
                if found.is_some() || !mask.is_power_of_two() {
                    return None;
                }
                found = Some(i * 64 + mask.trailing_zeros() as usize);
            }
        }
        found
    }

    fn new() -> Self {
        let mut table = Self {
            hints: [[0; 5]; 64],
            by_grid: Vec::with_capacity(288),
        };
        for (g, grid) in GRIDS.iter().enumerate() {
            for (cell, &value) in grid.iter().enumerate() {
                table.hints[cell * 4 + value as usize][g / 64] |= 1 << (g % 64);
            }
        }
        // Renaming the four values leaves the set of unique cell choices
        // unchanged. Only 12 of the 288 grids need a search.
        let mut classes = std::collections::HashMap::new();
        for grid in GRIDS.iter() {
            let mut names = [0; 4];
            for (i, &v) in grid[..4].iter().enumerate() {
                names[v as usize] = i as u8
            }
            let class = grid.map(|v| names[v as usize]);
            let hints = |cells: Puzzle| cells.map(|c| c * 4 + grid[c as usize]);
            let positions = classes.entry(class).or_insert_with(|| {
                let mut choices = vec![];
                for a in 0..13 {
                    for b in a + 1..14 {
                        for c in b + 1..15 {
                            for d in c + 1..16 {
                                let cells = [a, b, c, d];
                                if table.unique(hints(cells)).is_some() {
                                    choices.push(cells)
                                }
                            }
                        }
                    }
                }
                choices
            });
            table
                .by_grid
                .push(positions.iter().copied().map(hints).collect());
        }
        table
    }
}

static PUZZLES: LazyLock<Puzzles> = LazyLock::new(Puzzles::new);

pub(in crate::outbound::tsudoku) struct Ascii {
    mapping: Mapping,
    entropy: bool,
}

impl Ascii {
    pub fn new(server: &Key, entropy: bool, up: bool) -> Self {
        let label: &[u8] = if up {
            b"tsudoku ascii up"
        } else {
            b"tsudoku ascii down"
        };
        Self {
            mapping: Draw::new(server, label).permutation(),
            entropy,
        }
    }

    fn pad(&self, x: u8) -> u8 {
        if self.entropy {
            (if x & 8 == 0 { 0x10 } else { 0x80 }) | x & 7
        } else {
            0x20 | x & 31
        }
    }

    pub fn encode(&self, plain: &[u8], rate: u32) -> Vec<u8> {
        let mut rng = rand::thread_rng();
        let mut pads = Padder::new(rate);
        let mut out = Vec::with_capacity(plain.len() * 8 + 1);
        for &b in plain {
            let g = self.mapping.grid[b as usize] as usize;
            let mut hints = *PUZZLES.by_grid[g].choose(&mut rng).unwrap();
            hints.shuffle(&mut rng);
            for h in hints {
                while pads.due() {
                    out.push(self.pad(rng.gen()));
                    pads.spend(rng.gen());
                }
                let cell = h >> 2;
                let v = h & 3;
                let wire = if self.entropy {
                    v << 5 | cell
                } else {
                    0x40 | v << 4 | cell
                };
                out.push(if wire == 0x7f { b'\n' } else { wire });
                pads.data();
            }
        }
        // The peer auto-detects LowEntropy only from a leading byte that
        // cannot belong to the printable ASCII alphabet.
        if self.entropy && matches!(out.first(), Some(0x20..=0x7f | b'\n')) {
            out.insert(0, self.pad(rng.gen()));
        }
        out
    }

    /// Read exactly the requested number of hints so that any packed data
    /// following the final tag remains available to the stream decoder.
    pub async fn read(
        &self,
        reader: &mut (impl AsyncRead + Unpin),
        out: &mut [u8],
    ) -> io::Result<()> {
        for byte in out {
            let mut hints = [0; 4];
            for h in &mut hints {
                loop {
                    let b = reader.read_u8().await?;
                    let value = match (self.entropy, b) {
                        (true, 0x10..=0x17 | 0x80..=0x87) | (false, 0x20..=0x3f) => continue,
                        (true, b) if b & 0x90 == 0 => b >> 5,
                        (false, b'\n') => {
                            *h = 63;
                            break;
                        }
                        (false, 0x40..=0x7f) => (b >> 4) & 3,
                        _ => return Err(invalid("invalid Sudoku v2 hint")),
                    };
                    *h = (b & 15) * 4 + value;
                    break;
                }
            }
            *byte = PUZZLES
                .unique(hints)
                .and_then(|g| self.mapping.byte[g])
                .ok_or_else(|| invalid("invalid Sudoku v2 puzzle"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn all_bytes_and_layout_detection() {
        assert_eq!(PUZZLES.by_grid.iter().map(Vec::len).sum::<usize>(), 25728);
        let plain: Vec<_> = (0..=255).collect();
        for entropy in [false, true] {
            for rate in [0, 65536] {
                let codec = Ascii::new(&[49; 32], entropy, true);
                let mut wire = codec.encode(&plain, rate);
                assert_eq!(matches!(wire[0], 0x20..=0x7f | b'\n'), !entropy);
                wire.extend([0xaa, 0xbb]);
                let mut raw = wire.as_slice();
                let mut out = [0; 256];
                codec.read(&mut raw, &mut out).await.unwrap();
                assert_eq!(&out[..], plain);
                assert_eq!(raw, &[0xaa, 0xbb]);
            }
        }
    }
}
