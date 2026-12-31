//! QUIC transport for Tsubasa v2 Streams. Adapted from MetaCubeX/mihomo
//! transport/tsubasa/quic*.go @ 4629332 (GPL-3.0). Initial protection is
//! standard QUIC v1. The authenticated hybrid exchange and data packets are
//! Tsubasa-specific. No external TLS or HTTP service is contacted.

mod hello;
mod initial;

use super::handshake::{fields, now_seconds, respond, Response, CT_SIZE, EK_SIZE, MAX_RESERVED};
use super::*;
use aes::{cipher::BlockEncrypt, Aes128};
use aes_gcm::aead::{Aead, Payload};
use initial::{crypto, handshake, initial, initial_keys, Long, Stream, INITIAL, SIZE};
use ml_kem::{ml_kem_768::Ciphertext, Decapsulate, DecapsulationKey768, KeyExport, Seed};
use rand::Rng;
use rustls::Side;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};

pub(super) const CAPS: u64 = CAP_PQ | CAP_STREAM | CAP_DATAGRAM | CAP_DATAGRAM_PACKET | (1 << 16);
const TAIL: usize = 64;
const MAX_INITIALS: usize = 128;
const MAX_RESPONSES: usize = 8;

pub(crate) fn valid_look_name(name: &str) -> bool {
    name.len() <= 253
        && name.parse::<IpAddr>().is_err()
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c == b'-' || c.is_ascii_alphanumeric())
        })
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (value, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(value)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn word(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u24(&mut self) -> Option<usize> {
        Some((usize::from(self.byte()?) << 16) | usize::from(self.word()?))
    }
    fn short(&mut self) -> Option<&'a [u8]> {
        let n = self.byte()?;
        self.take(n as usize)
    }
    fn vector(&mut self) -> Option<&'a [u8]> {
        let n = self.word()?;
        self.take(n as usize)
    }
}

fn block(key: &Aes128, sample: &[u8]) -> [u8; 16] {
    let mut bytes = aes::Block::clone_from_slice(sample);
    key.encrypt_block(&mut bytes);
    bytes.into()
}

fn aes_key(psk: &[u8], info: &[&[u8]]) -> Aes128 {
    let hkdf = Hkdf::<Sha256>::from_prk(psk).expect("32-byte PSK");
    let mut key = Zeroizing::new([0; 16]);
    hkdf.expand_multi_info(info, key.as_mut())
        .expect("16-byte key");
    Aes128::new(key.as_ref().into())
}

pub(super) struct DataKeys {
    header: Aes128,
    cid: Aes128,
}

impl DataKeys {
    pub(super) fn new(psk: &[u8]) -> Self {
        Self {
            header: aes_key(psk, &[b"tsubasa quic data hp v1"]),
            cid: aes_key(psk, &[b"tsubasa quic data cid v1"]),
        }
    }

    fn connection_id(&self, session: u32, path: u8) -> [u8; 8] {
        let mut input = [0; 16];
        input[..4].copy_from_slice(&session.to_be_bytes());
        input[4] = path;
        block(&self.cid, &input)[..8].try_into().unwrap()
    }

    fn mask(&self, payload: &mut [u8], ciphertext: &[u8]) -> u8 {
        let sample = block(&self.header, &ciphertext[..16]);
        for (value, key) in payload[..HEADER].iter_mut().zip(sample) {
            *value ^= key;
        }
        sample[HEADER] & 31
    }

    pub(super) fn protect(&self, data: &mut [u8], client: bool, id: u32, path: u8) {
        if client {
            data[1..9].copy_from_slice(&self.connection_id(id, path));
        }
        let (header, ciphertext) = data[if client { 9 } else { 1 }..].split_at_mut(HEADER);
        data[0] = 0x40 | self.mask(header, ciphertext);
    }

    pub(super) fn unprotect(
        &self,
        packet: &[u8],
        data: &mut [u8],
        client: bool,
        id: u32,
    ) -> Option<()> {
        if packet[0] & 0xc0 != 0x40 {
            return None;
        }
        let prefix = if client { 1 } else { 9 };
        self.mask(data, &packet[prefix + HEADER..]);
        if !client && self.connection_id(id, data[4] ^ PHASE) != packet[1..9] {
            return None;
        }
        Some(())
    }
}

impl Credentials {
    /// As with obfs_id, this is a routing hint only, never authentication.
    pub(crate) fn quic_id(&self, packet: &[u8]) -> Option<u32> {
        if packet.len() <= 9 + HEADER + TAG || packet[0] & 0xc0 != 0x40 {
            return None;
        }
        let mut data: [u8; HEADER] = packet[9..9 + HEADER].try_into().ok()?;
        self.0.quic.mask(&mut data, &packet[9 + HEADER..]);
        Some(u32::from_be_bytes(data[..4].try_into().ok()?))
    }

    fn hybrid(&self, client: &[u8], server: &[u8]) -> Aes256Gcm {
        let label: &[u8] = if server.is_empty() {
            b"tsubasa-handshake-v1|tsubasa-hybrid-v1|init|"
        } else {
            b"tsubasa-handshake-v1|tsubasa-hybrid-v1|reply|"
        };
        let hkdf = Hkdf::from_prk(self.0.psk.as_ref()).expect("32-byte PSK");
        let key = expand(&hkdf, &[label, client, server]);
        Aes256Gcm::new(key.as_ref().into())
    }

    fn hp(&self, client: &[u8], server: &[u8]) -> Aes128 {
        aes_key(
            self.0.psk.as_ref(),
            &[b"tsubasa handshake hp|", client, server],
        )
    }

    fn tail(&self, client: &[u8]) -> [u8; TAIL] {
        let mut bytes = [0; TAIL];
        Hkdf::<Sha256>::from_prk(self.0.psk.as_ref())
            .expect("32-byte PSK")
            .expand_multi_info(&[b"tsubasa hello tail|", client], &mut bytes)
            .expect("64-byte tail");
        bytes
    }
}

fn seal(key: &Aes256Gcm, aad: &[u8], id: u32, size: usize) -> Vec<u8> {
    let mut body = now_seconds().to_be_bytes().to_vec();
    if id != 0 {
        body.extend_from_slice(&id.to_be_bytes());
        body.extend_from_slice(&[1, 1, VERSION]);
    } else {
        body.extend_from_slice(&[1, 2, VERSION, VERSION]);
    }
    body.extend_from_slice(&[2, 8]);
    body.extend_from_slice(&CAPS.to_le_bytes());
    body.resize(size - 12 - TAG, 0);
    let mut nonce = [0; 12];
    OsRng.fill_bytes(&mut nonce);
    key.encrypt_in_place(Nonce::from_slice(&nonce), aad, &mut body)
        .expect("bounded QUIC hello");
    [nonce.as_slice(), &body].concat()
}

fn open(key: &Aes256Gcm, aad: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let (nonce, msg) = data.split_at_checked(12)?;
    key.decrypt(Nonce::from_slice(nonce), Payload { msg, aad })
        .ok()
}

pub(super) struct Client {
    credentials: Credentials,
    private: StaticSecret,
    kem: Box<DecapsulationKey768>,
    public: [u8; 32],
    dcid: [u8; 8],
    keys: rustls::quic::Keys,
    hello: Vec<u8>,
    number: u16,
    stream: Stream,
    replies: VecDeque<Vec<u8>>,
    complete: bool,
    pub finish: Vec<Vec<u8>>,
}

impl Client {
    pub fn new(credentials: Credentials, name: &str, browser: bool) -> io::Result<Self> {
        let name = if name.is_empty() {
            "www.cloudflare.com"
        } else {
            name
        };
        if !valid_look_name(name) {
            return Err(invalid("tsubasa: invalid look-name"));
        }
        let private = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&private).to_bytes();
        let mut seed = Zeroizing::new(Seed::default());
        OsRng
            .try_fill_bytes(&mut seed[..])
            .map_err(io::Error::other)?;
        let kem = Box::new(DecapsulationKey768::from_seed(*seed));
        let ek = kem.encapsulation_key().to_bytes();
        let aad = [public.as_slice(), &ek].concat();
        let key = credentials.hybrid(&public, &[]);
        let payload = seal(&key, &aad, 0, 144 + 32 * OsRng.gen_range(0..4));
        let hello = hello::client(name, &[ek.as_slice(), &public].concat(), &payload, browser);
        let mut dcid = [0; 8];
        OsRng.fill_bytes(&mut dcid);
        Ok(Self {
            credentials,
            private,
            kem,
            public,
            dcid,
            hello,
            keys: initial_keys(&dcid, Side::Client),
            number: 1,
            stream: Stream::default(),
            replies: VecDeque::new(),
            complete: false,
            finish: Vec::new(),
        })
    }

    pub fn flight(&mut self) -> Vec<Vec<u8>> {
        if self.complete || self.number > 256 {
            return Vec::new();
        }
        let mut packets = Vec::new();
        for (index, chunk) in self.hello.chunks(1100).enumerate() {
            let mut frames = Vec::new();
            crypto(&mut frames, index * 1100, chunk);
            let packet = initial(&self.keys.local, &self.dcid, &[], self.number, &frames)
                .expect("bounded ClientHello fragment");
            self.number += 1;
            packets.push(packet);
        }
        packets
    }

    pub fn receive(&mut self, mut packet: &[u8]) -> io::Result<Option<Wire>> {
        if self.complete || packet.len() > 9000 {
            return Ok(None);
        }
        while let Some(p) = Long::next(&mut packet) {
            if !p.dcid.is_empty() || p.scid.len() != 8 {
                continue;
            }
            if p.kind == INITIAL {
                if let Some((pn, frames)) = p.decrypt(&self.keys.remote) {
                    self.stream.add(pn, &frames);
                }
            } else if p.packet.len() >= 21 + TAIL + 40 {
                if self.replies.len() >= MAX_RESPONSES {
                    self.replies.pop_front();
                }
                self.replies.push_back(p.packet.to_vec());
            }
        }
        let Some((start, missing)) = self.stream.hello() else {
            return Ok(None);
        };
        if missing > TAIL {
            return Ok(None);
        }
        for packet in &self.replies {
            let Some(p) = Long::next(&mut &packet[..]) else {
                continue;
            };
            let mut server_hello = start.to_vec();
            if missing != 0 {
                let mask = self.credentials.tail(&self.public);
                for (v, m) in packet[packet.len() - missing..]
                    .iter()
                    .zip(&mask[TAIL - missing..])
                {
                    server_hello.push(v ^ m);
                }
            }
            let Some(h) = hello::parse(&server_hello, true) else {
                continue;
            };
            let (ct, peer) = h.share.split_at(CT_SIZE);
            let hp = self.credentials.hp(&self.public, peer);
            let Some(data) = p.reply(&hp) else { continue };
            let aad = [peer, ct].concat();
            let key = self.credentials.hybrid(&self.public, peer);
            let Some(payload) = open(&key, &aad, &data[..data.len() - TAIL]) else {
                continue;
            };
            let response = fields(&payload, true)?;
            if p.scid != self.credentials.0.quic.connection_id(response.id, 0) {
                continue;
            }
            let ciphertext =
                Ciphertext::try_from(ct).map_err(|_| invalid("tsubasa: invalid reply"))?;
            let secret = Zeroizing::new(self.kem.decapsulate(&ciphertext));
            let peer = PublicKey::from(<[u8; 32]>::try_from(peer).unwrap());
            let wire = Wire::new(
                self.credentials.clone(),
                response.id,
                response.caps,
                Transport::Quic { client: true },
                Transcript {
                    private: &self.private,
                    peer: &peer,
                    encapsulation_key: &self.kem.encapsulation_key().to_bytes(),
                    ciphertext: ct,
                    kem_secret: &secret[..],
                    client: true,
                },
            )?;
            let ack = initial(
                &self.keys.local,
                p.scid,
                &[],
                self.number,
                &self.stream.ack(),
            )
            .ok_or_else(|| invalid("tsubasa: QUIC ack exceeds packet"))?;
            self.finish.push(ack);
            let finished = if h.suite == 0x1302 { 89 } else { 73 };
            for (i, size) in [39, finished].into_iter().enumerate() {
                let mut body = vec![0; size - 21];
                OsRng.fill_bytes(&mut body);
                self.finish
                    .push(handshake(&hp, p.scid, &[], i as u32, &body));
            }
            self.complete = true;
            return Ok(Some(wire));
        }
        Ok(None)
    }
}

struct Request {
    created: Instant,
    stream: Stream,
    count: usize,
    answer: Option<(Instant, Vec<Vec<u8>>)>,
}

#[derive(Default)]
pub(super) struct Server {
    requests: HashMap<(IpAddr, [u8; 8]), Request>,
}

impl Server {
    pub fn sweep(&mut self, now: Instant) {
        self.requests
            .retain(|_, req| now.duration_since(req.created) < Duration::from_secs(20));
    }

    pub fn receive(
        &mut self,
        credentials: &Credentials,
        source: IpAddr,
        mut packet: &[u8],
        reserved: &mut HashMap<[u8; 32], Instant>,
        allow_new: bool,
    ) -> io::Result<Option<Response>> {
        let Some(first) = Long::next(&mut packet) else {
            return Ok(None);
        };
        if first.kind != INITIAL || first.dcid.len() != 8 || !first.scid.is_empty() {
            return Ok(None);
        }
        let key = (source, first.dcid.try_into().unwrap());
        if !allow_new
            && !self
                .requests
                .get(&key)
                .is_some_and(|req| req.answer.is_some())
        {
            return Ok(None);
        }
        let now = Instant::now();
        let keys = initial_keys(first.dcid, Side::Server);
        let mut p = first;
        loop {
            if p.kind != INITIAL || p.dcid != key.1 || !p.scid.is_empty() {
                return Ok(None);
            }
            let Some((pn, frames)) = p.decrypt(&keys.remote) else {
                return Ok(None);
            };
            // A burst of partial Initials must not lock out authenticated
            // retries. Only evict unanswered attempts, after validating the
            // public Initial packet and before keeping any new fragments.
            if self.requests.len() >= MAX_INITIALS && !self.requests.contains_key(&key) {
                let Some(oldest) = self
                    .requests
                    .iter()
                    .filter(|(_, req)| req.answer.is_none())
                    .min_by_key(|(_, req)| req.created)
                    .map(|(key, _)| *key)
                else {
                    return Ok(None);
                };
                self.requests.remove(&oldest);
            }
            let req = self.requests.entry(key).or_insert_with(|| Request {
                created: now,
                stream: Stream::default(),
                count: 0,
                answer: None,
            });
            if let Some((sent, packets)) = &mut req.answer {
                if now.duration_since(*sent) < Duration::from_millis(100) {
                    return Ok(None);
                }
                *sent = now;
                return Ok(Some((packets.clone(), None)));
            }
            req.count += 1;
            if req.count > 8 || req.stream.add(pn, &frames).is_none() {
                self.requests.remove(&key);
                return Ok(None);
            }
            if packet.is_empty() {
                break;
            }
            let Some(next) = Long::next(&mut packet) else {
                return Ok(None);
            };
            p = next;
        }
        let req = self.requests.get_mut(&key).unwrap();
        let Some((data, 0)) = req.stream.hello() else {
            return Ok(None);
        };
        let Some(client) = hello::parse(data, false) else {
            self.requests.remove(&key);
            return Ok(None);
        };
        let (ek, public) = client.share.split_at(EK_SIZE);
        let aad = [public, ek].concat();
        let Some(payload) = open(&credentials.hybrid(public, &[]), &aad, client.payload) else {
            self.requests.remove(&key);
            return Ok(None);
        };
        let request = fields(&payload, false)?;
        let public: [u8; 32] = public.try_into().unwrap();
        if reserved.len() >= MAX_RESERVED || reserved.contains_key(&public) {
            return Ok(None);
        }
        reserved.insert(public, now);
        let (peer, ct, wire) = respond(
            credentials,
            Transport::Quic { client: false },
            public,
            request.caps,
            ek,
        )?;
        let cid = credentials.0.quic.connection_id(wire.id(), 0);
        let server_hello = hello::server(client.suite, &[ct.as_slice(), &peer].concat());
        let mut frames = req.stream.ack();
        crypto(&mut frames, 0, &server_hello);
        let initial = initial(&keys.local, &[], &cid, 0, &frames)
            .ok_or_else(|| invalid("tsubasa: oversized QUIC reply"))?;
        let hp = credentials.hp(&public, &peer);
        let key = credentials.hybrid(&public, &peer);
        let mut body = seal(
            &key,
            &[peer.as_slice(), &ct].concat(),
            wire.id(),
            SIZE - 21 - TAIL,
        );
        let mask = credentials.tail(&public);
        for (v, m) in server_hello[server_hello.len() - TAIL..].iter().zip(mask) {
            body.push(v ^ m);
        }
        let reply = handshake(&hp, &[], &cid, 0, &body);
        let packets = vec![initial, reply];
        req.answer = Some((now, packets.clone()));
        req.stream = Stream::default();
        Ok(Some((packets, Some(wire))))
    }
}
