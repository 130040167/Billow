//! Authenticated native hello flights, including the three-piece ("thirds")
//! variant accepted by the Alpha listener. The KEM bytes can be reassembled
//! from any full-rank combination of source and repair pieces.

use super::*;
use aes_gcm::aead::{Aead, Payload};
use ml_kem::{
    ml_kem_768::Ciphertext, Decapsulate, DecapsulationKey768, EncapsulationKey768, Key, KeyExport,
    Seed, B32,
};
use rand::Rng;
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const EK_SIZE: usize = 1184;
pub(super) const CT_SIZE: usize = 1088;
const MAX_HELLO: usize = 600;
const MAX_PIECES: usize = 20;
const MAX_SKEW: u64 = 120;
const VERSIONS: u8 = 1;
const CAPABILITIES: u8 = 2;
const JOIN_PATH: u8 = 3;
const PIECE: u8 = 5;
const LONG_PIECE: u8 = 7;

pub(super) fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct Piece {
    count: u8,
    index: u8,
    bytes: Vec<u8>,
}

impl Piece {
    fn parse(field: &[u8], long: bool, payload: &[u8], size: usize) -> Option<Self> {
        let (&count, field) = field.split_first()?;
        let (&index, field) = field.split_first()?;
        if !(1..=MAX_PIECES).contains(&(count as usize)) {
            return None;
        }
        let width = size.div_ceil(count as usize) + if index >= count { 2 } else { 0 };
        let bytes = if long {
            if !field.is_empty() || payload.len() <= width || payload[0] != 0 {
                return None;
            }
            &payload[payload.len() - width..]
        } else {
            if field.len() != width {
                return None;
            }
            field
        };
        Some(Self {
            count,
            index,
            bytes: bytes.to_vec(),
        })
    }
}

struct Parts {
    symbols: Vec<Option<Vec<u8>>>,
    repairs: Vec<(u32, Vec<u8>)>,
    seen: [bool; 256],
}

impl Parts {
    fn new(count: u8) -> Self {
        Self {
            symbols: vec![None; count as usize],
            repairs: Vec::new(),
            seen: [false; 256],
        }
    }

    fn insert(&mut self, piece: Piece) -> bool {
        let i = piece.index as usize;
        if piece.count as usize != self.symbols.len() || self.seen[i] {
            return false;
        }
        self.seen[i] = true;
        if i < self.symbols.len() {
            self.symbols[i] = Some(piece.bytes);
        } else if self.repairs.len() < self.symbols.len() + 4 {
            self.repairs
                .push((repair_seed((i - self.symbols.len()) as u16), piece.bytes));
        }
        true
    }

    fn join(&mut self, size: usize) -> Option<Vec<u8>> {
        if !recover_symbols(&mut self.symbols, &self.repairs, false) {
            return None;
        }
        let mut data = Vec::with_capacity(size);
        for symbol in self.symbols.iter().flatten() {
            if symbol.len() != size.div_ceil(self.symbols.len()) {
                return None;
            }
            data.extend_from_slice(symbol);
        }
        data.truncate(size);
        Some(data)
    }
}

struct Hello {
    public: [u8; 32],
    caps: u64,
    id: u32,
    piece: Piece,
}

pub(super) struct Fields<'a> {
    pub id: u32,
    pub caps: u64,
    piece: Option<(&'a [u8], bool)>,
    rest: &'a [u8],
}

pub(super) fn fields(mut data: &[u8], reply: bool) -> io::Result<Fields<'_>> {
    let malformed = || invalid("tsubasa: malformed authenticated hello");
    let timestamp = u64::from_be_bytes(data.get(..8).ok_or_else(malformed)?.try_into().unwrap());
    if now_seconds().abs_diff(timestamp) > MAX_SKEW {
        return Err(invalid(
            "tsubasa: handshake timestamp outside clock tolerance",
        ));
    }
    data = &data[8..];
    let mut id = 0;
    if reply {
        id = u32::from_be_bytes(data.get(..4).ok_or_else(malformed)?.try_into().unwrap());
        if id == 0 {
            return Err(invalid("tsubasa: server refused the protocol version"));
        }
        data = &data[4..];
    }
    let mut versions = &[][..];
    let mut caps = 0;
    let mut piece = None;
    while !data.is_empty() && data[0] != 0 {
        let tag = data[0];
        let len = *data.get(1).ok_or_else(malformed)? as usize;
        let field = data.get(2..2 + len).ok_or_else(malformed)?;
        data = &data[2 + len..];
        match tag {
            VERSIONS => versions = field,
            CAPABILITIES => {
                let mut bits = [0; 8];
                let len = len.min(8);
                bits[..len].copy_from_slice(&field[..len]);
                caps = u64::from_le_bytes(bits);
            }
            JOIN_PATH if !field.is_empty() => {
                return Err(invalid("tsubasa: path joins not negotiated"))
            }
            PIECE | LONG_PIECE if piece.is_some() => return Err(malformed()),
            PIECE | LONG_PIECE => piece = Some((field, tag == LONG_PIECE)),
            _ => {}
        }
    }
    let version_ok = if reply {
        versions == [VERSION]
    } else {
        versions.len() == 2 && versions[0] <= VERSION && versions[1] >= VERSION
    };
    if !version_ok || caps & CAP_STREAM == 0 {
        return Err(invalid("tsubasa: peer does not support v2 Streams"));
    }
    if caps & CAP_PQ == 0 {
        return Err(invalid("tsubasa: expected hybrid ML-KEM-768 hello"));
    }
    Ok(Fields {
        id,
        caps,
        piece,
        rest: data,
    })
}

fn parse_payload(data: &[u8], reply: bool, public: [u8; 32]) -> io::Result<Hello> {
    let malformed = || invalid("tsubasa: invalid hybrid hello piece");
    let Fields {
        id,
        caps,
        piece,
        rest,
    } = fields(data, reply)?;
    let (piece, long) = piece.ok_or_else(malformed)?;
    let size = if reply { CT_SIZE } else { EK_SIZE };
    let piece = Piece::parse(piece, long, rest, size).ok_or_else(malformed)?;
    Ok(Hello {
        public,
        caps,
        id,
        piece,
    })
}

fn read_hello(
    credentials: &Credentials,
    mode: Mode,
    packet: &[u8],
    client: Option<&[u8; 32]>,
) -> io::Result<Option<Hello>> {
    let prefix = mode.prefix();
    if !(128 + prefix..=MAX_HELLO).contains(&packet.len()) {
        return Ok(None);
    }
    let mut data = packet[prefix..].to_vec();
    if mode != Mode::Raw {
        credentials
            .mask_stream(&packet[5..PREFIX])
            .apply_keystream(&mut data);
    }
    let data = if client.is_none() {
        if data[..4] != [0; 4] {
            return Ok(None);
        }
        &data[4..]
    } else {
        &data[..]
    };
    let public: [u8; 32] = data[..32].try_into().unwrap();
    let key = match client {
        Some(client) => credentials.hello_key(client, &public),
        None => credentials.hello_key(&public, &[]),
    };
    let nonce = Nonce::from_slice(&data[32..44]);
    let Ok(payload) = key.decrypt(
        nonce,
        Payload {
            msg: &data[44..],
            aad: &public,
        },
    ) else {
        return Ok(None);
    };
    parse_payload(&payload, client.is_some(), public).map(Some)
}

struct Flight {
    public: [u8; 32],
    id: u32,
    key: Box<Aes256Gcm>,
    parts: Vec<Vec<u8>>,
    sent: u16,
}

impl Flight {
    fn new(public: [u8; 32], id: u32, key: Aes256Gcm, data: &[u8], count: usize) -> Self {
        let width = data.len().div_ceil(count);
        let mut padded = data.to_vec();
        padded.resize(width * count, 0);
        let parts = padded.chunks_exact(width).map(<[u8]>::to_vec).collect();
        Self {
            public,
            id,
            key: Box::new(key),
            parts,
            sent: 0,
        }
    }

    fn packets(&mut self, credentials: &Credentials, mode: Mode, count: usize) -> Vec<Vec<u8>> {
        let mut packets = Vec::with_capacity(count);
        let n = self.parts.len();
        let mut rng = OsRng;
        for _ in 0..count {
            if self.sent > u8::MAX as u16 {
                break;
            }
            let index = self.sent as usize;
            self.sent += 1;
            let piece = if index < n {
                self.parts[index].clone()
            } else {
                encode_repair(&self.parts, repair_seed((index - n) as u16), false)
            };
            let mut packet = vec![0; mode.prefix()];
            let mut body = now_seconds().to_be_bytes().to_vec();
            if self.id == 0 {
                packet.extend_from_slice(&[0; 4]);
                body.extend_from_slice(&[VERSIONS, 2, VERSION, VERSION]);
            } else {
                body.extend_from_slice(&self.id.to_be_bytes());
                body.extend_from_slice(&[VERSIONS, 1, VERSION]);
            }
            packet.extend_from_slice(&self.public);
            let mut nonce = [0; 12];
            rng.fill_bytes(&mut nonce);
            packet.extend_from_slice(&nonce);
            body.extend_from_slice(&[CAPABILITIES, 8]);
            body.extend_from_slice(&CAPS.to_le_bytes());

            // Keep source and repair sizes indistinguishable. For thirds the
            // field length is one byte, so put the piece after zero padding.
            let long = piece.len() + 2 > u8::MAX as usize;
            let min = packet.len() - mode.prefix()
                + TAG
                + body.len()
                + 4
                + self.parts[0].len()
                + 2
                + usize::from(long);
            let size = if min > 280 {
                min + rng.gen_range(0..64)
            } else {
                rng.gen_range(min.max(128)..=280)
            };
            let body_size = size + mode.prefix() - packet.len() - TAG;
            if long {
                body.extend_from_slice(&[LONG_PIECE, 2, n as u8, index as u8]);
                body.resize(body_size - piece.len(), 0);
                body.extend_from_slice(&piece);
            } else {
                body.extend_from_slice(&[PIECE, (piece.len() + 2) as u8, n as u8, index as u8]);
                body.extend_from_slice(&piece);
                body.resize(body_size, 0);
            }
            self.key
                .encrypt_in_place(Nonce::from_slice(&nonce), &self.public, &mut body)
                .expect("bounded hello payload");
            packet.extend_from_slice(&body);
            credentials.wrap(mode, &mut packet);
            packets.push(packet);
        }
        packets
    }
}

struct Reply {
    public: [u8; 32],
    id: u32,
    caps: u64,
    parts: Parts,
}

pub(crate) struct ClientHandshake(Client);

enum Client {
    Native(Box<Native>),
    Quic(Box<quic::Client>),
}

impl ClientHandshake {
    pub(crate) fn new(credentials: Credentials, mode: Mode) -> io::Result<Self> {
        Ok(Self(Client::Native(Box::new(Native::new(
            credentials,
            mode,
        )?))))
    }

    pub(crate) fn quic(
        credentials: Credentials,
        look_name: &str,
        browser: bool,
    ) -> io::Result<Self> {
        Ok(Self(Client::Quic(Box::new(quic::Client::new(
            credentials,
            look_name,
            browser,
        )?))))
    }

    pub(crate) fn flight(&mut self) -> Vec<Vec<u8>> {
        match &mut self.0 {
            Client::Native(client) => client.flight(),
            Client::Quic(client) => client.flight(),
        }
    }

    pub(crate) fn receive(&mut self, packet: &[u8]) -> io::Result<Option<Wire>> {
        match &mut self.0 {
            Client::Native(client) => client.receive(packet),
            Client::Quic(client) => client.receive(packet),
        }
    }

    pub(crate) fn take_finish(&mut self) -> Vec<Vec<u8>> {
        match &mut self.0 {
            Client::Native(_) => Vec::new(),
            Client::Quic(client) => std::mem::take(&mut client.finish),
        }
    }
}

struct Native {
    credentials: Credentials,
    mode: Mode,
    private: StaticSecret,
    kem: Box<DecapsulationKey768>,
    flight: Flight,
    reply: Option<Reply>,
    complete: bool,
}

impl Native {
    fn new(credentials: Credentials, mode: Mode) -> io::Result<Self> {
        let private = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&private).to_bytes();
        let mut seed = Zeroizing::new(Seed::default());
        OsRng
            .try_fill_bytes(&mut seed[..])
            .map_err(io::Error::other)?;
        let kem = Box::new(DecapsulationKey768::from_seed(*seed));
        let key = credentials.hello_key(&public, &[]);
        let ek = kem.encapsulation_key().to_bytes();
        let flight = Flight::new(public, 0, key, &ek, OsRng.gen_range(8..=10));
        Ok(Self {
            credentials,
            mode,
            private,
            kem,
            flight,
            reply: None,
            complete: false,
        })
    }

    /// Retries supply fresh parity for the same KEM key. Once the index is
    /// exhausted a caller must start a fresh exchange, never wrap around.
    pub(crate) fn flight(&mut self) -> Vec<Vec<u8>> {
        if self.complete {
            return Vec::new();
        }
        let n = self.flight.parts.len();
        let count = if self.flight.sent == 0 {
            2 * n + OsRng.gen_range(0..5)
        } else {
            n
        };
        self.flight.packets(&self.credentials, self.mode, count)
    }

    pub(crate) fn receive(&mut self, packet: &[u8]) -> io::Result<Option<Wire>> {
        if self.complete {
            return Ok(None);
        }
        let Some(h) = read_hello(
            &self.credentials,
            self.mode,
            packet,
            Some(&self.flight.public),
        )?
        else {
            return Ok(None);
        };
        let reply = self.reply.get_or_insert_with(|| Reply {
            public: h.public,
            id: h.id,
            caps: h.caps,
            parts: Parts::new(h.piece.count),
        });
        if reply.public != h.public
            || reply.id != h.id
            || reply.caps != h.caps
            || !reply.parts.insert(h.piece)
        {
            return Ok(None);
        }
        let Some(ct) = reply.parts.join(CT_SIZE) else {
            return Ok(None);
        };
        let ciphertext = Ciphertext::try_from(ct.as_slice())
            .map_err(|_| invalid("tsubasa: invalid KEM ciphertext"))?;
        let secret = Zeroizing::new(self.kem.decapsulate(&ciphertext));
        let wire = Wire::new(
            self.credentials.clone(),
            h.id,
            h.caps,
            Transport::Native(self.mode),
            Transcript {
                private: &self.private,
                peer: &PublicKey::from(h.public),
                encapsulation_key: &self.kem.encapsulation_key().to_bytes(),
                ciphertext: &ciphertext,
                kem_secret: &secret[..],
                client: true,
            },
        )?;
        self.complete = true;
        Ok(Some(wire))
    }
}

struct Pending {
    created: Instant,
    source: IpAddr,
    mode: Mode,
    caps: u64,
    parts: Parts,
    reply: Option<Flight>,
}

const MAX_PENDING: usize = 1024;
pub(super) const MAX_RESERVED: usize = 32768;

pub(crate) struct ServerHandshake {
    credentials: Credentials,
    pending: HashMap<[u8; 32], Pending>,
    // Keep the ephemeral key reserved after retiring the larger partial
    // exchange, until even an init from a fast clock is outside the window.
    reserved: HashMap<[u8; 32], Instant>,
    swept: Instant,
    quic: quic::Server,
}

pub(super) type Response = (Vec<Vec<u8>>, Option<Wire>);

impl ServerHandshake {
    pub(crate) fn new(credentials: Credentials) -> Self {
        Self {
            credentials,
            pending: HashMap::new(),
            reserved: HashMap::new(),
            swept: Instant::now(),
            quic: quic::Server::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn receive(
        &mut self,
        source: IpAddr,
        packet: &[u8],
    ) -> io::Result<Option<Response>> {
        self.receive_limited(source, packet, true)
    }

    /// A full listener must still answer a retry for an existing session.
    /// It may neither reserve another key nor finish an unrelated pending one.
    pub(crate) fn receive_limited(
        &mut self,
        source: IpAddr,
        packet: &[u8],
        allow_new: bool,
    ) -> io::Result<Option<Response>> {
        let now = Instant::now();
        if now.duration_since(self.swept) >= Duration::from_secs(1) {
            self.swept = now;
            self.quic.sweep(now);
            self.pending
                .retain(|_, p| now.duration_since(p.created) < Duration::from_secs(20));
            self.reserved
                .retain(|_, t| now.duration_since(*t).as_secs() <= 2 * MAX_SKEW);
        }
        if (1200..=9000).contains(&packet.len()) && packet[0] & 0xf0 == 0xc0 {
            return self.quic.receive(
                &self.credentials,
                source,
                packet,
                &mut self.reserved,
                allow_new,
            );
        }
        if !(128..=MAX_HELLO).contains(&packet.len()) {
            return Ok(None);
        }
        let mode = if packet[..4] == [0; 4] {
            Mode::Raw
        } else if packet[..3] == TLS_HEADER
            && packet[3..5] == ((packet.len() - 5) as u16).to_be_bytes()
        {
            Mode::Tls
        } else {
            Mode::Obfs
        };
        let Some(h) = read_hello(&self.credentials, mode, packet, None)? else {
            return Ok(None);
        };
        if !self.reserved.contains_key(&h.public) {
            if !allow_new
                || self.pending.len() >= MAX_PENDING
                || self.reserved.len() >= MAX_RESERVED
            {
                return Ok(None);
            }
            self.reserved.insert(h.public, now);
            self.pending.insert(
                h.public,
                Pending {
                    created: now,
                    source,
                    mode,
                    caps: h.caps,
                    parts: Parts::new(h.piece.count),
                    reply: None,
                },
            );
        }
        let Some(pending) = self.pending.get_mut(&h.public) else {
            return Ok(None);
        };
        if (!allow_new && pending.reply.is_none())
            || pending.source != source
            || pending.mode != mode
            || pending.caps != h.caps
            || !pending.parts.insert(h.piece)
        {
            return Ok(None);
        }
        if let Some(reply) = &mut pending.reply {
            return Ok(Some((reply.packets(&self.credentials, mode, 1), None)));
        }
        let Some(ek) = pending.parts.join(EK_SIZE) else {
            return Ok(Some((Vec::new(), None)));
        };
        let (public, ciphertext, wire) = respond(
            &self.credentials,
            Transport::Native(mode),
            h.public,
            h.caps,
            &ek,
        )?;
        let id = wire.id();
        let aead = self.credentials.hello_key(&h.public, &public);
        let count = pending.parts.symbols.len();
        let mut reply = Flight::new(public, id, aead, &ciphertext, count);
        let packets = reply.packets(&self.credentials, mode, count);
        pending.reply = Some(reply);
        Ok(Some((packets, Some(wire))))
    }
}

pub(super) fn respond(
    credentials: &Credentials,
    transport: Transport,
    peer: [u8; 32],
    caps: u64,
    ek: &[u8],
) -> io::Result<([u8; 32], Ciphertext, Wire)> {
    let key = Key::<EncapsulationKey768>::try_from(ek)
        .map_err(|_| invalid("tsubasa: invalid KEM public key length"))?;
    let kem =
        EncapsulationKey768::new(&key).map_err(|_| invalid("tsubasa: invalid KEM public key"))?;
    // rand 0.8 and ml-kem use different rand_core versions. Supply a fresh
    // 32-byte random input to the library's FIPS 203 encapsulation routine.
    let mut coins = Zeroizing::new(B32::default());
    OsRng
        .try_fill_bytes(&mut coins[..])
        .map_err(io::Error::other)?;
    let (ciphertext, secret) = kem.encapsulate_deterministic(&coins);
    let secret = Zeroizing::new(secret);
    let private = StaticSecret::random_from_rng(OsRng);
    let public = PublicKey::from(&private).to_bytes();
    let id = OsRng.gen_range(1..=u32::MAX);
    let wire = Wire::new(
        credentials.clone(),
        id,
        caps,
        transport,
        Transcript {
            private: &private,
            peer: &PublicKey::from(peer),
            encapsulation_key: ek,
            ciphertext: &ciphertext,
            kem_secret: &secret[..],
            client: false,
        },
    )?;
    Ok((public, ciphertext, wire))
}
