//! Ordinary mixed and SOCKS UDP can carry multiple destinations on one
//! transport. The first successful send supplies its controller metadata.
//! Closing it retires that transport alone, leaving the client relay and
//! independent Smart flows available for the next datagram.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::sync::futures::OwnedNotified;
use tokio::sync::Notify;

use super::{
    ConnectionGuard, DialCandidate, InType, OpenConnection, RuleRef, SessionContext, Target,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum UdpSlot {
    Direct(usize),
    Uot(u64),
    Socks5,
    Ss,
    Vless,
    Vmess,
    Trojan,
    Ssr,
    Gost,
    TrustTunnel,
    Sudoku,
    Snell,
    Masque,
    ShadowQuic,
    Hysteria,
    Hysteria2,
    Tailscale,
    Tuic,
    L3,
}

impl OpenConnection {
    pub(crate) fn udp(
        context: &SessionContext,
        target: Target,
        decision: &RuleRef<'_>,
        candidate: &DialCandidate,
        close: Arc<Notify>,
    ) -> Self {
        let mut chains = Vec::with_capacity(candidate.path.len() + 1);
        chains.push(candidate.leaf.clone());
        chains.extend(candidate.path.iter().rev().cloned());
        let (rule, rule_payload) = decision.connection_fields(&context.runtime.config, &target);
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            traffic_profile: context.runtime.traffic_profile.clone(),
            inbound_name: target.inbound_name().to_owned(),
            sniffed_dns_mode: context.runtime.sniffed_dns_mode(&target),
            host: target.host,
            sniffed_host: target.sniffed_host,
            destination_ip: target.ip,
            destination_port: target.port,
            source_ip: target.source_ip.expect("routed UDP source"),
            source_port: target.source_port,
            kind: match target.in_type {
                Some(InType::Tun) => "Tun",
                Some(InType::Hysteria2) => "Hysteria2",
                Some(InType::Naive) => "Naive",
                Some(InType::Tsubasa) => "Tsubasa",
                Some(InType::Tunnel) => "Tunnel",
                Some(InType::Tproxy) => "TProxy",
                _ => "Socks5",
            },
            network: "udp",
            special_rules: target.special_rules,
            inbound_user: target.in_user,
            rematch_name: target.rematch_name,
            process_name: target.process_name,
            process_path: target.process_path,
            process_pid: target.process_pid,
            process_lineage: target.process_lineage,
            app_rule_id: target.app_rule_id,
            match_origin: target.app_match_origin,
            split_lane_id: target.app_split_lane_id,
            uid: target.uid,
            dscp: target.dscp,
            inbound_port: target.in_port,
            chains,
            smart_decision: None,
            rule,
            rule_payload,
            start: std::time::SystemTime::now(),
            upload: Arc::default(),
            download: Arc::default(),
            close,
            close_requested: Default::default(),
        }
    }
}

struct CloseWaiter {
    signal: Arc<Notify>,
    notified: Pin<Box<OwnedNotified>>,
    ready: Vec<UdpSlot>,
}

impl Default for CloseWaiter {
    fn default() -> Self {
        let signal = Arc::new(Notify::new());
        Self {
            notified: Box::pin(signal.clone().notified_owned()),
            signal,
            ready: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct UdpConnections {
    live: std::collections::HashMap<UdpSlot, ConnectionGuard>,
    close: Option<CloseWaiter>,
    pub(super) last_reply: Option<tokio::time::Instant>,
}

impl UdpConnections {
    pub(super) fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub(super) fn upload(
        &mut self,
        slot: UdpSlot,
        context: &SessionContext,
        target: Target,
        decision: &RuleRef<'_>,
        candidate: &DialCandidate,
    ) -> &AtomicU64 {
        let guard = self.live.entry(slot).or_insert_with(|| {
            let close = self
                .close
                .get_or_insert_with(CloseWaiter::default)
                .signal
                .clone();
            let entry = OpenConnection::udp(context, target, decision, candidate, close);
            context.connections.register(entry)
        });
        &guard.entry.upload
    }

    pub(super) fn download(&mut self, slot: UdpSlot) -> Option<&AtomicU64> {
        let guard = self.live.get(&slot)?;
        self.last_reply = Some(tokio::time::Instant::now());
        Some(&guard.entry.download)
    }

    /// A SOCKS relay can deliver packets from a different source port. They
    /// count as traffic but cannot keep an unconnected DIRECT socket alive.
    pub(super) fn unverified_download(&self, slot: UdpSlot) -> Option<&AtomicU64> {
        self.live
            .get(&slot)
            .map(|guard| guard.entry.download.as_ref())
    }

    pub(super) fn retire(&mut self, slot: UdpSlot) {
        self.live.remove(&slot);
    }

    pub(super) fn take(&mut self, slot: UdpSlot) -> Option<ConnectionGuard> {
        self.live.remove(&slot)
    }

    pub(super) fn poll_close(&mut self, cx: &mut Context<'_>) -> Poll<UdpSlot> {
        let Some(waiter) = &mut self.close else {
            return Poll::Pending;
        };
        // Poll a single notification on the packet path. Only a close request
        // scans the active slots. A DELETE-all can coalesce many notifications.
        loop {
            while let Some(slot) = waiter.ready.pop() {
                if self
                    .live
                    .get(&slot)
                    .is_some_and(|guard| guard.entry.close_requested.load(Ordering::Acquire))
                {
                    return Poll::Ready(slot);
                }
            }
            std::task::ready!(waiter.notified.as_mut().poll(cx));
            waiter.notified.set(waiter.signal.clone().notified_owned());
            waiter
                .ready
                .extend(self.live.iter().filter_map(|(&slot, guard)| {
                    guard
                        .entry
                        .close_requested
                        .load(Ordering::Acquire)
                        .then_some(slot)
                }));
        }
    }
}
