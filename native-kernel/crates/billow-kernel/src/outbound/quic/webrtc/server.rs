//! Per-listener WebRTC session table for Hysteria2 (GPL-3.0, 4629332).
//! All work runs in the bounded Quinn socket receive loop. No unverified
//! source can allocate a slot or trigger an asymmetric handshake.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use quinn_proto::ConnectionId;
use ring::hmac;
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use super::{dtls, media, stun};

pub(in super::super) enum Input {
    Reply(Vec<u8>),
    Payload(Vec<u8>),
}

struct Handshake {
    transaction: [u8; 12],
    seen: Instant,
    dtls: dtls::Acceptor,
}

struct Media {
    transaction: [u8; 12],
    seen: Instant,
    tx: media::Sender,
    rx: media::Receiver,
    client_finish_hash: [u8; 32],
    server_finish: Vec<u8>,
    initial_cid: Option<ConnectionId>,
    // Dropping this sender wakes the previous QUIC task if the same source
    // completes a replacement handshake before the old connection times out.
    owner: Option<oneshot::Sender<()>>,
}

// A new STUN transaction can be a reconnect, a retransmission, or a liveness
// check. Keep existing keys in use until the new DTLS Finished verifies.
#[derive(Default)]
struct Slot {
    pending: Option<Box<Handshake>>,
    active: Option<Box<Media>>,
}

impl Slot {
    fn retain_live(&mut self, now: Instant) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| now.duration_since(p.seen) >= Duration::from_secs(10))
        {
            self.pending = None;
        }
        // Cover clients that complete DTLS but never send a valid QUIC Initial.
        // Once claimed, the handshake deadline and QUIC idle timer own expiry.
        if self.active.as_ref().is_some_and(|a| {
            a.owner.is_none() && now.duration_since(a.seen) >= Duration::from_secs(10)
        }) {
            self.active = None;
        }
        self.pending.is_some() || self.active.is_some()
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
            // Leave room for a few pending handshakes alongside active sessions.
            limit: limit.saturating_add(8).min(4096),
            last_sweep: Instant::now(),
        }
    }

    pub(in super::super) fn claim(
        &mut self,
        peer: SocketAddr,
        cid: ConnectionId,
    ) -> Option<([u8; 32], oneshot::Receiver<()>)> {
        let active = self.peers.get_mut(&peer)?.active.as_mut()?;
        if active.initial_cid != Some(cid) || active.owner.is_some() {
            return None;
        }
        let (owner, replaced) = oneshot::channel();
        active.owner = Some(owner);
        Some((active.client_finish_hash, replaced))
    }

    pub(in super::super) fn release(&mut self, peer: SocketAddr, generation: [u8; 32]) {
        let Some(slot) = self.peers.get_mut(&peer) else {
            return;
        };
        if slot
            .active
            .as_ref()
            .is_some_and(|a| a.client_finish_hash == generation)
        {
            slot.active = None;
            if slot.pending.is_none() {
                self.peers.remove(&peer);
            }
        }
    }

    pub(in super::super) fn frames(
        &mut self,
        peer: SocketAddr,
        data: &[u8],
    ) -> io::Result<Vec<Vec<u8>>> {
        if let Some(active) = self
            .peers
            .get_mut(&peer)
            .and_then(|slot| slot.active.as_mut())
        {
            active.tx.frames(data)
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
            self.peers.retain(|_, slot| slot.retain_live(now));
            self.last_sweep = now;
        }
        let first = *packet.first()?;
        if first == 0 {
            let reply = stun::response(&self.key, packet, peer)?;
            if self.peers.len() >= self.limit && !self.peers.contains_key(&peer) {
                return None;
            }
            let transaction: [u8; 12] = packet[8..20].try_into().unwrap();
            let slot = self.peers.entry(peer).or_default();
            if !slot
                .active
                .as_ref()
                .is_some_and(|a| a.transaction == transaction)
                && !slot
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.transaction == transaction)
            {
                slot.pending = Some(Box::new(Handshake {
                    transaction,
                    seen: now,
                    dtls: dtls::Acceptor::new(),
                }));
            }
            return Some(Input::Reply(reply));
        }
        let slot = self.peers.get_mut(&peer)?;
        match first {
            22 if packet.get(13) == Some(&1) => {
                let handshake = slot.pending.as_mut()?;
                let response = handshake.dtls.hello(packet).ok()?;
                handshake.seen = now;
                Some(Input::Reply(response))
            }
            22 if packet.get(13) == Some(&16) => {
                let hash: [u8; 32] = Sha256::digest(&*packet).into();
                if let Some(active) = &slot.active {
                    if active.client_finish_hash == hash {
                        return Some(Input::Reply(active.server_finish.clone()));
                    }
                }
                let handshake = slot.pending.as_ref()?;
                let (reply, material) = handshake.dtls.finish(packet).ok()?;
                slot.active = Some(Box::new(Media {
                    transaction: handshake.transaction,
                    seen: now,
                    tx: media::Sender::new(&material),
                    rx: media::Receiver::new(&material),
                    client_finish_hash: hash,
                    server_finish: reply.clone(),
                    initial_cid: None,
                    owner: None,
                }));
                slot.pending = None;
                Some(Input::Reply(reply))
            }
            _ if first & 0xc0 == 0x80 => {
                let active = slot.active.as_mut()?;
                let data = active.rx.accept(packet)?;
                if active.initial_cid.is_none() {
                    active.initial_cid = destination_cid(&data);
                }
                Some(Input::Payload(data))
            }
            _ => None,
        }
    }
}

// Long-header destination CID (RFC 9000, section 17.2). Associate Quinn's
// queued Incoming with the media keys that delivered its Initial, even if
// the address has already completed another handshake when accept() runs.
fn destination_cid(packet: &[u8]) -> Option<ConnectionId> {
    let len = usize::from(*packet.get(5)?);
    if packet[0] & 0x80 == 0 || !(8..=20).contains(&len) {
        return None;
    }
    Some(ConnectionId::new(packet.get(6..6 + len)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(server: &mut Server, peer: SocketAddr, packet: &[u8]) -> Vec<u8> {
        match server.accept(peer, &mut packet.to_vec()) {
            Some(Input::Reply(reply)) => reply,
            _ => panic!("no response to handshake packet type {}", packet[0]),
        }
    }

    fn negotiate(server: &mut Server, peer: SocketAddr, binding: &stun::Binding) -> dtls::Finish {
        assert!(binding.accepts(&reply(server, peer, binding.request())));
        let random = rand::random();
        let hello =
            dtls::Hello::retry(random, &reply(server, peer, &dtls::initial(&random))).unwrap();
        hello.accept(&reply(server, peer, &hello.flight)).unwrap()
    }

    fn establish(server: &mut Server, peer: SocketAddr, finish: dtls::Finish) -> media::Sender {
        let response = reply(server, peer, &finish.flight);
        assert_eq!(reply(server, peer, &finish.flight), response);
        finish.accept(&response).unwrap();
        media::Sender::new(&finish.material())
    }

    fn check_data(server: &mut Server, peer: SocketAddr, client: &mut media::Sender) {
        let mut packet = client.frames(b"alive").unwrap().remove(0);
        assert!(
            matches!(server.accept(peer,&mut packet),Some(Input::Payload(bytes)) if bytes==b"alive")
        );
    }

    #[test]
    fn same_source_reconnect_keeps_current_media_until_verified_finish() {
        let peer = SocketAddr::from(([127, 0, 0, 1], 1001));
        let mut server = Server::new(b"key", 1);
        let binding = stun::Binding::new(b"key");
        let finish = negotiate(&mut server, peer, &binding);
        let mut first = establish(&mut server, peer, finish);
        assert!(binding.accepts(&reply(&mut server, peer, binding.request())));
        check_data(&mut server, peer, &mut first);
        let finish = negotiate(&mut server, peer, &stun::Binding::new(b"key"));
        check_data(&mut server, peer, &mut first);
        let mut corrupt = finish.flight.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(server.accept(peer, &mut corrupt).is_none());
        check_data(&mut server, peer, &mut first);
        let mut next = establish(&mut server, peer, finish);
        let mut stale = first.frames(b"stale").unwrap().remove(0);
        assert!(server.accept(peer, &mut stale).is_none());
        check_data(&mut server, peer, &mut next);
    }

    #[test]
    fn releasing_old_quic_does_not_remove_replacement_or_pending_handshake() {
        let peer = SocketAddr::from(([127, 0, 0, 1], 1002));
        let mut server = Server::new(b"key", 1);
        let open = |server: &mut Server, id: u8| {
            let finish = negotiate(server, peer, &stun::Binding::new(b"key"));
            let mut client = establish(server, peer, finish);
            let mut initial = vec![0xc0, 0, 0, 0, 1, 8];
            initial.extend_from_slice(&[id; 8]);
            let mut packet = client.frames(&initial).unwrap().remove(0);
            assert!(matches!(
                server.accept(peer, &mut packet),
                Some(Input::Payload(_))
            ));
            ConnectionId::new(&[id; 8])
        };
        let old_id = open(&mut server, 1);
        let (old_generation, mut replaced) = server.claim(peer, old_id).unwrap();
        assert!(server.claim(peer, old_id).is_none());
        let new_id = open(&mut server, 2);
        assert!(matches!(
            replaced.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(server.claim(peer, old_id).is_none());
        let (current, _rx) = server.claim(peer, new_id).unwrap();
        server.release(peer, old_generation);
        assert!(!server.frames(peer, b"alive").unwrap().is_empty());
        let pending = negotiate(&mut server, peer, &stun::Binding::new(b"key"));
        server.release(peer, current);
        assert!(server.frames(peer, b"retired").unwrap().is_empty());
        let mut client = establish(&mut server, peer, pending);
        check_data(&mut server, peer, &mut client);
        let last_id = open(&mut server, 3);
        let (last, _rx) = server.claim(peer, last_id).unwrap();
        server.release(peer, last);
        assert!(server.peers.is_empty());
    }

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
        server
            .peers
            .get_mut(&addr(0))
            .unwrap()
            .pending
            .as_mut()
            .unwrap()
            .seen -= Duration::from_secs(11);
        server.last_sweep -= Duration::from_secs(2);
        assert!(matches!(
            server.accept(addr(server.limit), &mut binding),
            Some(Input::Reply(_))
        ));
        assert!(server.accept(addr(0), &mut hello).is_none());
        assert_eq!(server.peers.len(), server.limit);
    }
}
