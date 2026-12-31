// SPDX-License-Identifier: GPL-3.0-only
// Derived from MetaCubeX/mihomo@4629332, transport/sudoku/tsudoku.
// See native-kernel/THIRD_PARTY_NOTICES.md and COPYING.GPL-3.0.
//! Authenticated client handshake. On TCP the server replies with its
//! first data, so the initial OPEN must travel with the client hello.
use super::{
    codec::{mac, Ascii},
    invalid, Key, TsudokuOutbound,
};
use hkdf::Hkdf;
use rand::Rng;
use sha2::{Digest, Sha256};
use shake::{ExtendableOutput, Shake256, XofReader};
use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt};
use x25519_dalek::{PublicKey, StaticSecret};

#[derive(Clone)]
struct Transcript {
    hash: Key,
    chain: Key,
}

fn expand(h: &Hkdf<Sha256>, label: &[u8]) -> Key {
    let mut out = [0; 32];
    h.expand(label, &mut out).expect("32-byte HKDF output");
    out
}

fn auth() -> io::Error {
    invalid("Sudoku v2 authentication failed")
}

impl Transcript {
    fn new(server: &Key) -> Self {
        let hash = Sha256::new()
            .chain_update(b"tsudoku/1")
            .chain_update(server)
            .finalize()
            .into();
        Self { hash, chain: hash }
    }
    fn absorb(&mut self, bytes: &[u8]) {
        self.hash = Sha256::new()
            .chain_update(self.hash)
            .chain_update(bytes)
            .finalize()
            .into()
    }
    fn mix(&mut self, secret: &StaticSecret, peer: &PublicKey) -> io::Result<Key> {
        let dh = secret.diffie_hellman(peer);
        if !dh.was_contributory() {
            return Err(auth());
        }
        let hk = Hkdf::<Sha256>::new(Some(&self.chain), dh.as_bytes());
        self.chain = expand(&hk, b"ck");
        Ok(expand(&hk, b"k"))
    }
    fn derive(&self, label: &[u8]) -> Key {
        expand(&Hkdf::from_prk(&self.chain).expect("32-byte PRK"), label)
    }
    fn tag(&self, k: &Key, body: &[u8]) -> [u8; 16] {
        mac(k, &[&self.hash, body])[..16].try_into().unwrap()
    }
}

pub(super) fn mask(prefix: &[u8], key: &[u8], bytes: &mut [u8]) {
    let mut shake = Shake256::default();
    shake::Update::update(&mut shake, prefix);
    shake::Update::update(&mut shake, key);
    let mut stream = vec![0; bytes.len()];
    shake.finalize_xof().read(&mut stream);
    for (b, k) in bytes.iter_mut().zip(stream) {
        *b ^= k;
    }
}

pub(super) struct Hello {
    pub up: Key,
    ephemeral: StaticSecret,
    user: StaticSecret,
    down: Ascii,
    transcript: Transcript,
}

pub(super) struct Reply {
    pub down: Key,
    pub export: Key,
}

impl Hello {
    pub fn start(option: &TsudokuOutbound, udp: bool) -> io::Result<(Self, Vec<u8>)> {
        let user = option.private_key();
        let server = PublicKey::from(option.server_key);
        let ephemeral = StaticSecret::random_from_rng(rand::rngs::OsRng);
        let mut t = Transcript::new(server.as_bytes());
        let mut msg = PublicKey::from(&ephemeral).as_bytes().to_vec();
        t.absorb(&msg);
        let k = t.mix(&ephemeral, &server)?;
        let max_pad = if udp {
            ((350 * 65536 / (65536 + option.rate)) - 70).min(255)
        } else {
            255
        };
        let padding = rand::thread_rng().gen_range(0..=max_pad as u8);
        let mut body = vec![0; 10 + padding as usize];
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        body[..8].copy_from_slice(&(now.as_millis() as u64).to_be_bytes());
        body[9] = padding;
        let uid = Sha256::digest(user.as_bytes());
        msg.extend_from_slice(&uid[..8]);
        msg.extend_from_slice(&(body.len() as u16).to_be_bytes());
        mask(b"head", &k, &mut msg[32..]);
        t.absorb(&msg[32..]);
        let k = t.mix(&user, &server)?;
        mask(b"body", &k, &mut body);
        body.extend_from_slice(&t.tag(&k, &body));
        t.absorb(&body);
        msg.extend(body);
        let wire = Ascii::new(server.as_bytes(), option.entropy, true).encode(&msg, option.rate);
        Ok((
            Self {
                up: t.derive(b"c2s"),
                ephemeral,
                user,
                down: Ascii::new(server.as_bytes(), option.entropy, false),
                transcript: t,
            },
            wire,
        ))
    }

    pub async fn finish(&self, reader: &mut (impl AsyncRead + Unpin)) -> io::Result<Reply> {
        // A failed packet attempt must leave the transcript retryable.
        let mut t = self.transcript.clone();
        let mut reader = reader.take(16 * 1024);
        let mut head = [0; 34];
        self.down.read(&mut reader, &mut head).await?;
        let peer = PublicKey::from(<[u8; 32]>::try_from(&head[..32]).unwrap());
        t.absorb(peer.as_bytes());
        t.mix(&self.ephemeral, &peer)?;
        let k = t.mix(&self.user, &peer)?;
        t.absorb(&head[32..]);
        mask(b"head", &k, &mut head[32..]);
        let len = u16::from_be_bytes([head[32], head[33]]) as usize;
        if len > 1024 {
            return Err(auth());
        }
        let mut body = vec![0; len + 16];
        self.down.read(&mut reader, &mut body).await?;
        if !bool::from(t.tag(&k, &body[..len]).ct_eq(&body[len..])) {
            return Err(auth());
        }
        t.absorb(&body);
        Ok(Reply {
            down: t.derive(b"s2c"),
            export: t.derive(b"export"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn authenticates_the_reply_before_decoding_any_packed_data() {
        let server = [7; 32];
        let hello = Hello {
            up: [1; 32],
            ephemeral: StaticSecret::from([4; 32]),
            user: StaticSecret::from([5; 32]),
            down: Ascii::new(&server, false, false),
            transcript: Transcript::new(&server),
        };
        let peer = StaticSecret::from([6; 32]);
        let mut response = PublicKey::from(&peer).as_bytes().to_vec();
        let mut transcript = hello.transcript.clone();
        transcript.absorb(&response);
        transcript
            .mix(&peer, &PublicKey::from(&hello.ephemeral))
            .unwrap();
        let k = transcript
            .mix(&peer, &PublicKey::from(&hello.user))
            .unwrap();
        let mut body = vec![0, 0];
        let mut len = (body.len() as u16).to_be_bytes();
        mask(b"head", &k, &mut len);
        transcript.absorb(&len);
        response.extend(len);
        mask(b"body", &k, &mut body);
        body.extend(transcript.tag(&k, &body));
        transcript.absorb(&body);
        response.extend(body);
        let mut corrupted = response.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        let bad = hello.down.encode(&corrupted, 0);
        assert!(hello.finish(&mut bad.as_slice()).await.is_err());
        // A malformed datagram must not poison the next authenticated reply.
        let mut wire = hello.down.encode(&response, 0);
        wire.extend_from_slice(b"extra");
        let mut input = wire.as_slice();
        let reply = hello.finish(&mut input).await.unwrap();
        assert_eq!(reply.down, transcript.derive(b"s2c"));
        assert_eq!(reply.export, transcript.derive(b"export"));
        assert_eq!(input, b"extra");
    }
}
