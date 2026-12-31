//! Systematic erasure coding used for hello pieces and stream stripes.
//! Adapted from MetaCubeX/mihomo transport/tsubasa/fec.go (GPL-3.0).

use std::sync::LazyLock;

// GF(256), polynomial 0x11d. Symbols are public transport bytes.
struct Tables {
    product: Vec<[u8; 256]>,
    inverse: [u8; 256],
}

static GF: LazyLock<Tables> = LazyLock::new(|| {
    let mut product = vec![[0; 256]; 256];
    let mut inverse = [0; 256];
    for (a, row) in product.iter_mut().enumerate().skip(1) {
        let mut factor = a as u8;
        for shift in 0..8 {
            let bit = 1 << shift;
            for b in 0..bit {
                row[bit + b] = row[b] ^ factor;
                if row[bit + b] == 1 {
                    inverse[a] = (bit + b) as u8;
                }
            }
            factor = (factor << 1) ^ if factor >= 128 { 0x1d } else { 0 };
        }
    }
    Tables { product, inverse }
});

/// Generation zero is shared by native hellos and stream repair symbols.
pub(crate) fn repair_seed(index: u16) -> u32 {
    let mut x = u64::from(index);
    x = (x ^ (x >> 33)).wrapping_mul(0xff51afd7ed558ccd);
    x = (x ^ (x >> 33)).wrapping_mul(0xc4ceb9fe1a85ec53);
    (x ^ (x >> 33)) as u32
}

fn coefficients(seed: u32, legacy: bool) -> impl Iterator<Item = u8> {
    const STEP: u64 = 0x9e3779b97f4a7c15;
    let mut state = if legacy {
        u64::from(seed) * 2 + 1
    } else {
        u64::from(seed).wrapping_mul(STEP)
    };
    let mut word = 0;
    (0..).map(move |index| {
        if legacy {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            word = state;
        } else if index % 8 == 0 {
            state = state.wrapping_add(STEP);
            word = (state ^ (state >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            word = (word ^ (word >> 27)).wrapping_mul(0x94d049bb133111eb);
            word ^= word >> 31;
        }
        let next = word as u8;
        word >>= 8;
        next.max(1)
    })
}

fn add_scaled(dst: &mut [u8], src: &[u8], coefficient: u8) {
    let row = &GF.product[coefficient as usize];
    for (d, &s) in dst.iter_mut().zip(src) {
        *d ^= row[s as usize];
    }
}

// A two-byte length is part of each symbol. Shorter payloads are implicitly
// zero-extended to the length of the longest packet in the stripe.
fn add_symbol(dst: &mut [u8], payload: &[u8], coefficient: u8) {
    add_scaled(dst, &(payload.len() as u16).to_be_bytes(), coefficient);
    add_scaled(&mut dst[2..], payload, coefficient);
}

pub(crate) fn encode_repair(symbols: &[Vec<u8>], seed: u32, legacy: bool) -> Vec<u8> {
    let width = symbols.iter().map(Vec::len).max().unwrap_or_default();
    let mut encoded = vec![0; width + 2];
    for (symbol, c) in symbols.iter().zip(coefficients(seed, legacy)) {
        add_symbol(&mut encoded, symbol, c);
    }
    encoded
}

/// Use only missing symbols as unknowns. Keep dependent rows harmless, and
/// leave the input unchanged until *all* decoded lengths have been validated.
pub(crate) fn recover_symbols(
    src: &mut [Option<Vec<u8>>],
    repairs: &[(u32, Vec<u8>)],
    legacy: bool,
) -> bool {
    let missing: Vec<_> = src
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.is_none().then_some(i))
        .collect();
    let n = missing.len();
    if n == 0 {
        return true;
    }
    if repairs.len() < n {
        return false;
    }
    let width = repairs[0].1.len();
    if width < 2 || src.iter().flatten().any(|p| p.len() + 2 > width) {
        return false;
    }
    let mut basis = vec![Vec::<u8>::new(); n];
    let mut rank = 0;
    for (seed, packet) in repairs {
        if packet.len() != width {
            return false;
        }
        let mut row = vec![0; n];
        row.extend_from_slice(packet);
        let mut unknown = 0;
        for (symbol, c) in src.iter().zip(coefficients(*seed, legacy)) {
            if let Some(body) = symbol {
                add_symbol(&mut row[n..], body, c);
            } else {
                row[unknown] = c;
                unknown += 1;
            }
        }
        for i in 0..n {
            let factor = row[i];
            if factor == 0 {
                continue;
            }
            if basis[i].is_empty() {
                let inverse = &GF.product[GF.inverse[factor as usize] as usize];
                for byte in &mut row[i..] {
                    *byte = inverse[*byte as usize];
                }
                basis[i] = row;
                rank += 1;
                break;
            }
            add_scaled(&mut row[i..], &basis[i][i..], factor);
        }
        if rank == n {
            break;
        }
    }
    if rank != n {
        return false;
    }
    for i in (0..n).rev() {
        let (prior, current) = basis.split_at_mut(i);
        let decoded = &current[0][n..];
        if u16::from_be_bytes([decoded[0], decoded[1]]) as usize > width - 2 {
            return false;
        }
        for row in prior {
            let c = row[i];
            if c != 0 {
                add_scaled(&mut row[n..], decoded, c);
            }
        }
    }
    for (index, row) in missing.into_iter().zip(basis) {
        let size = u16::from_be_bytes([row[n], row[n + 1]]) as usize;
        src[index] = Some(row[n + 2..n + 2 + size].to_vec());
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_uneven_symbols_with_redundant_parity() {
        let symbols = vec![vec![5, 2], vec![1; 315], vec![], vec![9; 51]];
        for legacy in [true, false] {
            let mut received = vec![None, Some(symbols[1].clone()), None, None];
            let mut repairs = Vec::new();
            for i in [0, 0, 1, 2, 3] {
                let seed = repair_seed(i);
                repairs.push((seed, encode_repair(&symbols, seed, legacy)));
            }
            let original = received.clone();
            assert!(!recover_symbols(&mut received, &repairs[..3], legacy));
            assert_eq!(received, original);
            assert!(recover_symbols(&mut received, &repairs, legacy));
            assert_eq!(received.into_iter().flatten().collect::<Vec<_>>(), symbols);
        }
    }

    #[test]
    fn malformed_lengths_do_not_commit_decoded_packets() {
        let mut src = [None];
        let mut encoded = encode_repair(&[vec![4; 10]], 5, false);
        encoded.truncate(3);
        assert!(!recover_symbols(&mut src, &[(5, encoded)], false));
        assert_eq!(src, [None]);
    }
}
