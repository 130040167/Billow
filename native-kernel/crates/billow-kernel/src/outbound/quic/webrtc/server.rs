//! Per-listener WebRTC session table for Hysteria2 (GPL-3.0, 4629332).
//! All work runs in the bounded Quinn socket receive loop. No unverified
//! source can allocate a slot or trigger an asymmetric handshake.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use ring::hmac;
use sha2::{Digest, Sha256};

use super::{dtls, media, stun};

pub(in super::super) enum Input {
    Reply(Vec<u8>),
    Payload(Vec<u8>),
}

enum State {
    Handshaking(dtls::Acceptor),
    Established {
        tx: Box<media::Sender>,
        rx: Box<media::Receiver>,
        client_finish_hash: [u8; 32],
        server_finish: Vec<u8>,
    },
}

struct Slot {
    seen: Instant,
    state: State,
}

impl Slot {
    fn expired(&self, now: Instant) -> bool {
        let limit = match self.state {
            State::Handshaking(_) => 10,
            State::Established { .. } => 180,
        };
        now.saturating_duration_since(self.seen) >= Duration::from_secs(limit)
    }
}

pub(in super::super) struct Server {
    key: hmac::Key,
    peers: HashMap<SocketAddr, Slot>,
    limit: usize,
    last_sweep: Instant,
}

impl Server {
    pub(in super::super) fn new(password: &[u8], limit: usize) -> Self {
        Self {
            key: stun::stun_key(password),
            peers: HashMap::new(),
            // Keep some room for closing connections even when the configured
            // limit on active QUIC connections is very small.
            limit: limit.saturating_add(8).min(4096),
            last_sweep: Instant::now(),
        }
    }

    pub(in super::super) fn frames(
        &mut self,
        peer: SocketAddr,
        data: &[u8],
    ) -> io::Result<Vec<Vec<u8>>> {
        if let Some(Slot {
            state: State::Established { tx, .. },
            ..
        }) = self.peers.get_mut(&peer)
        {
            tx.frames(data)
        } else {
            // A peer may have expired while Quinn was draining its connection.
            Ok(Vec::new())
        }
    }

    pub(in super::super) fn accept(
        &mut self,
        peer: SocketAddr,
        packet: &mut [u8],
    ) -> Option<Input> {
        let now = Instant::now();
        if now.duration_since(self.last_sweep) >= Duration::from_secs(1) {
            self.peers.retain(|_, slot| !slot.expired(now));
            self.last_sweep = now;
        }
        if packet.first() == Some(&0) {
            let reply = stun::response(&self.key, packet, peer)?;
            if !self.peers.contains_key(&peer) {
                if self.peers.len() >= self.limit {
                    return None;
                }
                self.peers.insert(
                    peer,
                    Slot {
                        seen: now,
                        state: State::Handshaking(dtls::Acceptor::new()),
                    },
                );
            }
            return Some(Input::Reply(reply));
        }
        let slot = self.peers.get_mut(&peer)?;
        let first = *packet.first()?;
        match &mut slot.state {
            State::Handshaking(handshake) if first == 22 && packet.get(13) == Some(&1) => {
                let response = handshake.hello(packet).ok()?;
                slot.seen = now;
                Some(Input::Reply(response))
            }
            State::Handshaking(handshake) if first == 22 && packet.get(13) == Some(&16) => {
                let (reply, material) = handshake.finish(packet).ok()?;
                slot.state = State::Established {
                    tx: Box::new(media::Sender::new(&material)),
                    rx: Box::new(media::Receiver::new(&material)),
                    client_finish_hash: Sha256::digest(packet).into(),
                    server_finish: reply.clone(),
                };
                slot.seen = now;
                Some(Input::Reply(reply))
            }
            State::Established {
                client_finish_hash,
                server_finish,
                ..
            } if first == 22 => (client_finish_hash[..] == Sha256::digest(packet)[..])
                .then(|| Input::Reply(server_finish.clone())),
            State::Established { rx, .. } if first & 0xc0 == 0x80 => {
                let data = rx.accept(packet);
                // Includes authenticated idle Opus frames and partial video
                // frames. Invalid ciphertext cannot keep the slot alive.
                if let Some(seen) = rx.last_verified {
                    slot.seen = seen;
                }
                data.map(Input::Payload)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_is_authenticated_bounded_and_expires_idle_handshakes() {
        let mut server = Server::new(b"key", 1);
        let mut hello = dtls::initial(&rand::random());
        let addr = |i: usize| SocketAddr::from(([127, 0, 0, 1], 1000 + i as u16));
        assert!(server.accept(addr(0), &mut hello).is_none());
        let mut wrong = stun::Binding::new(b"other").request().to_vec();
        assert!(server.accept(addr(0), &mut wrong).is_none());
        assert!(server.peers.is_empty());
        let mut binding = stun::Binding::new(b"key").request().to_vec();
        for i in 0..server.limit {
            assert!(matches!(
                server.accept(addr(i), &mut binding),
                Some(Input::Reply(_))
            ));
        }
        assert!(server.accept(addr(server.limit), &mut binding).is_none());
        assert!(matches!(
            server.accept(addr(0), &mut hello),
            Some(Input::Reply(_))
        ));
        server.peers.get_mut(&addr(0)).unwrap().seen -= Duration::from_secs(11);
        server.last_sweep -= Duration::from_secs(2);
        assert!(matches!(
            server.accept(addr(server.limit), &mut binding),
            Some(Input::Reply(_))
        ));
        assert!(server.accept(addr(0), &mut hello).is_none());
        assert_eq!(server.peers.len(), server.limit);
    }
}
