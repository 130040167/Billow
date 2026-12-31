// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Tsubasa v2 STREAM and feedback frames. The outer header is big-endian,
//! the inner stream integers use unsigned LEB128. See Mihomo Alpha
//! 4629332 transport/tsubasa/{stream_wire,control,send}.go (GPL-3.0).
use super::wire;

pub(super) const STREAM: u8 = 0x0f;
const LIMIT: u64 = 1 << 56;

pub(super) fn var(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn word(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn int(&mut self) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            if shift == 63 && b > 1 {
                return None;
            }
            n |= u64::from(b & 127) << shift;
            if b < 128 {
                return Some(n);
            }
        }
        None
    }

    fn vector(&mut self) -> Option<&'a [u8]> {
        let size = usize::try_from(self.int()?).ok()?;
        self.take(size)
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Frame {
    Open(u64, String),
    Reset(u64, u8),
    Data(u64, u64, Vec<u8>, bool),
    Datagram(u64, Vec<u8>),
    Credit(u64, u64),
    Windows(u64, u64),
}

impl Frame {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Open(id, address) => {
                out.push(5);
                var(out, *id);
                out.push(address.len() as u8);
                out.extend_from_slice(address.as_bytes());
            }
            Self::Reset(id, code) => {
                out.push(4);
                var(out, *id);
                out.push(*code);
            }
            Self::Data(id, offset, data, fin) => {
                out.extend([1, u8::from(*fin)]);
                var(out, *id);
                var(out, *offset);
                var(out, data.len() as u64);
                out.extend_from_slice(data);
            }
            Self::Datagram(id, data) => {
                out.push(10);
                var(out, *id);
                var(out, data.len() as u64);
                out.extend_from_slice(data);
            }
            Self::Credit(id, n) | Self::Windows(id, n) => {
                out.push(if matches!(self, Self::Credit(..)) {
                    3
                } else {
                    14
                });
                var(out, *id);
                var(out, *n);
            }
        }
    }
}

pub(super) struct Repair {
    pub first: u64,
    pub last: u64,
    pub count: usize,
    pub whole: bool,
    pub seed: u32,
    pub data: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Packet {
    pub ack: Option<u64>,
    pub gone: bool,
    pub number: u64,
    pub base: u64,
    pub member: Option<(u64, usize)>,
    pub brief: bool,
    pub copied: bool,
    pub repair: Option<Repair>,
    pub frames: Vec<Frame>,
    pub body: Vec<u8>,
}

impl Packet {
    fn reports(&mut self, mut r: Cursor<'_>) -> Option<()> {
        while !r.0.is_empty() {
            match r.byte()? {
                13 => {
                    let top = r.int()?;
                    if top >= LIMIT || r.int()? > top + 1 {
                        return None;
                    }
                    self.ack = Some((top + 1).checked_sub(r.int()?)?);
                    let count = r.int()? >> 1;
                    if count > 400 {
                        return None;
                    }
                    for _ in 0..count {
                        r.int()?;
                        if r.int()? != 0 {
                            r.int()?;
                        }
                    }
                }
                15 => self.gone = true,
                18 => {
                    r.int()?;
                }
                19 => {
                    let count = r.int()?;
                    if count > 128 {
                        return None;
                    }
                    for _ in 0..count {
                        r.byte()?;
                        r.int()?;
                    }
                }
                21 => self.copied = true,
                _ => return None,
            }
        }
        Some(())
    }

    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut p = Self::default();
        let mut r = Cursor(data);
        if data.first()? == &0 {
            r.byte()?;
            p.reports(Cursor(r.vector()?))?;
            if r.0.is_empty() {
                return Some(p);
            }
        }
        p.body = r.0.to_vec();
        p.number = r.int()?;
        p.base = p.number.checked_sub(r.int()?)?;
        if p.number >= LIMIT || p.base == 0 || r.0.is_empty() {
            return None;
        }
        while !r.0.is_empty() {
            let tag = r.byte()?;
            let frame = match tag {
                1 => {
                    let fin = r.byte()? & 1 != 0;
                    Frame::Data(r.int()?, r.int()?, r.vector()?.to_vec(), fin)
                }
                3 => Frame::Credit(r.int()?, r.int()?),
                4 => Frame::Reset(r.int()?, r.byte()?),
                5 => {
                    let id = r.int()?;
                    let len = usize::from(r.byte()?);
                    Frame::Open(id, std::str::from_utf8(r.take(len)?).ok()?.to_owned())
                }
                6 => continue,
                9 => {
                    r.int()?;
                    r.int()?;
                    r.int()?;
                    continue;
                }
                10 => Frame::Datagram(r.int()?, r.vector()?.to_vec()),
                14 => Frame::Windows(r.int()?, r.int()?),
                11 | 16 => {
                    p.brief = tag == 16;
                    let index = u8::try_from(r.int()?).ok()?;
                    let back = r.int()?;
                    if !r.0.is_empty() || back >= 1024 || u64::from(index) > back {
                        return None;
                    }
                    p.member = Some((p.number.checked_sub(back)?, usize::from(index)));
                    continue;
                }
                24..=27 => {
                    p.brief = tag & 2 != 0;
                    let (id, offset) = (r.int()?, r.int()?);
                    let data = r.take(r.0.len().checked_sub(3)?)?;
                    let index = r.byte()?;
                    let back = u64::from(r.word()?);
                    if back >= 1024 || u64::from(index) > back {
                        return None;
                    }
                    p.member = Some((p.number.checked_sub(back)?, usize::from(index)));
                    Frame::Data(id, offset, data.to_vec(), tag & 1 != 0)
                }
                7 | 17 | 20 | 28..=31 => {
                    if p.repair.is_some() {
                        return None;
                    }
                    let (first, span, count, whole, seed, data) = if tag >= 28 {
                        let back = (u64::from(r.byte()?) << 16) | u64::from(r.word()?);
                        let first = p.number.checked_sub(back)?;
                        let span = u64::from(r.word()?);
                        let count = u64::from(r.byte()?) + 1;
                        let seed = wire::repair_seed(r.word()?);
                        (first, span, count, tag & 1 != 0, seed, r.take(r.0.len())?)
                    } else {
                        let (first, span, n) = (r.int()?, r.int()?, r.int()?);
                        let (count, whole) = if tag == 17 {
                            (n >> 1, n & 1 != 0)
                        } else {
                            (n, tag == 20)
                        };
                        let seed = u32::from_be_bytes(r.take(4)?.try_into().ok()?);
                        (first, span, count, whole, seed, r.vector()?)
                    };
                    if first == 0
                        || first >= p.number
                        || span >= 1024
                        || first + span >= p.number
                        || !(1..=256).contains(&count)
                        || count > span + 1
                        || data.len() < 2
                    {
                        return None;
                    }
                    p.repair = Some(Repair {
                        first,
                        last: first + span,
                        count: count as usize,
                        whole,
                        seed,
                        data: data.to_vec(),
                    });
                    continue;
                }
                _ => return None,
            };
            if p.frames.len() >= 1024 {
                return None;
            }
            p.frames.push(frame);
        }
        if p.member.is_some_and(|(first, _)| first < p.base) {
            return None;
        }
        Some(p)
    }
}

pub(super) fn stream(token: u32, body: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(body.len() + 7);
    data.push(STREAM);
    data.extend_from_slice(&(body.len() as u16).to_be_bytes());
    data.extend_from_slice(&token.to_be_bytes());
    data.extend_from_slice(body);
    data
}

pub(super) fn split(data: &[u8]) -> Option<(&[u8], &[u8])> {
    if *data.first()? & 0x80 == 0 {
        return Some((&data[1..], &[]));
    }
    let end = data.len().checked_sub(2)?;
    let size = u16::from_be_bytes(data[end..].try_into().ok()?) as usize;
    data.get(1..end)?
        .split_at_checked(end.checked_sub(size + 1)?)
}

pub(super) fn read_stream(body: &[u8]) -> Option<(u32, Packet)> {
    let mut r = Cursor(body);
    let size = r.word()?;
    let token = u32::from_be_bytes(r.take(4)?.try_into().ok()?);
    Some((token, Packet::parse(r.take(usize::from(size))?)?))
}

pub(super) fn parse_datagram(data: &[u8]) -> Option<(u32, Frame)> {
    let mut r = Cursor(data);
    if r.byte()? != 1 {
        return None;
    }
    let token = u32::from_be_bytes(r.take(4)?.try_into().ok()?);
    let id = r.int()?;
    if id == 0 || r.0.len() > super::datagram::MAX_DATAGRAM {
        return None;
    }
    Some((token, Frame::Datagram(id, r.0.to_vec())))
}
