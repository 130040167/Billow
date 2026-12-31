//! Tsubasa carries the hybrid key shares and authenticated hello fields in
//! a TLS 1.3 ClientHello / ServerHello envelope. This is not a TLS session.

use super::super::{
    handshake::{CT_SIZE, EK_SIZE},
    PublicKey, StaticSecret,
};
use super::{initial::integer, Cursor};
use rand::{rngs::OsRng, seq::SliceRandom, RngCore};
use std::collections::HashSet;

const HYBRID: u16 = 0x11ec;
const X25519: u16 = 29;
const ECH: u16 = 0xfe0d;

fn vector(data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u16).to_be_bytes().to_vec();
    out.extend_from_slice(data);
    out
}

fn extension(id: u16, data: &[u8]) -> Vec<u8> {
    [id.to_be_bytes().as_slice(), &vector(data)].concat()
}

fn message(kind: u8, body: Vec<u8>) -> Vec<u8> {
    let mut header = (body.len() as u32).to_be_bytes();
    header[0] = kind;
    [header.as_slice(), &body].concat()
}

fn parameters() -> Vec<u8> {
    let mut params = vec![vec![15, 0]];
    for (id, n) in [
        (1, 30000),
        (3, 1472),
        (4, 15 << 20),
        (5, 6 << 20),
        (6, 6 << 20),
        (7, 6 << 20),
        (8, 100),
        (9, 103),
        (32, 1 << 16),
    ] {
        let mut value = vec![id, 0];
        integer(&mut value, n);
        value[1] = (value.len() - 2) as u8;
        params.push(value);
    }
    params.shuffle(&mut OsRng);
    params.concat()
}

fn prefix() -> Vec<u8> {
    let mut bytes = vec![0; 35];
    bytes[..2].copy_from_slice(&[3, 3]);
    OsRng.fill_bytes(&mut bytes[2..34]);
    bytes
}

fn random_public() -> [u8; 32] {
    PublicKey::from(&StaticSecret::random_from_rng(OsRng)).to_bytes()
}

pub(super) fn client(name: &str, share: &[u8], sealed: &[u8], browser: bool) -> Vec<u8> {
    let mut body = prefix();
    body.extend_from_slice(&[0, 6, 0x13, 1, 0x13, 2, 0x13, 3, 1, 0]);
    let single = if browser {
        random_public()
    } else {
        share[EK_SIZE..].try_into().unwrap()
    };
    let shares = [extension(HYBRID, share), extension(X25519, &single)].concat();
    let mut ech = vec![0, 0, 1, 0, 1, OsRng.next_u32() as u8];
    ech.extend_from_slice(&vector(&random_public()));
    ech.extend_from_slice(&vector(sealed));
    let mut extensions = [
        extension(0, &vector(&[vec![0], vector(name.as_bytes())].concat())),
        extension(5, &[1, 0, 0, 0, 0]),
        extension(10, &[0, 8, 0x11, 0xec, 0, 29, 0, 23, 0, 24]),
        extension(13, &[0, 16, 4, 3, 8, 4, 4, 1, 5, 3, 8, 5, 5, 1, 8, 6, 6, 1]),
        extension(16, &[0, 3, 2, b'h', b'3']),
        extension(18, &[]),
        extension(27, &[2, 0, 2]),
        extension(43, &[2, 3, 4]),
        extension(45, &[1, 1]),
        extension(57, &parameters()),
        extension(51, &vector(&shares)),
        extension(ECH, &ech),
    ];
    extensions.shuffle(&mut OsRng);
    body.extend_from_slice(&vector(&extensions.concat()));
    message(1, body)
}

pub(super) fn server(suite: u16, share: &[u8]) -> Vec<u8> {
    let mut body = prefix();
    body.extend_from_slice(&suite.to_be_bytes());
    body.push(0);
    body.extend_from_slice(&vector(
        &[
            extension(43, &[3, 4]),
            extension(51, &extension(HYBRID, share)),
        ]
        .concat(),
    ));
    message(2, body)
}

pub(super) struct Hello<'a> {
    pub suite: u16,
    pub share: &'a [u8],
    pub payload: &'a [u8],
}

pub(super) fn parse(data: &[u8], server: bool) -> Option<Hello<'_>> {
    let mut r = Cursor(data);
    if r.byte()? != 1 + u8::from(server) || r.u24()? != r.0.len() || r.word()? != 0x0303 {
        return None;
    }
    r.take(32)?;
    if !r.short()?.is_empty() {
        return None;
    }
    let suite = if server {
        let suite = r.word()?;
        if r.byte()? != 0 || !(0x1301..=0x1303).contains(&suite) {
            return None;
        }
        suite
    } else {
        let suites = r.vector()?;
        if suites.len() % 2 != 0 || r.short()?.is_empty() {
            return None;
        }
        suites
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_be_bytes([p[0], p[1]]))
            .find(|s| (0x1301..=0x1303).contains(s))?
    };
    let mut ext = Cursor(r.vector()?);
    if !r.0.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut share = None;
    let mut single = false;
    let mut payload = &[][..];
    let mut tls13 = false;
    while !ext.0.is_empty() {
        let id = ext.word()?;
        if !seen.insert(id) {
            return None;
        }
        let mut body = Cursor(ext.vector()?);
        match id {
            43 if server => tls13 = body.word()? == 0x0304,
            43 => tls13 = body.short()?.as_chunks::<2>().0.contains(&[3, 4]),
            51 if server => {
                if body.word()? != HYBRID {
                    return None;
                }
                share = Some(body.vector()?);
            }
            51 => {
                let mut keys = Cursor(body.vector()?);
                while !keys.0.is_empty() {
                    let group = keys.word()?;
                    let key = keys.vector()?;
                    if group == HYBRID {
                        share = Some(key);
                    }
                    if group == X25519 && key.len() == 32 {
                        single = true;
                    }
                }
            }
            41 if server && body.word()? == 0 => {}
            ECH if !server => {
                if body.take(5)? != [0, 0, 1, 0, 1] {
                    return None;
                }
                body.byte()?;
                if body.vector()?.len() != 32 {
                    return None;
                }
                payload = body.vector()?;
                if !matches!(payload.len(), 144 | 176 | 208 | 240) {
                    return None;
                }
            }
            _ if server => return None,
            _ => continue,
        }
        if !body.0.is_empty() {
            return None;
        }
    }
    let share = share?;
    let size = if server { CT_SIZE } else { EK_SIZE };
    if !tls13 || share.len() != size + 32 || (!server && (!single || payload.is_empty())) {
        return None;
    }
    Some(Hello {
        suite,
        share,
        payload,
    })
}
