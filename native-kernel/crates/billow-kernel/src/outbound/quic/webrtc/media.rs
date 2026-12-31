//! SRTP encapsulation and bounded fragment reassembly compatible with
//! Mihomo transport/webrtc-obfs (GPL-3.0, 4629332).

use std::collections::HashMap;
use std::io;
use std::time::{Duration, Instant, SystemTime};

use aes_gcm::aead::AeadInPlace;
use aes_gcm::{Aes128Gcm, KeyInit};

const FRAGMENT_SIZE: usize = 640;
const MAX_DATAGRAM: usize = 2048;
const MAX_FRAGMENTS: usize = 15;
const MAX_SLOTS: usize = 16;
const FRAGMENT_TTL: Duration = Duration::from_secs(2);
const OPUS: u8 = 111;
const VP8: u8 = 96;

struct Cipher {
    key: Aes128Gcm,
    salt: [u8; 12],
}

impl Cipher {
    fn new(key: &[u8], salt: &[u8]) -> Self {
        Self {
            key: Aes128Gcm::new(key.into()),
            salt: salt.try_into().unwrap(),
        }
    }

    fn nonce(&self, ssrc: u32, index: u64) -> [u8; 12] {
        // RFC 7714: salt XOR (0x0000 || SSRC || ROC || SEQ).
        let mut out = [0; 12];
        out[2..6].copy_from_slice(&ssrc.to_be_bytes());
        out[6..].copy_from_slice(&index.to_be_bytes()[2..]);
        for (byte, mask) in out.iter_mut().zip(self.salt) {
            *byte ^= mask;
        }
        out
    }
}

struct Stream {
    ssrc: u32,
    index: u64,
    timestamp: u32,
}

impl Stream {
    fn new(ssrc: u32) -> Self {
        Self {
            ssrc,
            index: u64::from(rand::random::<u16>() & 0x7fff),
            timestamp: rand::random(),
        }
    }
}

pub(super) struct Sender {
    cipher: Cipher,
    audio: Stream,
    video: Stream,
    counter: u16,
    frag_id: u8,
    last_audio: Option<Instant>,
    pub last_sent: Instant,
}

impl Sender {
    pub(super) fn new(material: &[u8; 56]) -> Self {
        let audio = rand::random();
        let mut video = rand::random();
        while video == audio {
            video = rand::random();
        }
        Self {
            cipher: Cipher::new(&material[..16], &material[32..44]),
            audio: Stream::new(audio),
            video: Stream::new(video),
            counter: 0,
            frag_id: 0,
            last_audio: None,
            last_sent: Instant::now(),
        }
    }

    pub(super) fn frames(&mut self, data: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        if data.len() > MAX_DATAGRAM {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "WebRTC datagram too large",
            ));
        }
        let now = Instant::now();
        self.last_sent = now;
        let audio = data.is_empty()
            || (data.len() < 250
                && self
                    .last_audio
                    .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(18)));
        if audio {
            self.last_audio = Some(now);
            self.audio.timestamp = self.audio.timestamp.wrapping_add(960);
            return Ok(vec![self.frame(data, true, None)?]);
        }
        self.video.timestamp = self.video.timestamp.wrapping_add(3000);
        let count = data.len().div_ceil(FRAGMENT_SIZE);
        if count == 1 {
            return Ok(vec![self.frame(data, false, None)?]);
        }
        self.frag_id = self.frag_id.wrapping_add(1);
        data.chunks(data.len().div_ceil(count))
            .enumerate()
            .map(|(index, bytes)| {
                let meta = [self.frag_id, (index as u8) << 4 | count as u8];
                self.frame(bytes, false, Some(meta))
            })
            .collect()
    }

    fn frame(&mut self, data: &[u8], audio: bool, frag: Option<[u8; 2]>) -> io::Result<Vec<u8>> {
        self.counter = self.counter.wrapping_add(1);
        let stream = if audio {
            &mut self.audio
        } else {
            &mut self.video
        };
        stream.index += 1;
        if stream.index >= 1 << 48 {
            return Err(io::Error::other("SRTP key exhausted"));
        }
        let mut buf = Vec::with_capacity(data.len().max(16) + 49);
        buf.extend_from_slice(&[0x90, if audio { OPUS } else { VP8 }]);
        buf.extend_from_slice(&(stream.index as u16).to_be_bytes());
        buf.extend_from_slice(&stream.timestamp.to_be_bytes());
        buf.extend_from_slice(&stream.ssrc.to_be_bytes());
        // RFC 8285 one-byte extensions, with transport sequence and MID.
        if audio {
            buf.extend_from_slice(&[0xbe, 0xde, 0, 2, 0x10, 0x95, 0x21]);
            buf.extend_from_slice(&self.counter.to_be_bytes());
            buf.extend_from_slice(&[0x40, b'0', 0]);
        } else {
            buf.extend_from_slice(&[0xbe, 0xde, 0, 3, 0x21]);
            buf.extend_from_slice(&self.counter.to_be_bytes());
            let time = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            let ntp = ((time.as_secs() + 2_208_988_800) << 18)
                | ((u64::from(time.subsec_nanos()) << 18) / 1_000_000_000);
            buf.extend_from_slice(&[
                0x32,
                (ntp >> 16) as u8,
                (ntp >> 8) as u8,
                ntp as u8,
                0x40,
                b'1',
                0,
                0,
                0,
            ]);
        }
        let header_len = buf.len();
        if audio {
            if data.is_empty() {
                buf.push(0xf8);
                buf.extend_from_slice(&[0; 16]);
            } else {
                buf.push(0x78);
            }
        } else if let Some([id, meta]) = frag {
            let descriptor = if meta >> 4 == 0 { 0x90 } else { 0x80 };
            buf.extend_from_slice(&[descriptor, 0x90, stream.index as u8, id, meta]);
        } else {
            buf.extend_from_slice(&[0x90, 0x80, stream.index as u8]);
        }
        buf.extend_from_slice(data);
        let nonce = self.cipher.nonce(stream.ssrc, stream.index);
        let (header, payload) = buf.split_at_mut(header_len);
        let tag = self
            .cipher
            .key
            .encrypt_in_place_detached((&nonce).into(), header, payload)
            .map_err(|_| io::Error::other("SRTP encryption failed"))?;
        buf.extend_from_slice(&tag);
        Ok(buf)
    }
}

#[derive(Default)]
struct ReplayWindow {
    highest: u64,
    seen: u128,
}

impl ReplayWindow {
    fn candidate(&self, seq: u16) -> Option<u64> {
        let mut roc = self.highest >> 16;
        let diff = i32::from(seq) - i32::from(self.highest as u16);
        if self.seen != 0 {
            if diff > 32768 {
                roc = roc.saturating_sub(1);
            } else if diff < -32768 {
                roc += 1;
            }
        }
        let index = (roc << 16) | u64::from(seq);
        if index >= 1 << 48 {
            return None;
        }
        if index <= self.highest {
            let distance = self.highest - index;
            if distance >= 128 || self.seen & (1 << distance) != 0 {
                return None;
            }
        }
        Some(index)
    }

    fn commit(&mut self, index: u64) {
        if index > self.highest {
            let delta = index - self.highest;
            self.seen = if delta >= 128 { 0 } else { self.seen << delta };
            self.highest = index;
        }
        self.seen |= 1 << (self.highest - index);
    }
}

struct Fragments {
    ssrc: u32,
    timestamp: u32,
    id: u8,
    last: Instant,
    parts: Vec<Vec<u8>>,
    bytes: usize,
}

pub(super) struct Receiver {
    cipher: Cipher,
    streams: HashMap<u32, ReplayWindow>,
    slots: Vec<Fragments>,
    pub(super) last_verified: Option<Instant>,
}

impl Receiver {
    pub(super) fn new(material: &[u8; 56]) -> Self {
        Self {
            cipher: Cipher::new(&material[16..32], &material[44..56]),
            streams: HashMap::new(),
            slots: Vec::new(),
            last_verified: None,
        }
    }

    pub(super) fn accept(&mut self, raw: &mut [u8]) -> Option<Vec<u8>> {
        if raw.len() < 12 + 17 || raw[0] & 0xcf != 0x80 {
            return None;
        }
        let pt = raw[1] & 0x7f;
        if !matches!(pt, OPUS | VP8) {
            return None;
        }
        let seq = u16::from_be_bytes(raw[2..4].try_into().unwrap());
        let timestamp = u32::from_be_bytes(raw[4..8].try_into().unwrap());
        let ssrc = u32::from_be_bytes(raw[8..12].try_into().unwrap());
        let header_len = if raw[0] & 0x10 != 0 {
            if raw[12..14] != [0xbe, 0xde] {
                return None;
            }
            16 + 4 * usize::from(u16::from_be_bytes([raw[14], raw[15]]))
        } else {
            12
        };
        if raw.len() <= header_len + 16 || raw.len() > MAX_DATAGRAM {
            return None;
        }
        let index = match self.streams.get(&ssrc) {
            Some(window) => window.candidate(seq)?,
            None if self.streams.len() < 16 => u64::from(seq),
            None => return None,
        };
        let nonce = self.cipher.nonce(ssrc, index);
        let (header, encrypted) = raw.split_at_mut(header_len);
        let (payload, tag) = encrypted.split_at_mut(encrypted.len() - 16);
        self.cipher
            .key
            .decrypt_in_place_detached((&nonce).into(), header, payload, (&*tag).into())
            .ok()?;
        self.streams.entry(ssrc).or_default().commit(index);
        self.last_verified = Some(Instant::now());
        let plain = if header[0] & 0x20 != 0 {
            let padding = usize::from(*payload.last()?);
            &payload[..payload.len().checked_sub(padding)?]
        } else {
            &*payload
        };
        match (pt, plain) {
            (OPUS, [0x78, data @ ..]) if !data.is_empty() => Some(data.to_vec()),
            (VP8, [0x80 | 0x90, 0x80, _, data @ ..]) if !data.is_empty() => Some(data.to_vec()),
            (VP8, [0x80 | 0x90, 0x90, _, id, meta, data @ ..]) => {
                self.fragment(ssrc, timestamp, *id, *meta, data)
            }
            _ => None,
        }
    }

    fn fragment(
        &mut self,
        ssrc: u32,
        timestamp: u32,
        id: u8,
        meta: u8,
        data: &[u8],
    ) -> Option<Vec<u8>> {
        let count = usize::from(meta & 15);
        let index = usize::from(meta >> 4);
        if !(2..=MAX_FRAGMENTS).contains(&count)
            || index >= count
            || data.is_empty()
            || data.len() > FRAGMENT_SIZE
        {
            return None;
        }
        let now = Instant::now();
        self.slots
            .retain(|slot| now.duration_since(slot.last) <= FRAGMENT_TTL);
        let slot = self
            .slots
            .iter()
            .position(|s| s.ssrc == ssrc && s.timestamp == timestamp && s.id == id)
            .unwrap_or_else(|| {
                if self.slots.len() >= MAX_SLOTS {
                    let oldest = self
                        .slots
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, s)| s.last)
                        .unwrap()
                        .0;
                    self.slots.swap_remove(oldest);
                }
                self.slots.push(Fragments {
                    ssrc,
                    timestamp,
                    id,
                    last: now,
                    parts: vec![Vec::new(); count],
                    bytes: 0,
                });
                self.slots.len() - 1
            });
        let s = &mut self.slots[slot];
        if s.parts.len() != count
            || !s.parts[index].is_empty()
            || s.bytes + data.len() > MAX_DATAGRAM
        {
            return None;
        }
        s.parts[index].extend_from_slice(data);
        s.bytes += data.len();
        s.last = now;
        if s.parts.iter().any(Vec::is_empty) {
            return None;
        }
        Some(self.slots.swap_remove(slot).parts.concat())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_reordered_fragments_audio_keepalive_and_replay() {
        let mut tx = Sender::new(&[8; 56]);
        let mut rx = Receiver::new(&[8; 56]);
        for size in [1, 249, 250, 640, 641, 1200, 1452, MAX_DATAGRAM] {
            let data = vec![size as u8; size];
            let mut frames = tx.frames(&data).unwrap();
            assert_eq!(frames.len(), size.div_ceil(FRAGMENT_SIZE));
            let mut first = frames[0].clone();
            let mut tampered = first.clone();
            tampered[9] ^= 1;
            assert!(rx.accept(&mut tampered).is_none());
            let mut tampered = first.clone();
            *tampered.last_mut().unwrap() ^= 1;
            assert!(rx.accept(&mut tampered).is_none());
            let output: Vec<_> = frames
                .iter_mut()
                .rev()
                .filter_map(|p| rx.accept(p))
                .collect();
            assert_eq!(output, [data]);
            assert!(rx.accept(&mut first).is_none());
        }
        assert!(tx.frames(&vec![0; MAX_DATAGRAM + 1]).is_err());
        assert!(rx.accept(&mut tx.frames(&[]).unwrap()[0]).is_none());
    }

    #[test]
    fn rollover_receives_late_previous_epoch_packet_once() {
        let mut tx = Sender::new(&[1; 56]);
        let mut rx = Receiver::new(&[1; 56]);
        tx.video.index = 0xfffd;
        let mut old = tx.frames(&[9; 500]).unwrap().remove(0);
        let mut mid = tx.frames(&[8; 500]).unwrap().remove(0);
        let mut new = tx.frames(&[7; 500]).unwrap().remove(0);
        assert_eq!(rx.accept(&mut old), Some(vec![9; 500]));
        assert_eq!(rx.accept(&mut new), Some(vec![7; 500]));
        assert_eq!(rx.accept(&mut mid.clone()), Some(vec![8; 500]));
        assert!(rx.accept(&mut mid).is_none());
    }

    #[test]
    fn fragment_ids_cannot_cross_timestamps_or_sources_and_slots_are_bounded() {
        let mut rx = Receiver::new(&[0; 56]);
        for id in 0..=255 {
            assert!(rx.fragment(1, 1, id, 2, b"a").is_none());
        }
        assert_eq!(rx.slots.len(), MAX_SLOTS);
        assert!(rx.fragment(1, 2, 255, 0x12, b"b").is_none());
        assert!(rx.fragment(2, 1, 255, 0x12, b"c").is_none());
        assert_eq!(rx.fragment(1, 1, 255, 0x12, b"d"), Some(b"ad".to_vec()));
        assert!(rx.fragment(1, 1, 1, 0x22, b"out of range").is_none());
    }
}
