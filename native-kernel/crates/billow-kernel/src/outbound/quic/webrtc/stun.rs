//! Authenticated STUN binding for Mihomo WebRTC (GPL-3.0, 4629332).
//! All lengths on the wire exclude the 20-byte STUN header.

use ring::hmac;
use std::net::SocketAddr;

const COOKIE: u32 = 0x2112a442;
const XOR: u32 = 0x5354554e;
const HEADER: usize = 20;

pub(super) struct Binding {
    request: Vec<u8>,
    key: hmac::Key,
}

fn attr(buf: &mut Vec<u8>, kind: u16, bytes: &[u8]) {
    buf.extend_from_slice(&kind.to_be_bytes());
    buf.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    buf.extend_from_slice(bytes);
    buf.resize(buf.len().next_multiple_of(4), 0);
}

fn sign(buf: &mut Vec<u8>, key: &hmac::Key) {
    // MESSAGE-INTEGRITY includes its own length but excludes the attribute.
    let len = (buf.len() + 24 - HEADER) as u16;
    buf[2..4].copy_from_slice(&len.to_be_bytes());
    let tag = hmac::sign(key, buf);
    attr(buf, 8, tag.as_ref());
    buf[2..4].copy_from_slice(&(len + 8).to_be_bytes());
    let fingerprint = crc32fast::hash(buf) ^ XOR;
    attr(buf, 0x8028, &fingerprint.to_be_bytes());
}

impl Binding {
    pub(super) fn new(password: &[u8]) -> Self {
        let key = stun_key(password);
        let mut request = vec![0, 1, 0, 0];
        request.extend_from_slice(&COOKIE.to_be_bytes());
        request.extend_from_slice(&rand::random::<[u8; 12]>());
        let user = format!(
            "{:08x}:{:08x}",
            rand::random::<u32>(),
            rand::random::<u32>()
        );
        attr(&mut request, 6, user.as_bytes());
        attr(&mut request, 0x24, &2_130_706_431u32.to_be_bytes());
        attr(&mut request, 0x802a, &rand::random::<u64>().to_be_bytes());
        sign(&mut request, &key);
        Self { request, key }
    }

    pub(super) fn request(&self) -> &[u8] {
        &self.request
    }

    /// The Alpha server always appends MESSAGE-INTEGRITY then FINGERPRINT.
    /// Check both, and bind this response to this socket's transaction.
    pub(super) fn accepts(&self, msg: &[u8]) -> bool {
        authenticated(&self.key, msg, [1, 1]) && msg[8..20] == self.request[8..20]
    }
}

fn authenticated(key: &hmac::Key, msg: &[u8], kind: [u8; 2]) -> bool {
    if msg.len() < HEADER + 32
        || msg.len() % 4 != 0
        || msg[..2] != kind
        || msg[4..8] != COOKIE.to_be_bytes()
        || u16::from_be_bytes([msg[2], msg[3]]) as usize != msg.len() - HEADER
    {
        return false;
    }
    let mac = msg.len() - 32;
    let fp = msg.len() - 8;
    if msg[mac..mac + 4] != [0, 8, 0, 20]
        || msg[fp..fp + 4] != [0x80, 0x28, 0, 4]
        || msg[fp + 4..] != (crc32fast::hash(&msg[..fp]) ^ XOR).to_be_bytes()
    {
        return false;
    }
    let mut signed = msg[..mac].to_vec();
    signed[2..4].copy_from_slice(&((fp - HEADER) as u16).to_be_bytes());
    hmac::verify(key, &signed, &msg[mac + 4..fp]).is_ok()
}

pub(super) fn stun_key(password: &[u8]) -> hmac::Key {
    let domain = hmac::Key::new(hmac::HMAC_SHA256, b"aetheria-webrtc-stun-v1");
    let secret = zeroize::Zeroizing::new(hex::encode(hmac::sign(&domain, password).as_ref()));
    hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes())
}

pub(super) fn response(key: &hmac::Key, msg: &[u8], peer: SocketAddr) -> Option<Vec<u8>> {
    if !authenticated(key, msg, [0, 1]) {
        return None;
    }
    let mut reply = msg[..HEADER].to_vec();
    reply[0] = 1;
    let mut address = vec![0, if peer.is_ipv4() { 1 } else { 2 }];
    address.extend_from_slice(&(peer.port() ^ (COOKIE >> 16) as u16).to_be_bytes());
    let ip = match peer.ip() {
        std::net::IpAddr::V4(ip) => ip.octets().to_vec(),
        std::net::IpAddr::V6(ip) => ip.octets().to_vec(),
    };
    address.extend(ip.into_iter().zip(&msg[4..20]).map(|(a, b)| a ^ b));
    attr(&mut reply, 0x20, &address);
    sign(&mut reply, key);
    Some(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn response_requires_matching_transaction_password_and_fingerprint() {
        let binding = Binding::new(b"shared");
        for addr in ["127.0.0.1:1234", "[::1]:5678"] {
            let packet = response(&binding.key, binding.request(), addr.parse().unwrap()).unwrap();
            assert!(binding.accepts(&packet));
            assert!(response(
                &stun_key(b"wrong"),
                binding.request(),
                addr.parse().unwrap()
            )
            .is_none());
        }
        let mut reply = binding.request[..HEADER].to_vec();
        reply[0] = 1;
        attr(&mut reply, 0x20, &[0, 1, 0, 0, 1, 2, 3, 4]);
        let mut wrong = reply.clone();
        sign(&mut reply, &binding.key);
        sign(&mut wrong, &Binding::new(b"wrong").key);
        assert!(binding.accepts(&reply));
        assert!(!binding.accepts(&wrong));
        assert!(!Binding::new(b"shared").accepts(&reply));
        for n in 0..reply.len() {
            assert!(!binding.accepts(&reply[..n]));
        }
        *reply.last_mut().unwrap() ^= 1;
        assert!(!binding.accepts(&reply));
    }
}
