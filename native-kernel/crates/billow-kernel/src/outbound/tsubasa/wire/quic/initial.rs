//! QUIC v1 Initial protection uses rustls. The subsequent Tsubasa Handshake
//! carries a separately authenticated hello, with a PSK-derived header key.

use super::{block, Cursor};
use aes::Aes128;
use rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256;
use rustls::quic::{DirectionalKeys, Keys, Version};
use rustls::Side;

pub(super) const INITIAL: u8 = 0xc0;
const HANDSHAKE: u8 = 0xe0;
pub(super) const SIZE: usize = 1250;
const MAX_STREAM: usize = 8192;

pub(super) fn initial_keys(dcid: &[u8], side: Side) -> Keys {
    TLS13_AES_128_GCM_SHA256
        .tls13()
        .unwrap()
        .quic_suite()
        .unwrap()
        .keys(dcid, side, Version::V1)
}

impl Cursor<'_> {
    fn integer(&mut self) -> Option<u64> {
        let n = 1 << (self.0.first()? >> 6);
        let data = self.take(n)?;
        Some(
            data[1..]
                .iter()
                .fold(u64::from(data[0] & 63), |x, &v| x << 8 | u64::from(v)),
        )
    }
}

pub(super) fn integer(data: &mut Vec<u8>, n: u64) {
    if n < 64 {
        data.push(n as u8);
    } else if n < 16384 {
        data.extend_from_slice(&(0x4000 | n as u16).to_be_bytes());
    } else if n < 1 << 30 {
        data.extend_from_slice(&(0x8000_0000 | n as u32).to_be_bytes());
    } else {
        data.extend_from_slice(&(0xc000_0000_0000_0000 | n).to_be_bytes());
    }
}

pub(super) struct Long<'a> {
    pub kind: u8,
    pub dcid: &'a [u8],
    pub scid: &'a [u8],
    pub packet: &'a [u8],
    pn: usize,
}

impl<'a> Long<'a> {
    pub fn next(src: &mut &'a [u8]) -> Option<Self> {
        let mut cursor = Cursor(src);
        let kind = cursor.byte()? & 0xf0;
        if !matches!(kind, INITIAL | HANDSHAKE) || cursor.take(4)? != 1u32.to_be_bytes() {
            return None;
        }
        let dcid = cursor.short()?;
        let scid = cursor.short()?;
        if dcid.len() > 20 || scid.len() > 20 {
            return None;
        }
        if kind == INITIAL {
            let token = cursor.integer()?;
            cursor.take(usize::try_from(token).ok()?)?;
        }
        let length = usize::try_from(cursor.integer()?).ok()?;
        if length < 20 {
            return None;
        }
        let pn = src.len() - cursor.0.len();
        cursor.take(length)?;
        let packet = &src[..pn + length];
        *src = cursor.0;
        Some(Self {
            kind,
            dcid,
            scid,
            packet,
            pn,
        })
    }

    pub fn decrypt(&self, keys: &DirectionalKeys) -> Option<(u64, Vec<u8>)> {
        let mut packet = self.packet.to_vec();
        let (prefix, body) = packet.split_at_mut(self.pn);
        let (number, sample) = body.split_at_mut(4);
        keys.header
            .decrypt_in_place(&sample[..16], &mut prefix[0], number)
            .ok()?;
        if prefix[0] & 12 != 0 {
            return None;
        }
        let n = usize::from(prefix[0] & 3) + 1;
        let pn = number[..n].iter().fold(0u64, |x, &v| x << 8 | u64::from(v));
        let (header, ciphertext) = packet.split_at_mut(self.pn + n);
        let data = keys.packet.decrypt_in_place(pn, header, ciphertext).ok()?;
        Some((pn, data.to_vec()))
    }

    /// Only the first protected Handshake (a four-byte zero number) carries
    /// the authenticated response. Later filler packets must be ignored.
    pub fn reply(&self, hp: &Aes128) -> Option<&'a [u8]> {
        let mask = block(hp, &self.packet[self.pn + 4..self.pn + 20]);
        if self.kind != HANDSHAKE
            || (self.packet[0] ^ mask[0]) & 15 != 3
            || self.packet[self.pn..self.pn + 4] != mask[1..5]
        {
            return None;
        }
        Some(&self.packet[self.pn + 4..])
    }
}

fn header(kind: u8, dcid: &[u8], scid: &[u8], n: usize, size: usize) -> Vec<u8> {
    let mut packet = vec![kind | (n as u8 - 1), 0, 0, 0, 1, dcid.len() as u8];
    packet.extend_from_slice(dcid);
    packet.push(scid.len() as u8);
    packet.extend_from_slice(scid);
    if kind == INITIAL {
        packet.push(0);
    }
    let length = size - packet.len() - 2;
    packet.extend_from_slice(&(0x4000 | length as u16).to_be_bytes());
    packet
}

pub(super) fn initial(
    keys: &DirectionalKeys,
    dcid: &[u8],
    scid: &[u8],
    number: u16,
    frames: &[u8],
) -> Option<Vec<u8>> {
    let n = if number >= 256 || (number == 2 && scid.is_empty()) {
        2
    } else {
        1
    };
    let mut packet = header(INITIAL, dcid, scid, n, SIZE);
    let pn = packet.len();
    packet.extend_from_slice(&number.to_be_bytes()[2 - n..]);
    if packet.len() + frames.len() + 16 > SIZE {
        return None;
    }
    packet.extend_from_slice(frames);
    packet.resize(SIZE - 16, 0);
    let (aad, body) = packet.split_at_mut(pn + n);
    let tag = keys
        .packet
        .encrypt_in_place(u64::from(number), aad, body)
        .ok()?;
    packet.extend_from_slice(tag.as_ref());
    let (head, body) = packet.split_at_mut(pn);
    let (number, sample) = body.split_at_mut(4);
    keys.header
        .encrypt_in_place(&sample[..16], &mut head[0], &mut number[..n])
        .ok()?;
    Some(packet)
}

pub(super) fn handshake(
    hp: &Aes128,
    dcid: &[u8],
    scid: &[u8],
    number: u32,
    data: &[u8],
) -> Vec<u8> {
    let mut packet = header(HANDSHAKE, dcid, scid, 4, 21 + data.len());
    let mask = block(hp, &data[..16]);
    packet[0] ^= mask[0] & 15;
    for (n, m) in number.to_be_bytes().iter().zip(&mask[1..]) {
        packet.push(n ^ m);
    }
    packet.extend_from_slice(data);
    packet
}

pub(super) fn crypto(data: &mut Vec<u8>, offset: usize, bytes: &[u8]) {
    data.push(6);
    integer(data, offset as u64);
    integer(data, bytes.len() as u64);
    data.extend_from_slice(bytes);
}

#[derive(Default)]
pub(super) struct Stream {
    data: Vec<u8>,
    present: Vec<bool>,
    contiguous: usize,
    largest: u64,
}

impl Stream {
    pub fn add(&mut self, pn: u64, frames: &[u8]) -> Option<()> {
        let mut cursor = Cursor(frames);
        while !cursor.0.is_empty() {
            match cursor.integer()? {
                0 | 1 => {}
                kind @ (2 | 3) => {
                    cursor.integer()?;
                    cursor.integer()?;
                    let count = cursor.integer()?;
                    cursor.integer()?;
                    if count > (cursor.0.len() / 2) as u64 {
                        return None;
                    }
                    for _ in 0..count {
                        cursor.integer()?;
                        cursor.integer()?;
                    }
                    if kind == 3 {
                        for _ in 0..3 {
                            cursor.integer()?;
                        }
                    }
                }
                6 => {
                    let off = usize::try_from(cursor.integer()?).ok()?;
                    let len = usize::try_from(cursor.integer()?).ok()?;
                    let end = off.checked_add(len)?;
                    if end > MAX_STREAM {
                        return None;
                    }
                    let bytes = cursor.take(len)?;
                    if end > self.data.len() {
                        self.data.resize(end, 0);
                        self.present.resize(end, false);
                    }
                    self.data[off..end].copy_from_slice(bytes);
                    self.present[off..end].fill(true);
                }
                _ => return None,
            }
        }
        while self.present.get(self.contiguous) == Some(&true) {
            self.contiguous += 1;
        }
        self.largest = self.largest.max(pn);
        Some(())
    }

    pub fn hello(&self) -> Option<(&[u8], usize)> {
        let bytes = self.data.get(..self.contiguous)?;
        let len = Cursor(bytes.get(1..)?).u24()? + 4;
        if len > MAX_STREAM || self.contiguous > len {
            return None;
        }
        Some((bytes, len - self.contiguous))
    }

    pub fn ack(&self) -> Vec<u8> {
        let mut frames = vec![2];
        integer(&mut frames, self.largest);
        frames.extend_from_slice(&[0, 0, 0]);
        frames
    }
}
