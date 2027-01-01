//! The index owns a device flow until expiry, reset, remapping or controller close.
//! Its serial distinguishes late replies when an app reuses the same UDP tuple.

use super::{route, udp, AssocCommand, Inner, UdpIn, UdpState};
use crate::engine::{ConnectionGuard, OpenConnection, SessionContext};
use crate::groups::DialCandidate;
use crate::rules::{RuleChoice, Target};
use crate::smart_udp::{TftpRequest, UdpFlow};
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};

pub(super) struct DeviceFlow {
    pub id: u64,
    pub deadline: tokio::time::Instant,
    pub original_host: String,
    pub original_ip: Option<IpAddr>,
    pub smart: Option<SmartBinding>,
    // A failed proxy worker must retire its row without waiting for expiry.
    // The reader owns the registration until it has accounted for its last reply.
    pub connection: Weak<ConnectionGuard>,
}

impl DeviceFlow {
    pub fn end(&self) {
        if let Some(binding) = &self.smart {
            binding.feedback.flow.end();
        }
    }

    pub fn close_requested(&self) -> bool {
        self.connection.upgrade().is_some_and(|guard| {
            guard.entry.close_requested.load(Ordering::Acquire)
        })
    }

    pub fn register(
        &mut self,
        inner: &Inner,
        session: &SessionContext,
        target: &Target,
        rule: RuleChoice,
        candidate: &DialCandidate,
        smart: Option<&UdpFlow>,
    ) -> Arc<ConnectionGuard> {
        let decision = rule.resolve(&session.runtime.rules, target);
        let mut entry = OpenConnection::udp(
            session, target.clone(), &decision, candidate, inner.udp_close.clone(),
        );
        entry.smart_decision = smart.map(UdpFlow::decision);
        let connection = Arc::new(session.connections.register(entry));
        self.connection = Arc::downgrade(&connection);
        connection
    }
}

pub(super) struct SmartBinding {
    pub feedback: Feedback,
}

impl Drop for SmartBinding {
    fn drop(&mut self) {
        self.feedback.flow.cancel();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TransferPeer {
    port: u16,
    numeric: Option<SocketAddr>,
}

struct TftpBinding {
    peer: TransferPeer,
    request: TftpRequest,
    authorized_dscp: Option<u8>,
}

// A retransmitted DATA1 from an earlier transfer reuses that transfer's TID.
// Keep a bounded set of bindings so it cannot consume a new request.
#[derive(Default)]
struct TftpTransfer {
    pending: Option<TftpRequest>,
    bindings: VecDeque<TftpBinding>,
}

impl TftpTransfer {
    fn receive(&mut self, peer: TransferPeer, payload: &[u8]) -> Option<bool> {
        let opens_pending = self
            .pending
            .as_ref()
            .is_some_and(|req| req.accepts_first_reply(payload));
        if let Some(index) = self
            .bindings
            .iter()
            .position(|binding| binding.peer == peer)
        {
            let belongs_to_old = self.bindings[index].request.accepts_server_packet(payload);
            if belongs_to_old || !opens_pending {
                let current = self.pending.is_none() && index + 1 == self.bindings.len();
                return Some(current && belongs_to_old);
            }
            // A server may deliberately reuse its TID. For example an ACK0
            // to a new WRQ cannot belong to an older RRQ.
            self.bindings.remove(index);
        } else if !opens_pending {
            return None;
        }
        let request = self.pending.take().expect("matched a pending request");
        if self.bindings.len() == 8 {
            self.bindings.pop_front();
        }
        self.bindings.push_back(TftpBinding {
            peer,
            request,
            authorized_dscp: None,
        });
        Some(true)
    }
}

#[derive(Clone)]
pub(super) struct Feedback {
    pub flow: UdpFlow,
    pub action: crate::config::Action,
    transfer: Option<Arc<Mutex<TftpTransfer>>>,
    pub connection: Arc<ConnectionGuard>,
}

impl Feedback {
    pub fn sent(&self, payload: &[u8]) {
        if let Some(transfer) = &self.transfer {
            if let Some(request) = TftpRequest::parse(payload) {
                transfer.lock().unwrap_or_else(|e| e.into_inner()).pending = Some(request);
            }
        }
        self.flow.sent(payload);
    }

    pub fn tftp(&self) -> bool {
        self.transfer.is_some()
    }

    fn matches_transfer(
        &self,
        port: u16,
        payload: &[u8],
        dscp: u8,
    ) -> Option<(TransferPeer, bool)> {
        let transfer = self
            .transfer
            .as_ref()?
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let binding = transfer
            .bindings
            .iter()
            .rev()
            .find(|binding| binding.peer.port == port)?;
        binding
            .request
            .accepts_client_packet(payload)
            .then_some((binding.peer, binding.authorized_dscp == Some(dscp)))
    }

    fn authorize_transfer(&self, peer: TransferPeer, dscp: u8) {
        if let Some(transfer) = &self.transfer {
            let mut transfer = transfer.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(binding) = transfer
                .bindings
                .iter_mut()
                .find(|binding| binding.peer == peer)
            {
                binding.authorized_dscp = Some(dscp);
            }
        }
    }

    pub fn received(
        &self,
        destination: SocketAddr,
        source: super::udp::ReplySource,
        payload: &[u8],
    ) -> SocketAddr {
        if source.address.port() != destination.port() {
            let port = source.address.port();
            if port == 0 || (source.proxy_peer.is_none() && source.address.ip() != destination.ip())
            {
                return source.address;
            }
            let Some(transfer) = &self.transfer else {
                return source.address;
            };
            let peer = TransferPeer {
                port,
                numeric: source.proxy_peer,
            };
            let progress = transfer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .receive(peer, payload);
            if let Some(valid) = progress {
                if valid {
                    self.flow.received(payload);
                }
                return SocketAddr::new(destination.ip(), port);
            }
        } else if source.address == destination {
            match source.proxy_peer.filter(|_| !source.verified) {
                Some(peer) => self.flow.received_from_proxy(payload, peer),
                None => self.flow.received(payload),
            }
        }
        source.address
    }
}

impl SmartBinding {
    pub fn new(
        connection: Arc<ConnectionGuard>,
        flow: UdpFlow,
        rule: RuleChoice,
        tftp: bool,
    ) -> Self {
        Self {
            feedback: Feedback {
                flow,
                action: rule.action,
                transfer: tftp.then(|| Arc::new(Mutex::new(TftpTransfer::default()))),
                connection,
            },
        }
    }
}

/// TFTP uses the server's first DATA/ACK/OACK source port for the rest of
/// the transfer. Keep the original NAT socket once both peers have proved the
/// exchange. Ordinary traffic to that port still takes its normal rule path.
pub(super) async fn forward_tftp_transfer(
    inner: &Inner,
    session: &SessionContext,
    datagram: &mut UdpIn,
    target: &Target,
    state: &UdpState,
) -> bool {
    if !matches!(datagram.payload.get(..2), Some([0, 3..=5])) {
        return false;
    }
    let key = datagram.key();
    let now = tokio::time::Instant::now();
    let Some((owner, relay, feedback, (peer, authorized))) = ({
        let flows = state.flows.lock().unwrap_or_else(|e| e.into_inner());
        if flows.get(&key).is_some_and(|flow| flow.deadline > now) {
            return false;
        }
        let mut matches = state.relays.iter().filter_map(|(owner, relay)| {
            if owner.0 != key.0 || owner.1.ip() != key.1.ip() {
                return None;
            }
            let flow = flows.get(owner)?;
            if flow.id != relay.id
                || flow.deadline <= now
                || flow.original_host != target.host
                || flow.original_ip != target.ip
            {
                return None;
            }
            let feedback = relay.smart.as_ref()?;
            let authorized =
                feedback.matches_transfer(key.1.port(), &datagram.payload, datagram.dscp)?;
            feedback
                .flow
                .is_current()
                .then_some((*owner, relay, feedback, authorized))
        });
        let first = matches.next();
        first.filter(|_| matches.next().is_none())
    }) else {
        return false;
    };
    if !authorized {
        let mut actual = target.clone();
        if let Some(numeric) = peer.numeric {
            actual.ip = Some(numeric.ip());
        }
        let (_, rule) = match route::decide_udp(
            session.rule_policy(),
            &mut actual,
            None,
            inner.never_direct_dns_ports(),
        )
        .await
        {
            Ok(choice) => choice,
            Err(_) => {
                inner.stats.dropped_inbound.fetch_add(1, Ordering::Relaxed);
                return true;
            }
        };
        if rule.action != feedback.action {
            return false;
        }
        feedback.authorize_transfer(peer, datagram.dscp);
    }
    if !inner.udp_epoch_current(&datagram.epoch) || !feedback.flow.is_current() {
        inner.stats.dropped_inbound.fetch_add(1, Ordering::Relaxed);
        return true;
    }
    let sent = if let Some(direct) = &relay.direct {
        let to = SocketAddr::new(direct.peer.ip(), key.1.port());
        match direct.socket.send_to(&datagram.payload, to).await {
            Ok(_) => {
                session.counters.record_upload(datagram.payload.len() as u64, Some(&feedback.connection.entry.upload));
                if inner.udp_epoch_current(&datagram.epoch) {
                    feedback.sent(&datagram.payload);
                }
                true
            }
            Err(error) => {
                if udp::remote_io_failure(&error) && inner.udp_epoch_current(&datagram.epoch) {
                    feedback.flow.failed();
                }
                false
            }
        }
    } else if let Some(proxy) = &relay.proxy {
        if let Ok(slot) = AssocCommand::reserve(&proxy.commands, &inner.udp_backlog, datagram) {
            let host = if let Some(numeric) = peer.numeric {
                numeric.ip().to_string()
            } else if target.host.is_empty() {
                key.1.ip().to_string()
            } else {
                target.host.clone()
            };
            slot.send(crate::outbound::Target { host, port: key.1.port() });
            true
        } else {
            false
        }
    } else {
        false
    };
    if sent {
        if let Some(flow) = state
            .flows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&owner)
        {
            flow.deadline = now + inner.udp_idle();
        }
    } else {
        inner.stats.dropped_inbound.fetch_add(1, Ordering::Relaxed);
    }
    true
}
