// SPDX-License-Identifier: GPL-3.0-only
// Adapted from MetaCubeX/mihomo@4629332. See native-kernel/THIRD_PARTY_NOTICES.md.
//! Tsubasa v2 UDP sessions. Adapted from MetaCubeX/mihomo
//! transport/tsubasa/{crypto,handshake,fec}.go @ 4629332 (GPL-3.0).
//!
//! Only negotiate the features implemented by this transport. Native hellos
//! carry the ML-KEM-768 exchange. There is no phase-zero application traffic.

mod fec;
mod handshake;
mod quic;
pub(crate) use quic::valid_look_name;

pub(crate) use fec::{encode_repair, recover_symbols, repair_seed};
pub(crate) use handshake::{ClientHandshake, ServerHandshake};

use std::io;
use std::sync::Arc;

use aes::cipher::{KeyIvInit, StreamCipher};
use aes_gcm::{aead::AeadInPlace, Aes256Gcm, KeyInit, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use hkdf::Hkdf;
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

const VERSION: u8 = 2;
const CAP_PQ: u64 = 1;
const CAP_STREAM: u64 = 1 << 3;
const CAP_DATAGRAM: u64 = 1 << 4;
const CAP_DATAGRAM_PACKET: u64 = 1 << 19;
const CAP_BACK: u64 = 1 << 12;
const CAPS: u64 = CAP_PQ | CAP_STREAM | CAP_DATAGRAM | CAP_DATAGRAM_PACKET | CAP_BACK;
const PATHS: usize = 16;
const LIMIT: u64 = 1 << 56;
const PHASE: u8 = 0x80;
const HEADER: usize = 12;
const TAG: usize = 16;
const PREFIX: usize = 17;
const TLS_HEADER: [u8; 3] = [0x17, 3, 3];

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Raw,
    Obfs,
    Tls,
}

impl Mode {
    fn prefix(self) -> usize {
        match self {
            Self::Raw => 0,
            Self::Obfs | Self::Tls => PREFIX,
        }
    }
}

fn expand(hkdf: &Hkdf<Sha256>, info: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0; 32]);
    hkdf.expand_multi_info(info, key.as_mut())
        .expect("SHA-256 HKDF supports 32-byte outputs");
    key
}

struct Keys {
    psk: Zeroizing<[u8; 32]>,
    mask: Zeroizing<[u8; 32]>,
    quic: quic::DataKeys,
}

#[derive(Clone)]
pub(crate) struct Credentials(Arc<Keys>);

impl Credentials {
    /// Each derivation needs 64 MiB. Bound memory across all concurrent node
    /// checks, including jobs whose waiting callers have timed out.
    pub(crate) async fn derive(password: String) -> io::Result<Self> {
        // Packet tunnel extensions share a much smaller memory budget.
        const JOBS: usize = if cfg!(any(target_os = "ios", target_os = "android")) {
            1
        } else {
            2
        };
        static SLOTS: Semaphore = Semaphore::const_new(JOBS);
        let password = Zeroizing::new(password);
        let slot = SLOTS.acquire().await.map_err(io::Error::other)?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            Self::new(&password)
        })
        .await
        .map_err(io::Error::other)?
    }

    fn new(password: &str) -> io::Result<Self> {
        if password.is_empty() {
            return Err(invalid("tsubasa: empty password"));
        }
        let params = Params::new(64 * 1024, 3, 4, Some(32))
            .map_err(|_| invalid("tsubasa: invalid Argon2id parameters"))?;
        let mut psk = Zeroizing::new([0; 32]);
        // A heap allocator may cache a freed 64 MiB allocation for the
        // lifetime of the process. An anonymous mapping releases the pages
        // when this scope ends, even on an early error.
        {
            use argon2::Block;
            let count = params.block_count();
            let mut scratch = memmap2::MmapMut::map_anon(count * std::mem::size_of::<Block>())?;
            let ptr = scratch.as_mut_ptr().cast::<Block>();
            if !ptr.is_aligned() {
                return Err(io::Error::other("unaligned tsubasa workspace"));
            }
            // SAFETY: the exclusive mapping has space for exactly count
            // aligned Blocks. Initialize each before constructing the slice.
            // The slice is used only here, while scratch is still mapped.
            let blocks = unsafe {
                for index in 0..count {
                    ptr.add(index).write(Block::default());
                }
                std::slice::from_raw_parts_mut(ptr, count)
            };
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
                .hash_password_into_with_memory(
                    password.as_bytes(),
                    b"tsubasa-psk-v1\0\0",
                    psk.as_mut(),
                    blocks,
                )
                .map_err(|_| invalid("tsubasa: credential derivation failed"))?;
        }
        let mask = Sha256::new()
            .chain_update(b"tsubasa-obfs-v1\0")
            .chain_update(psk.as_slice())
            .finalize();
        Ok(Self(Arc::new(Keys {
            quic: quic::DataKeys::new(psk.as_ref()),
            psk,
            mask: Zeroizing::new(mask.into()),
        })))
    }

    fn hello_key(&self, client: &[u8], server: &[u8]) -> Aes256Gcm {
        let hkdf = Hkdf::from_prk(self.0.psk.as_ref()).expect("32-byte SHA-256 PRK");
        let key = expand(&hkdf, &[b"tsubasa-handshake-v1|", client, server]);
        Aes256Gcm::new(key.as_ref().into())
    }

    fn mask_stream(&self, nonce: &[u8]) -> ctr::Ctr128BE<aes::Aes256> {
        let mut counter = [0; 16];
        counter[..12].copy_from_slice(nonce);
        ctr::Ctr128BE::<aes::Aes256>::new(self.0.mask.as_ref().into(), &counter.into())
    }

    // In the long-header mode the same wrapper covers hello and data packets.
    // Incoming prefixes are independent of our own outgoing prefix setting.
    fn wrap(&self, mode: Mode, packet: &mut [u8]) {
        if mode == Mode::Raw {
            return;
        }
        let (prefix, data) = packet.split_at_mut(PREFIX);
        OsRng.fill_bytes(prefix);
        if mode == Mode::Tls {
            prefix[..3].copy_from_slice(&TLS_HEADER);
            prefix[3..5].copy_from_slice(&((data.len() + 12) as u16).to_be_bytes());
        }
        self.mask_stream(&prefix[5..]).apply_keystream(data);
    }

    /// Unauthenticated routing hint for a listener. Only Wire::open may accept
    /// a packet or update the receiver's session and replay state.
    pub(crate) fn obfs_id(&self, packet: &[u8]) -> Option<u32> {
        let mut id: [u8; 4] = packet.get(PREFIX..PREFIX + 4)?.try_into().ok()?;
        self.mask_stream(&packet[5..PREFIX])
            .apply_keystream(&mut id);
        Some(u32::from_be_bytes(id))
    }
}

struct Transcript<'a> {
    private: &'a StaticSecret,
    peer: &'a PublicKey,
    encapsulation_key: &'a [u8],
    ciphertext: &'a [u8],
    kem_secret: &'a [u8],
    client: bool,
}

struct Traffic {
    tx: Aes256Gcm,
    rx: Aes256Gcm,
}

impl Transcript<'_> {
    fn traffic(&self, credentials: &Credentials, caps: u64) -> io::Result<Traffic> {
        let dh = self.private.diffie_hellman(self.peer);
        if !dh.was_contributory() {
            return Err(invalid("tsubasa: invalid X25519 public key"));
        }
        let local = PublicKey::from(self.private);
        let (a, b) = if self.client {
            (&local, self.peer)
        } else {
            (self.peer, &local)
        };
        let prk = Hkdf::<Sha256>::new(Some(credentials.0.psk.as_ref()), dh.as_bytes());
        let chain = expand(
            &prk,
            &[
                b"tsubasa chain v1|",
                a.as_bytes(),
                b.as_bytes(),
                &[VERSION],
                &caps.to_le_bytes(),
            ],
        );
        let hash = Sha256::new()
            .chain_update(b"tsubasa-hybrid-v1|")
            .chain_update(self.encapsulation_key)
            .chain_update(self.ciphertext)
            .finalize();
        let secret = Hkdf::<Sha256>::new(Some(chain.as_ref()), self.kem_secret);
        let up = expand(&secret, &[b"tsubasa key c2s pq v1|", &hash]);
        let down = expand(&secret, &[b"tsubasa key s2c pq v1|", &hash]);
        let (tx, rx) = if self.client { (up, down) } else { (down, up) };
        Ok(Traffic {
            tx: Aes256Gcm::new(tx.as_ref().into()),
            rx: Aes256Gcm::new(rx.as_ref().into()),
        })
    }
}

const WINDOW: u64 = 8192;

struct Replay {
    next: u64,
    bitmap: [u64; WINDOW as usize / 64],
}

impl Replay {
    fn new() -> Self {
        Self {
            next: 0,
            bitmap: [0; WINDOW as usize / 64],
        }
    }

    fn accept(&mut self, seq: u64) -> bool {
        if seq + WINDOW < self.next {
            return false;
        }
        if seq >= self.next {
            if seq + 1 - self.next >= WINDOW {
                self.bitmap.fill(0);
            } else {
                // Clear every slot reused by the advancing circular window.
                let mut n = self.next;
                while n <= seq {
                    let pos = (n % WINDOW) as usize;
                    if n.is_multiple_of(64) && seq - n >= 63 {
                        self.bitmap[pos / 64] = 0;
                        n += 64;
                    } else {
                        self.bitmap[pos / 64] &= !(1 << (pos % 64));
                        n += 1;
                    }
                }
            }
            self.next = seq + 1;
        }
        let pos = (seq % WINDOW) as usize;
        let bit = 1 << (pos % 64);
        let word = &mut self.bitmap[pos / 64];
        let fresh = *word & bit == 0;
        *word |= bit;
        fresh
    }
}

#[derive(Clone, Copy)]
enum Transport {
    Native(Mode),
    Quic { client: bool },
}

impl Transport {
    fn prefix(self, sending: bool) -> usize {
        match self {
            Self::Native(mode) => mode.prefix(),
            Self::Quic { client } if client == sending => 9,
            Self::Quic { .. } => 1,
        }
    }
}

/// Sequence numbers are bound to a key phase and path. Never clone this
/// object or reset a counter when the socket for a path is replaced.
pub(crate) struct Wire {
    credentials: Credentials,
    id: u32,
    caps: u64,
    transport: Transport,
    keys: Box<Traffic>,
    seq: [u64; PATHS],
    seen: [Option<Box<Replay>>; PATHS],
}

impl Wire {
    fn new(
        credentials: Credentials,
        id: u32,
        peer_caps: u64,
        transport: Transport,
        transcript: Transcript<'_>,
    ) -> io::Result<Self> {
        let caps = peer_caps
            & match transport {
                Transport::Native(_) => CAPS,
                Transport::Quic { .. } => quic::CAPS,
            };
        let keys = Box::new(transcript.traffic(&credentials, caps)?);
        Ok(Self {
            credentials,
            id,
            caps,
            transport,
            keys,
            seq: [0; PATHS],
            seen: std::array::from_fn(|_| None),
        })
    }

    pub(crate) fn id(&self) -> u32 {
        self.id
    }

    pub(crate) fn supports_udp(&self) -> bool {
        self.caps & CAP_DATAGRAM != 0
    }

    pub(super) fn datagram_packets(&self) -> bool {
        self.caps & CAP_DATAGRAM_PACKET != 0
    }

    pub(crate) fn overhead(&self) -> usize {
        self.transport.prefix(true) + HEADER + TAG
    }

    pub(crate) fn seal(&mut self, path: u8, frame: &[u8]) -> io::Result<Vec<u8>> {
        if frame.is_empty() || frame.len() > 65507 - self.overhead() {
            return Err(invalid("tsubasa: invalid UDP payload length"));
        }
        let seq = self
            .seq
            .get_mut(path as usize)
            .ok_or_else(|| invalid("tsubasa: invalid path"))?;
        if *seq >= LIMIT {
            return Err(invalid("tsubasa: session key exhausted"));
        }
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&seq.to_be_bytes());
        nonce[4] = PHASE | path;
        *seq += 1;
        let mut packet = Vec::with_capacity(self.overhead() + frame.len());
        packet.resize(self.transport.prefix(true), 0);
        packet.extend_from_slice(&self.id.to_be_bytes());
        packet.extend_from_slice(&nonce[4..]);
        packet.extend_from_slice(frame);
        let (header, body) = packet[self.transport.prefix(true)..].split_at_mut(HEADER);
        let tag = self
            .keys
            .tx
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), header, body)
            .map_err(|_| invalid("tsubasa: packet encryption failed"))?;
        packet.extend_from_slice(&tag);
        match self.transport {
            Transport::Native(mode) => self.credentials.wrap(mode, &mut packet),
            Transport::Quic { client } => {
                self.credentials
                    .0
                    .quic
                    .protect(&mut packet, client, self.id, path)
            }
        }
        Ok(packet)
    }

    /// Return the authenticated path, packet number and plaintext exactly once.
    pub(crate) fn open(&mut self, packet: &[u8]) -> Option<(u8, u64, Vec<u8>)> {
        let prefix = self.transport.prefix(false);
        if packet.len() <= prefix + HEADER + TAG || packet.len() > 65507 {
            return None;
        }
        // Keep the header on the stack. The body becomes the caller's
        // plaintext buffer without shifting the full frame after decryption.
        let mut header: [u8; HEADER] = packet[prefix..prefix + HEADER].try_into().ok()?;
        let ciphertext = &packet[prefix + HEADER..];
        let mut data = match self.transport {
            Transport::Native(Mode::Raw) => ciphertext.to_vec(),
            Transport::Native(_) => {
                let mut stream = self.credentials.mask_stream(&packet[5..PREFIX]);
                stream.apply_keystream(&mut header);
                let mut body = ciphertext.to_vec();
                stream.apply_keystream(&mut body);
                body
            }
            Transport::Quic { client } => {
                self.credentials
                    .0
                    .quic
                    .unprotect(packet, &mut header, client, self.id)?;
                ciphertext.to_vec()
            }
        };
        let path = header[4] ^ PHASE;
        if header[..4] != self.id.to_be_bytes() || path as usize >= PATHS {
            return None;
        }
        let mut nonce = [0; 12];
        nonce[4..].copy_from_slice(&header[4..]);
        let seq = u64::from_be_bytes(header[4..].try_into().ok()?) & (LIMIT - 1);
        self.keys
            .rx
            .decrypt_in_place(Nonce::from_slice(&nonce), &header, &mut data)
            .ok()?;
        let window = self.seen[path as usize].get_or_insert_with(|| Box::new(Replay::new()));
        if !window.accept(seq) {
            return None;
        }
        Some((path, seq, data))
    }
}

#[cfg(test)]
mod tests;
