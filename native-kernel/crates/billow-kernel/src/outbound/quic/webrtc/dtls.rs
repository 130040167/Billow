//! DTLS 1.2 for the single-flight messages used by Mihomo's
//! transport/webrtc-obfs (GPL-3.0, 4629332). The outer certificate is ephemeral.
//! Server authentication of the proxy itself remains with QUIC's TLS layer.

use std::io;

mod server;
pub(super) use server::Acceptor;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes128Gcm, KeyInit};
use ring::{hmac, signature};
use rustls::pki_types::CertificateDer;
use rustls::server::ParsedCertificate;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use x25519_dalek::{EphemeralSecret, PublicKey};
use zeroize::Zeroizing;

const HANDSHAKE: u8 = 22;
const CHANGE_CIPHER_SPEC: u8 = 20;
const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const HELLO_VERIFY: u8 = 3;
const CERTIFICATE: u8 = 11;
const SERVER_KEY_EXCHANGE: u8 = 12;
const SERVER_HELLO_DONE: u8 = 14;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;
const DTLS_12: [u8; 2] = [0xfe, 0xfd];
const USE_SRTP: &[u8] = &[0, 2, 0, 7, 0]; // SRTP_AEAD_AES_128_GCM, no MKI
const EPOCH_ONE: u64 = 1 << 48;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid WebRTC DTLS handshake")
}

fn take<'a>(buf: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    let (head, tail) = buf.split_at_checked(n).ok_or_else(invalid)?;
    *buf = tail;
    Ok(head)
}

fn u16be(bytes: &[u8]) -> usize {
    u16::from_be_bytes([bytes[0], bytes[1]]) as usize
}

fn u24be(bytes: &[u8]) -> usize {
    (usize::from(bytes[0]) << 16) | u16be(&bytes[1..])
}

fn put_vector(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u16).to_be_bytes());
    buf.extend_from_slice(data);
}

// Sequence numbers consist of a 16-bit epoch and a 48-bit counter.
fn record(kind: u8, seq: u64, data: &[u8]) -> Vec<u8> {
    let mut rec = vec![kind];
    rec.extend_from_slice(&DTLS_12);
    rec.extend_from_slice(&seq.to_be_bytes());
    put_vector(&mut rec, data);
    rec
}

fn handshake(kind: u8, seq: u16, body: &[u8]) -> Vec<u8> {
    let mut hs = vec![kind];
    let len = (body.len() as u32).to_be_bytes();
    hs.extend_from_slice(&len[1..]);
    hs.extend_from_slice(&seq.to_be_bytes());
    hs.extend_from_slice(&[0; 3]); // fragment offset
    hs.extend_from_slice(&len[1..]);
    hs.extend_from_slice(body);
    hs
}

fn parse_record<'a>(buf: &mut &'a [u8], kind: u8, epoch: u16) -> io::Result<(u64, &'a [u8])> {
    let header = take(buf, 13)?;
    if header[0] != kind || header[1..3] != DTLS_12 || header[3..5] != epoch.to_be_bytes() {
        return Err(invalid());
    }
    let seq = u64::from_be_bytes(header[3..11].try_into().unwrap());
    Ok((seq, take(buf, u16be(&header[11..]))?))
}

fn parse_handshake(msg: &[u8], kind: u8) -> io::Result<&[u8]> {
    if msg.len() < 12
        || msg[0] != kind
        || u24be(&msg[1..]) != msg.len() - 12
        || msg[6..9] != [0; 3]
        || msg[9..12] != msg[1..4]
    {
        return Err(invalid());
    }
    Ok(&msg[12..])
}

fn next_handshake<'a>(
    buf: &mut &'a [u8],
    kind: u8,
    transcript: &mut Sha256,
) -> io::Result<&'a [u8]> {
    let (_, msg) = parse_record(buf, HANDSHAKE, 0)?;
    let body = parse_handshake(msg, kind)?;
    transcript.update(msg);
    Ok(body)
}

fn client_hello(random: &[u8; 32], cookie: &[u8]) -> Vec<u8> {
    let mut body = DTLS_12.to_vec();
    body.extend_from_slice(random);
    body.extend_from_slice(&[0, cookie.len() as u8]); // empty session id
    body.extend_from_slice(cookie);
    put_vector(&mut body, &[0xc0, 0x2b]); // TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256
    body.extend_from_slice(&[1, 0]); // null compression
    let mut extensions = Vec::new();
    for (id, value) in [
        (0xff01u16, &[0][..]), // renegotiation info
        (10, &[0, 2, 0, 29]),  // X25519
        (11, &[1, 0]),         // uncompressed points
        (13, &[0, 2, 4, 3]),   // P-256 ECDSA with SHA-256
        (14, USE_SRTP),
        (23, &[]), // extended master secret
    ] {
        extensions.extend_from_slice(&id.to_be_bytes());
        put_vector(&mut extensions, value);
    }
    put_vector(&mut body, &extensions);
    handshake(CLIENT_HELLO, u16::from(!cookie.is_empty()), &body)
}

pub(super) fn initial(random: &[u8; 32]) -> Vec<u8> {
    let mut hello = record(HANDSHAKE, 0, &client_hello(random, &[]));
    hello[2] = 0xff; // DTLS 1.0 compatibility for the first ClientHello
    hello
}

pub(super) struct Hello {
    pub flight: Vec<u8>,
    random: [u8; 32],
}

impl Hello {
    pub(super) fn retry(random: [u8; 32], mut reply: &[u8]) -> io::Result<Self> {
        let (_, msg) = parse_record(&mut reply, HANDSHAKE, 0)?;
        let verify = parse_handshake(msg, HELLO_VERIFY)?;
        if !reply.is_empty()
            || verify.len() < 4
            || verify[..2] != DTLS_12
            || verify[2] as usize != verify.len() - 3
        {
            return Err(invalid());
        }
        let flight = record(HANDSHAKE, 1, &client_hello(&random, &verify[3..]));
        Ok(Self { flight, random })
    }

    pub(super) fn accept(&self, mut reply: &[u8]) -> io::Result<Finish> {
        let mut transcript = Sha256::new();
        transcript.update(&self.flight[13..]);
        let server_random =
            server_hello(next_handshake(&mut reply, SERVER_HELLO, &mut transcript)?)?;
        let cert = next_handshake(&mut reply, CERTIFICATE, &mut transcript)?;
        let exchange = next_handshake(&mut reply, SERVER_KEY_EXCHANGE, &mut transcript)?;
        let done = next_handshake(&mut reply, SERVER_HELLO_DONE, &mut transcript)?;
        if !done.is_empty() || !reply.is_empty() {
            return Err(invalid());
        }
        let mut randoms = [0; 64];
        randoms[..32].copy_from_slice(&self.random);
        randoms[32..].copy_from_slice(server_random);
        let peer = verify_exchange(cert, exchange, &randoms)?;
        let client = EphemeralSecret::random_from_rng(rand::rngs::OsRng);
        let mut public = vec![32];
        public.extend_from_slice(PublicKey::from(&client).as_bytes());
        let shared = client.diffie_hellman(&peer);
        if !shared.was_contributory() {
            return Err(invalid());
        }
        let cke = handshake(CLIENT_KEY_EXCHANGE, 2, &public);
        transcript.update(&cke);
        let master = prf::<48>(
            shared.as_bytes(),
            b"extended master secret",
            &transcript.clone().finalize(),
        );
        let keys = prf::<40>(
            &master[..],
            b"key expansion",
            &[server_random, &self.random].concat(),
        );
        let mut flight = record(HANDSHAKE, 2, &cke);
        flight.extend(record(CHANGE_CIPHER_SPEC, 3, &[1]));
        let verify = prf::<12>(
            &master[..],
            b"client finished",
            &transcript.clone().finalize(),
        );
        let finished = handshake(FINISHED, 3, &verify[..]);
        transcript.update(&finished);
        flight.extend(seal_finished(&keys[..16], &keys[32..36], &finished)?);
        Ok(Finish {
            flight,
            expected: prf::<12>(&master[..], b"server finished", &transcript.finalize()),
            material: prf::<56>(&master[..], b"EXTRACTOR-dtls_srtp", &randoms),
            keys,
        })
    }
}

fn server_hello(mut body: &[u8]) -> io::Result<&[u8]> {
    let header = take(&mut body, 40)?;
    if header[..2] != DTLS_12
        || header[34..38] != [0, 0xc0, 0x2b, 0]
        || u16be(&header[38..]) != body.len()
    {
        return Err(invalid());
    }
    require_extensions(body)?;
    Ok(&header[2..34])
}

fn require_extensions(mut body: &[u8]) -> io::Result<()> {
    let (mut srtp, mut ems) = (false, false);
    while !body.is_empty() {
        let ext = take(&mut body, 4)?;
        let value = take(&mut body, u16be(&ext[2..]))?;
        match u16be(ext) {
            14 if !srtp && value == USE_SRTP => srtp = true,
            23 if !ems && value.is_empty() => ems = true,
            14 | 23 => return Err(invalid()),
            _ => {}
        }
    }
    if !(srtp && ems) {
        return Err(invalid());
    }
    Ok(())
}

fn verify_exchange(cert: &[u8], exchange: &[u8], randoms: &[u8; 64]) -> io::Result<PublicKey> {
    if cert.len() < 6
        || u24be(cert) != cert.len() - 3
        || u24be(&cert[3..]) != cert.len() - 6
        || exchange.len() < 40
        || exchange[..4] != [3, 0, 29, 32]
        || exchange[36..38] != [4, 3]
        || u16be(&exchange[38..]) != exchange.len() - 40
    {
        return Err(invalid());
    }
    let der = CertificateDer::from(&cert[6..]);
    let spki = ParsedCertificate::try_from(&der)
        .map_err(|_| invalid())?
        .subject_public_key_info();
    // id-ecPublicKey, prime256v1, uncompressed SEC1 point.
    const P256_SPKI: &[u8] = b"\x30\x59\x30\x13\x06\x07\x2a\x86\x48\xce\x3d\x02\x01\x06\x08\x2a\x86\x48\xce\x3d\x03\x01\x07\x03\x42\x00";
    let point = spki.as_ref().strip_prefix(P256_SPKI).ok_or_else(invalid)?;
    let signed = [&randoms[..], &exchange[..36]].concat();
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, point)
        .verify(&signed, &exchange[40..])
        .map_err(|_| invalid())?;
    let key: [u8; 32] = exchange[4..36].try_into().unwrap();
    Ok(PublicKey::from(key))
}

fn nonce(iv: &[u8], explicit: &[u8]) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[..4].copy_from_slice(iv);
    nonce[4..].copy_from_slice(explicit);
    nonce
}

// A Finished message is always a 12 byte handshake header and 12 bytes of data.
fn aad(seq: u64) -> [u8; 13] {
    let mut aad = [0; 13];
    aad[..8].copy_from_slice(&seq.to_be_bytes());
    aad[8..].copy_from_slice(&[HANDSHAKE, 0xfe, 0xfd, 0, 24]);
    aad
}

fn seal_finished(key: &[u8], iv: &[u8], message: &[u8]) -> io::Result<Vec<u8>> {
    let explicit = EPOCH_ONE.to_be_bytes();
    let mut encrypted = explicit.to_vec();
    encrypted.extend(
        Aes128Gcm::new(key.into())
            .encrypt(
                (&nonce(iv, &explicit)).into(),
                Payload {
                    msg: message,
                    aad: &aad(EPOCH_ONE),
                },
            )
            .map_err(|_| invalid())?,
    );
    Ok(record(HANDSHAKE, EPOCH_ONE, &encrypted))
}

fn open_finished(
    key: &[u8],
    iv: &[u8],
    mut reply: &[u8],
    expected: &[u8; 12],
) -> io::Result<Vec<u8>> {
    if parse_record(&mut reply, CHANGE_CIPHER_SPEC, 0)?.1 != [1] {
        return Err(invalid());
    }
    let (seq, payload) = parse_record(&mut reply, HANDSHAKE, 1)?;
    if !reply.is_empty() || payload.len() != 8 + 24 + 16 {
        return Err(invalid());
    }
    let msg = Aes128Gcm::new(key.into())
        .decrypt(
            (&nonce(iv, &payload[..8])).into(),
            Payload {
                msg: &payload[8..],
                aad: &aad(seq),
            },
        )
        .map_err(|_| invalid())?;
    let verify = parse_handshake(&msg, FINISHED)?;
    if !bool::from(verify.ct_eq(expected)) {
        return Err(invalid());
    }
    Ok(msg)
}

pub(super) struct Finish {
    pub flight: Vec<u8>,
    keys: Zeroizing<[u8; 40]>,
    expected: Zeroizing<[u8; 12]>,
    material: Zeroizing<[u8; 56]>,
}

impl Finish {
    pub(super) fn accept(&self, reply: &[u8]) -> io::Result<()> {
        open_finished(
            &self.keys[16..32],
            &self.keys[36..40],
            reply,
            &self.expected,
        )
        .map(drop)
    }

    pub(super) fn material(self) -> Zeroizing<[u8; 56]> {
        self.material
    }
}

fn prf<const N: usize>(key: &[u8], label: &[u8], seed: &[u8]) -> Zeroizing<[u8; N]> {
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    let seed = [label, seed].concat();
    let mut out = Zeroizing::new([0; N]);
    let mut a = hmac::sign(&key, &seed);
    for chunk in out.chunks_mut(32) {
        let mut mac = hmac::Context::with_key(&key);
        mac.update(a.as_ref());
        mac.update(&seed);
        chunk.copy_from_slice(&mac.sign().as_ref()[..chunk.len()]);
        a = hmac::sign(&key, a.as_ref());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_and_handshake_lengths_are_checked() {
        let verify = handshake(HELLO_VERIFY, 0, &[0xfe, 0xfd, 2, 21, 42]);
        let mut msg = record(HANDSHAKE, 0, &verify);
        let hello = Hello::retry([0; 32], &msg).unwrap();
        assert!(hello.flight.windows(3).any(|part| part == [2, 21, 42]));
        for n in 0..msg.len() {
            assert!(Hello::retry([0; 32], &msg[..n]).is_err());
        }
        msg[19] = 1;
        assert!(Hello::retry([0; 32], &msg).is_err());
    }

    #[test]
    fn server_must_negotiate_extended_master_secret_and_srtp() {
        let mut msg = vec![0xfe, 0xfd];
        msg.extend_from_slice(&[0; 33]);
        msg.extend_from_slice(&[0xc0, 0x2b, 0]);
        put_vector(&mut msg, &[0, 14, 0, 5, 0, 2, 0, 7, 0, 0, 23, 0, 0]);
        assert!(server_hello(&msg).is_ok());
        msg[50] = 21;
        assert!(server_hello(&msg).is_err());
        msg[50] = 23;
        msg[47] = 6;
        assert!(server_hello(&msg).is_err());
    }
}
