use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_yaml::Value;

use super::{parse_action_with, parse_socket_mark, parse_unsigned_ranges, Action, ClientAuthMode, ConfigError, RuleContext};
use crate::inbound::{parse_authority, InboundAuth};
use crate::server_tls::InboundTls;
use crate::outbound::quic::{BbrProfile, CongestionController};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InboundKind {
    Mixed,
    Naive { congestion: CongestionController, initial_window: u64 },
    Hysteria2(Arc<super::hysteria2::Listener>),
    Tsubasa(Arc<super::tsubasa::Listener>),
    Http,
    Socks,
    Redir,
    Tproxy,
    Forward { host: String, port: u16 },
}

impl InboundKind {
    pub(crate) fn is_transparent(&self) -> bool {
        matches!(self, Self::Redir | Self::Tproxy)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtraInbound {
    pub addr: SocketAddr,
    /// Unresolved host from a top-level tunnel. Resolved before staging sockets.
    pub listen_host: Option<Arc<str>>,
    pub name: String,
    pub route_name: Option<Arc<str>>,
    pub rule: Option<Arc<str>>,
    pub routing_mark: u32,
    pub kind: InboundKind,
    pub auth: Option<Arc<InboundAuth>>,
    pub tls: Option<Arc<InboundTls>>,
    pub proxy: Option<Action>,
    pub fail_closed: bool,
    pub missing_target: Option<String>,
    pub tcp: bool,
    pub udp: bool,
}

impl ExtraInbound {
    pub(crate) fn uses_global_admission(&self) -> bool {
        self.auth.is_none() && !self.kind.is_transparent() && !matches!(self.kind, InboundKind::Forward { .. } | InboundKind::Hysteria2(_) | InboundKind::Tsubasa(_))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawListener {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    listen: Option<String>,
    port: Option<ListenerPorts>,
    rule: Option<String>,
    #[serde(default, rename = "routing-mark")]
    routing_mark: Value,
    proxy: Option<String>,
    #[serde(default, rename = "fail-closed", alias = "fail_closed")]
    fail_closed: bool,
    users: Option<Vec<User>>,
    udp: Option<bool>,
    target: Option<String>,
    network: Option<Vec<String>>,
    certificate: Option<String>,
    #[serde(rename = "private-key")]
    private_key: Option<String>,
    #[serde(rename = "client-auth-type")]
    client_auth_type: Option<String>,
    #[serde(rename = "client-auth-cert")]
    client_auth_cert: Option<String>,
    #[serde(rename = "congestion-controller")]
    congestion_controller: Option<String>,
    #[serde(rename = "bbr-profile")]
    bbr_profile: Option<String>,
    cwnd: Option<u32>,
}

impl RawListener {
    fn tls(&self, base: &Path, at: &str) -> Result<Option<Arc<InboundTls>>, ConfigError> {
        let cert = self.certificate.as_deref().unwrap_or_default();
        let key = self.private_key.as_deref().unwrap_or_default();
        let mode = ClientAuthMode::from_config(self.client_auth_type.as_deref().unwrap_or_default());
        let ca = self.client_auth_cert.as_deref().unwrap_or_default();
        let naive = self.kind == "naive";
        if (naive || self.kind == "hysteria2") && mode == ClientAuthMode::None
            && self.client_auth_type.as_deref().is_some_and(|value| !value.is_empty())
        {
            return Err(ConfigError::InvalidValue(format!("{at}: invalid {} client-auth-type", self.kind)));
        }
        if !naive && (self.congestion_controller.is_some() || self.bbr_profile.is_some() || self.cwnd.is_some()) {
            return Err(ConfigError::Unsupported(format!("{at}: unexpected QUIC congestion options for {}", self.kind)));
        }
        if mode == ClientAuthMode::None && [cert, key, ca].iter().all(|value| value.is_empty()) {
            return Ok(None);
        }
        if !matches!(self.kind.as_str(), "mixed" | "http" | "socks" | "naive" | "hysteria2") {
            return Err(ConfigError::Unsupported(format!("{at}: TLS options require a mixed, HTTP, SOCKS, naive or hysteria2 listener")));
        }
        if cert.is_empty() || key.is_empty() {
            return Err(ConfigError::InvalidValue(format!("{at}: TLS requires both certificate and private-key")));
        }
        InboundTls::new(base, cert, key, mode, ca)
            .map(|mut tls| {
                if naive {
                    Arc::make_mut(&mut tls.config).alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
                }
                Some(Arc::new(tls))
            })
            .map_err(|error| ConfigError::InvalidValue(format!("{at}: {error}")))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ListenerPorts {
    Number(u16),
    Range(String),
}

const MAX_EXTRA_PORTS: usize = 64;

fn listener_ports(spec: Option<ListenerPorts>, listener: &str) -> Result<Vec<u16>, ConfigError> {
    let spec = match spec {
        None => return Ok(vec![0]),
        Some(ListenerPorts::Number(port)) => return Ok(vec![port]),
        Some(ListenerPorts::Range(spec)) => spec,
    };
    let option = format!("{listener}.port");
    let ranges = parse_unsigned_ranges::<u16>(&spec, &option)?;
    let mut ports = Vec::new();
    for port in ranges.into_iter().flat_map(|(start, end)| start..=end) {
        if ports.len() == MAX_EXTRA_PORTS {
            return Err(ConfigError::InvalidValue(format!(
                "{option}: at most {MAX_EXTRA_PORTS} additional listen ports are supported"
            )));
        }
        if ports.contains(&port) {
            return Err(ConfigError::InvalidValue(format!(
                "{option}: duplicate listen port {port}"
            )));
        }
        ports.push(port);
    }
    if ports.is_empty() {
        ports.push(0);
    }
    Ok(ports)
}

#[derive(Deserialize)]
struct User {
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTunnel {
    network: Vec<String>,
    address: String,
    target: String,
    proxy: Option<String>,
}

pub(super) fn parse(
    listeners: Option<&Value>,
    tunnels: Option<&Value>,
    context: &RuleContext<'_>,
    base: &Path,
) -> Result<Vec<ExtraInbound>, ConfigError> {
    let mut entries = Vec::new();
    let mut names = BTreeSet::new();
    for (key, list) in [("listeners", listeners), ("tunnels", tunnels)] {
        let Some(list) = list else { continue };
        let list = list
            .as_sequence()
            .ok_or_else(|| ConfigError::InvalidValue(format!("{key} must be a list")))?;
        for (index, value) in list.iter().enumerate() {
            let at = format!("{key}[{index}]");
            let invalid = |reason: String| ConfigError::InvalidValue(format!("{at}: {reason}"));
            let (entry, ports) = if key == "listeners" {
                let mut value = value.clone();
                let hysteria2 = super::hysteria2::extract(&mut value, &at)?;
                let tsubasa = super::tsubasa::extract(&mut value, &at)?;
                let raw: RawListener = serde_yaml::from_value(value)
                    .map_err(|error| invalid(error.to_string()))?;
                let tls = raw.tls(base, &at)?;
                let ports = listener_ports(raw.port, &at)?;
                let ip = match raw.listen.as_deref().filter(|address| !address.is_empty()) {
                    Some(address) => address.parse().map_err(|_| invalid(format!("invalid listen address {address}")))?,
                    None => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                };
                let addr = SocketAddr::new(ip, ports[0]);
                let rule = raw.rule.filter(|name| !name.is_empty()).map(Arc::from);
                let routing_mark = parse_socket_mark(&raw.routing_mark, &at, "routing-mark")? as u32;
                let mut entry = if raw.kind == "tunnel" {
                    let mut entry = forward(
                        RawTunnel {
                            network: raw.network.unwrap_or_else(|| vec!["tcp".into()]),
                            address: addr.to_string(),
                            target: raw
                                .target
                                .ok_or_else(|| invalid("target is required".into()))?,
                            proxy: raw.proxy,
                        },
                        raw.name,
                        raw.fail_closed,
                        context,
                        &invalid,
                    )?;
                    entry.fail_closed = raw.fail_closed;
                    entry
                } else {
                    if (raw.network.is_some() && raw.kind != "naive") || raw.target.is_some() {
                        return Err(invalid(
                            "target requires a tunnel listener, network requires a tunnel or naive listener".into(),
                        ));
                    }
                    let kind = match raw.kind.as_str() {
                        "mixed" => InboundKind::Mixed,
                        "http" => InboundKind::Http,
                        "naive" => naive_kind(
                            raw.congestion_controller.as_deref().unwrap_or_default(),
                            raw.cwnd.unwrap_or_default(),
                            raw.bbr_profile.as_deref().unwrap_or_default(),
                        ).map_err(|error| invalid(format!("naive: {error}")))?,
                        "hysteria2" => InboundKind::Hysteria2(hysteria2.ok_or_else(|| invalid("missing hysteria2 options".into()))?),
                        "tsubasa" => InboundKind::Tsubasa(tsubasa.ok_or_else(|| invalid("missing Tsubasa options".into()))?),
                        "socks" => InboundKind::Socks,
                        "redir" if cfg!(target_os = "linux") => InboundKind::Redir,
                        "tproxy" if cfg!(target_os = "linux") => InboundKind::Tproxy,
                        other => {
                            return Err(ConfigError::Unsupported(format!(
                                "{at}: listener type '{other}'"
                            )))
                        }
                    };
                    if kind.is_transparent() && raw.users.is_some() {
                        return Err(invalid(
                            "transparent listeners cannot accept proxy credentials".into(),
                        ));
                    }
                    let (tcp, udp) = if matches!(kind, InboundKind::Hysteria2(_)) {
                        if raw.udp.is_some() {
                            return Err(invalid("hysteria2 always uses QUIC, remove the udp option".into()));
                        }
                        if tls.is_none() {
                            return Err(invalid("hysteria2 requires certificate and private-key".into()));
                        }
                        (false, true)
                    } else if matches!(kind, InboundKind::Tsubasa(_)) {
                        if raw.udp.is_some() {
                            return Err(invalid("tsubasa uses a UDP listener".into()));
                        }
                        (false, true)
                    } else if matches!(kind, InboundKind::Naive { .. }) {
                        if raw.udp.is_some() {
                            return Err(invalid("naive: use network to select TCP or QUIC".into()));
                        }
                        naive_transports(raw.users.as_deref(), raw.network.as_deref(), tls.is_some())
                            .map_err(|error| invalid(format!("naive: {error}")))?
                    } else {
                        (true, kind != InboundKind::Redir && raw.udp.unwrap_or(tls.is_none()))
                    };
                    let (proxy, missing_target) = parse_proxy(raw.proxy, raw.fail_closed, context)?;
                    ExtraInbound {
                        addr,
                        listen_host: None,
                        route_name: None,
                        rule: None,
                        routing_mark: 0,
                        name: raw.name,
                        kind,
                        auth: raw.users.map(|users| Arc::new(InboundAuth {
                            users: users
                                .into_iter()
                                .map(|user| (user.username, user.password))
                                .collect(),
                        })),
                        tls,
                        proxy,
                        fail_closed: raw.fail_closed,
                        missing_target,
                        tcp,
                        udp,
                    }
                };
                entry.route_name = Some(Arc::from(entry.name.as_str()));
                entry.rule = rule;
                // Mihomo's REDIR and TPROXY constructors bypass the marked
                // inbound ListenConfig used by HTTP, SOCKS, mixed and tunnel.
                if !entry.kind.is_transparent() {
                    entry.routing_mark = routing_mark;
                }
                (entry, ports)
            } else {
                let raw: RawTunnel = if let Some(spec) = value.as_str() {
                    let fields: Vec<_> = spec.split(',').map(str::trim).collect();
                    if !(3..=4).contains(&fields.len()) {
                        return Err(invalid("expected network,address,target[,proxy]".into()));
                    }
                    RawTunnel {
                        network: fields[0].split('/').map(str::to_string).collect(),
                        address: fields[1].into(),
                        target: fields[2].into(),
                        proxy: fields.get(3).map(|proxy| proxy.to_string()),
                    }
                } else {
                    serde_yaml::from_value(value.clone())
                        .map_err(|error| invalid(error.to_string()))?
                };
                let entry = forward(raw, at.clone(), false, context, &invalid)?;
                let port = entry.addr.port();
                (entry, vec![port])
            };
            if entry.name.is_empty() || !names.insert(entry.name.clone()) {
                return Err(invalid("empty or duplicate listener name".into()));
            }
            if entries.len() + ports.len() > MAX_EXTRA_PORTS {
                return Err(invalid(format!(
                    "at most {MAX_EXTRA_PORTS} additional listen ports are supported"
                )));
            }
            let first = entries.len();
            entries.push(entry);
            for port in ports.into_iter().skip(1) {
                let mut entry = entries[first].clone();
                entry.addr.set_port(port);
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

fn naive_kind(
    controller: &str,
    cwnd: u32,
    profile: &str,
) -> Result<InboundKind, &'static str> {
    let congestion = match controller {
        "" => CongestionController::Default,
        "cubic" => CongestionController::Cubic,
        "new_reno" => CongestionController::NewReno,
        "bbr" | "bbr_meta_v1" | "bbr_meta_v2" => CongestionController::Bbr,
        _ => return Err("invalid congestion-controller"),
    };
    // As with the QUIC outbounds, Quinn approximates the profile with
    // its initial window. The legacy sender uses cwnd alone.
    let profile = match profile {
        "" => None,
        name => Some(BbrProfile::parse(name).ok_or("invalid bbr-profile")?),
    };
    let initial_window = u64::from(if cwnd == 0 { 32 } else { cwnd }) * 1200;
    let initial_window = if controller == "bbr_meta_v1" {
        initial_window
    } else {
        profile.map_or(initial_window, BbrProfile::initial_window)
    };
    Ok(InboundKind::Naive { congestion, initial_window })
}

// The outer network selects HTTP transports. UoT can run over either.
fn naive_transports(
    users: Option<&[User]>,
    network: Option<&[String]>,
    tls: bool,
) -> Result<(bool, bool), &'static str> {
    let users = users.unwrap_or_default();
    if users.is_empty() {
        return Err("at least one user is required");
    }
    let mut names = BTreeSet::new();
    for user in users {
        if user.username.is_empty() || user.username.contains(':') {
            return Err("username must be nonempty and cannot contain a colon");
        }
        if !names.insert(&user.username) {
            return Err("duplicate username");
        }
    }
    let network = network.unwrap_or_default();
    let (mut tcp, mut udp) = (network.is_empty(), false);
    for name in network {
        match name.to_ascii_lowercase().as_str() {
            "tcp" => tcp = true,
            "udp" => udp = true,
            _ => return Err("network must contain only tcp or udp"),
        }
    }
    if udp && !tls {
        return Err("QUIC requires a certificate and private-key");
    }
    Ok((tcp, udp))
}

fn parse_proxy(
    proxy: Option<String>,
    fail_closed: bool,
    context: &RuleContext<'_>,
) -> Result<(Option<Action>, Option<String>), ConfigError> {
    let Some(name) = proxy.filter(|name| !name.is_empty()) else {
        return Ok((None, None));
    };
    match parse_action_with(&name, context) {
        Ok(action) => Ok((Some(action), None)),
        Err(_) if fail_closed => Ok((Some(Action::Reject), Some(name))),
        Err(error) => Err(error),
    }
}

fn forward(
    raw: RawTunnel,
    name: String,
    fail_closed: bool,
    context: &RuleContext<'_>,
    invalid: &impl Fn(String) -> ConfigError,
) -> Result<ExtraInbound, ConfigError> {
    if raw.network.is_empty()
        || raw
            .network
            .iter()
            .any(|net| !matches!(net.as_str(), "tcp" | "udp"))
    {
        return Err(invalid("expected tcp or udp networks".into()));
    }
    let (host, port) = parse_authority(&raw.target).map_err(|error| invalid(error.to_string()))?;
    let (addr, listen_host) = parse_tunnel_address(&raw.address)
        .ok_or_else(|| invalid(format!("invalid listen address {}", raw.address)))?;
    let (proxy, missing_target) = parse_proxy(raw.proxy, fail_closed, context)?;
    Ok(ExtraInbound {
        addr,
        listen_host,
        name,
        route_name: None,
        rule: None,
        routing_mark: 0,
        kind: InboundKind::Forward { host, port },
        auth: None,
        tls: None,
        proxy,
        fail_closed,
        missing_target,
        tcp: raw.network.iter().any(|net| net == "tcp"),
        udp: raw.network.iter().any(|net| net == "udp"),
    })
}

fn parse_tunnel_address(address: &str) -> Option<(SocketAddr, Option<Arc<str>>)> {
    if let Ok(addr) = address.parse() {
        return Some((addr, None));
    }
    let (host, port) = address.rsplit_once(':')?;
    let port = port.parse().ok()?;
    if host.chars().any(|c| {
        c.is_whitespace() || c.is_control() || matches!(c, ':' | '[' | ']' | '/' | '\\')
    }) {
        return None;
    }
    let unresolved = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    Some((unresolved, (!host.is_empty()).then(|| Arc::from(host))))
}

/// Resolve each distinct bind hostname once before installing a generation.
/// Go selects the first IPv4 address for an unqualified named listener if one exists.
pub(crate) fn resolve_tunnel_hosts(entries: &mut [ExtraInbound]) -> Result<(), ConfigError> {
    let mut resolved = BTreeMap::new();
    for entry in entries {
        let Some(host) = entry.listen_host.take() else { continue };
        let port = entry.addr.port();
        let addr = if let Some(&addr) = resolved.get(&host) {
            addr
        } else {
            let invalid = |reason| ConfigError::InvalidValue(format!(
                "{}: cannot resolve listen address {host}:{port}: {reason}", entry.name
            ));
            let addr = (host.as_ref(), port).to_socket_addrs()
                .map_err(|error| invalid(error.to_string()))?
                .min_by_key(SocketAddr::is_ipv6)
                .ok_or_else(|| invalid("no addresses".into()))?;
            resolved.insert(host, addr);
            addr
        };
        entry.addr = addr;
        entry.addr.set_port(port);
    }
    Ok(())
}
