//! Routing for the packet tunnel (feature `ios-vpn`).
//!
//! The iOS Packet Tunnel is a second entry point into the same engine the
//! mixed listener uses: a device flow is turned into a [`crate::rules::Target`]
//! and evaluated against the *current generation's* rules, proxy groups and
//! DNS, then dialled through the selected outbound. The decision code mirrors
//! `engine::serve_request`/`engine::serve_udp_associate` (rule -> group ->
//! direct/proxy) so a configuration behaves the same whether the connection
//! arrives through the listener or through the tunnel.
//!
//! Everything here is `pub(crate)`: only [`crate::tunnel::Tunnel`] uses it.

use std::net::{IpAddr, SocketAddr};

use crate::config::{Action, InType, NetworkKind};
use crate::engine::{pre_handle_destination, rule_dial_plan, RuleDialPolicy, SessionContext};
use crate::groups::{DialPlan, Selected};
use crate::outbound::BoxStream;
use crate::proxies::Protocol;
use crate::smart_tcp::{self, FlowDecision, TcpDialFailure};
use crate::rules::{RuleChoice, Target};

/// One routed TCP flow, ready to relay bytes.
pub(crate) struct RoutedTcp {
    pub stream: BoxStream,
    pub supports_half_close: bool,
    pub rule: String,
    pub rule_payload: String,
    pub rule_kind: &'static str,
    /// `DIRECT` or `proxy=<name> type=<type> server=<addr> chain=<a->b>`.
    pub outbound: String,
    /// Pinned `chains` for `/connections`.
    pub chains: Vec<String>,
    pub smart_decision: Option<FlowDecision>,
    pub host: String,
    pub ip: Option<IpAddr>,
}

/// A refused flow with the reason the extension logs and reports.
pub(crate) struct RouteFailure {
    pub reason: String,
    pub udp_unsupported: bool,
}

/// The destination a device flow asks for: the packet address, mapped back
/// through fake-ip/hosts exactly like an inbound request (`preHandleMetadata`).
pub(crate) async fn destination(
    session: &SessionContext,
    addr: IpAddr,
    port: u16,
    network: NetworkKind,
    source: std::net::SocketAddr,
    dscp: u8,
) -> Result<Target, String> {
    let (host, ip) = pre_handle_destination(session, "", Some(addr)).await?;
    Ok(device_target(
        session,
        SocketAddr::new(addr, port),
        source,
        network,
        dscp,
        &host,
        ip,
    ))
}

pub(crate) fn device_target(
    session: &SessionContext,
    device_destination: SocketAddr,
    source: SocketAddr,
    network: NetworkKind,
    dscp: u8,
    host: &str,
    ip: Option<IpAddr>,
) -> Target {
    let mut target = Target::new(host, ip)
        .with_port(device_destination.port())
        .with_network(network)
        .with_source(source.ip(), source.port())
        .with_process_peer(Some(device_destination))
        .with_inbound(session.listen_port(), InType::Tun);
    target.dscp = dscp;
    target
}

/// DNS ports (53 plain DNS, 853 DoT/DoQ) that must never bypass via DIRECT when
/// DNS leak protection is enforced (R2).
pub(crate) fn is_protected_dns_port(port: u16) -> bool {
    port == 53 || port == 853
}

fn is_direct_selected(selected: &Selected) -> bool {
    match selected {
        Selected::Direct => true,
        Selected::Proxy { proxy, .. } => matches!(proxy.protocol, Protocol::Direct),
        _ => false,
    }
}

/// Enforce R2's never-direct-on-53/853 redline across both primary and backup
/// candidates of a [`DialPlan`]. Returns `Err(port)` if `primary` is DIRECT;
/// otherwise strips any DIRECT `backup` candidate so Smart/race fallback can
/// never leak DNS traffic directly.
pub(crate) fn enforce_dns_port_policy(
    plan: &mut DialPlan,
    port: u16,
    never_direct_dns_ports: bool,
) -> Result<(), u16> {
    if !never_direct_dns_ports || !is_protected_dns_port(port) {
        return Ok(());
    }
    if is_direct_selected(&plan.primary.selected) {
        return Err(port);
    }
    if plan
        .backup
        .as_ref()
        .is_some_and(|backup| is_direct_selected(&backup.selected))
    {
        plan.backup = None;
    }
    Ok(())
}

/// Rule decision plus group resolution for `target`.
pub(super) async fn decide_udp(
    policy: RuleDialPolicy<'_>,
    target: &mut Target,
    cached_owner: Option<&crate::process::Owner>,
    never_direct_dns_ports: bool,
) -> Result<(DialPlan, RuleChoice), RouteFailure> {
    let (rule, plan) = policy.evaluate(target, cached_owner).await;
    if matches!(rule.action, Action::Reject | Action::RejectDrop) {
        return Err(RouteFailure {
            reason: format!("{rule} (rule)"),
            udp_unsupported: false,
        });
    }
    let mut plan = plan.map_err(|error| {
        let udp_unsupported = matches!(
            error,
            crate::groups::GroupError::UdpDisabled
                | crate::groups::GroupError::SmartUdpDisabled(_)
        );
        RouteFailure {
            reason: format!("group resolution for {rule}: {error}"),
            udp_unsupported,
        }
    })?;
    if let Err(port) = enforce_dns_port_policy(&mut plan, target.port, never_direct_dns_ports) {
        return Err(RouteFailure {
            reason: format!("{rule} (DNS port {port} direct bypass forbidden)"),
            udp_unsupported: false,
        });
    }
    let candidate = &plan.primary;
    let refusal = match &candidate.selected {
        Selected::Reject => Some(("group member: REJECT".to_owned(), false)),
        Selected::RejectDrop => Some(("group member: REJECT-DROP".to_owned(), false)),
        _ if candidate.selected.proxy_protocol().is_some_and(Protocol::closes_stream) => {
            Some((format!("group member: {}", candidate.leaf), false))
        }
        _ if rule.matched_rule() && policy.groups.path_disables_udp(&candidate.path) => Some((
            format!("group {} sets disable-udp", candidate.path.join("->")),
            true,
        )),
        _ => None,
    };
    if let Some((reason, udp_unsupported)) = refusal {
        return Err(RouteFailure {
            reason: format!("{rule} ({reason})"),
            udp_unsupported,
        });
    }
    Ok((plan, rule.choice()))
}

/// Distinguishes rule/selection refusals from errors on an allowed route.
pub(crate) enum TcpRouteFailure {
    Refused(String),
    Dial(TcpDialFailure),
}

/// Resolve once, then let the same coordinator as the mixed listener commit
/// to one upstream. Rule-time IP lookups must not pin the actual dial.
pub(crate) async fn dial_tcp(
    session: &SessionContext,
    target: &mut Target,
    deadline: tokio::time::Instant,
    never_direct_dns_ports: bool,
) -> Result<RoutedTcp, TcpRouteFailure> {
    let ip = target.ip;
    let (decision, plan) = tokio::time::timeout_at(deadline, rule_dial_plan(session, target, None))
        .await
        .map_err(|_| TcpRouteFailure::Refused("rule resolution timed out".into()))?;
    if matches!(decision.action, Action::Reject | Action::RejectDrop) {
        return Err(TcpRouteFailure::Refused(format!("{decision} (rule)")));
    }
    let mut plan = plan.map_err(|error| {
        TcpRouteFailure::Refused(format!("group resolution for {decision}: {error}"))
    })?;
    if let Err(port) = enforce_dns_port_policy(&mut plan, target.port, never_direct_dns_ports) {
        return Err(TcpRouteFailure::Refused(format!(
            "{decision} (DNS port {port} direct bypass forbidden)"
        )));
    }
    match plan.primary.selected {
        Selected::Reject => {
            return Err(TcpRouteFailure::Refused(format!(
                "{decision} (group member: REJECT)"
            )))
        }
        Selected::RejectDrop => {
            return Err(TcpRouteFailure::Refused(format!(
                "{decision} (group member: REJECT-DROP)"
            )))
        }
        _ => {}
    }
    let opened = smart_tcp::dial(session, &plan, &target.host, ip, target.port, deadline)
        .await
        .map_err(TcpRouteFailure::Dial)?;
    let (rule_kind, rule_payload) = decision.connection_fields(&session.runtime.config, target);
    Ok(RoutedTcp {
        stream: opened.stream,
        supports_half_close: opened.supports_half_close,
        rule: decision.to_string(),
        rule_kind,
        rule_payload,
        outbound: opened.outbound,
        chains: opened.chains,
        smart_decision: opened.smart_decision,
        host: target.host.clone(),
        ip,
    })
}
