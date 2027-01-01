//! NetworkExtension host commands. iOS links the Swift bridge into the host;
//! macOS loads it from Frameworks only in bundles shipping the Rust tunnel.
//! Other packages return the stable unsupported-platform error.
//!
//! Error codes are the `BillowVPNError.Code` values used by the extensions
//! (0 providerFailed … 10 hostNotReady) plus the local `notIos`/`badResponse`
//! codes. The frontend displays `message` and can branch on `code`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::{Ipv4Addr, Ipv6Addr};

/// `notIos`: the host has no NetworkExtension bridge on this platform.
pub const CODE_NOT_IOS: i32 = 11;
/// `badResponse`: the host bridge returned malformed JSON or an unknown shape.
pub const CODE_BAD_RESPONSE: i32 = 12;
/// Minimum accepted custom Apple Packet Tunnel MTU (RFC 791).
pub const MIN_TUNNEL_MTU: u32 = 576;
/// Maximum accepted custom Apple Packet Tunnel MTU (jumbo/Apple cap).
pub const MAX_TUNNEL_MTU: u32 = 9000;

const ERROR_DOMAIN: &str = "app.billow.client.ios_vpn";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IosVpnError {
    pub code: i32,
    pub message: String,
    pub domain: String,
    /// Stable name of a common failure. The App Intents show their own text for
    /// it in the system language instead of `message`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<IosIntentReason>,
}

impl IosVpnError {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            domain: ERROR_DOMAIN.to_string(),
            reason: None,
        }
    }

    pub(crate) fn host(message: impl Into<String>) -> Self {
        Self::new(CODE_BAD_RESPONSE, message)
    }

    pub(crate) fn not_ios_error() -> Self {
        Self::not_ios()
    }

    fn not_ios() -> Self {
        Self::new(
            CODE_NOT_IOS,
            "This app does not include a NetworkExtension bridge",
        )
    }

    fn bad_response(message: impl Into<String>) -> Self {
        Self::new(CODE_BAD_RESPONSE, message)
    }
}

impl std::fmt::Display for IosVpnError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} (code {})", self.message, self.code)
    }
}

impl std::error::Error for IosVpnError {}

/// One engine row for the settings card. Mirrors
/// `BillowMobileEntry.EngineState` in the host target.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosEngineState {
    pub engine: String,
    pub installed: bool,
    pub connected: bool,
    /// Older bridges returned only confirmed provider replies for connected sessions.
    #[serde(default = "details_available")]
    pub details_available: bool,
    pub version: Option<String>,
    pub engine_version: Option<String>,
    pub resource_dir: Option<std::path::PathBuf>,
    pub started_at_ms: Option<u64>,
    pub resident_bytes: Option<u64>,
    pub footprint_bytes: Option<u64>,
    pub controller_port: Option<u16>,
    pub in_bytes: Option<u64>,
    pub out_bytes: Option<u64>,
    pub upload_total: Option<u64>,
    pub download_total: Option<u64>,
    pub last_error: Option<String>,
}

fn details_available() -> bool { true }

/// `ProviderStatus` written by either extension; used when a session replies
/// to the host `status` message. Mirrors `Shared/ProviderSupport.swift`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosStatus {
    pub extension_id: String,
    pub engine: String,
    pub embedded_version: Option<String>,
    pub running: bool,
    pub version: Option<String>,
    pub loopback_port: Option<u16>,
    pub loopback_listen: Option<String>,
    pub last_error: Option<String>,
    pub error_code: Option<i32>,
    pub started_at: Option<String>,
    /// Live counters + process peak RSS. Published by the Rust extension's
    /// `billow_ios_vpn_stats`; absent for Mihomo and older builds. The Swift
    /// host carries the same object in `ProviderStatus.stats` (reply, bridge
    /// and `status/<engine>.json`), so `ios_vpn_status("rust").stats` exposes
    /// these counters whenever the extension replied.
    #[serde(default)]
    pub stats: Option<IosStats>,
}

/// The Rust extension's `stats` object (`billow_ios_vpn_stats`). Every field is
/// optional so a reply without a counter still decodes; key names mirror the
/// JSON emitted by the kernel and the extension's status reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosStats {
    pub running: Option<bool>,
    pub version: Option<String>,
    pub generation: Option<u64>,
    pub reloads: Option<u64>,
    pub peak_rss_bytes: Option<u64>,
    pub resident_bytes: Option<u64>,
    pub footprint_bytes: Option<u64>,
    pub peak_footprint_bytes: Option<u64>,
    pub controller_port: Option<u16>,
    pub in_packets: Option<u64>,
    pub in_bytes: Option<u64>,
    pub out_packets: Option<u64>,
    pub out_bytes: Option<u64>,
    pub upload_total: Option<u64>,
    pub download_total: Option<u64>,
    pub tcp_opened: Option<u64>,
    pub tcp_closed: Option<u64>,
    pub tcp_rejected: Option<u64>,
    pub tcp_flows: Option<u64>,
    pub tcp_flow_high: Option<u64>,
    pub udp_datagrams: Option<u64>,
    pub udp_replies: Option<u64>,
    pub udp_flows: Option<u64>,
    pub udp_flow_high: Option<u64>,
    pub dns_queries: Option<u64>,
    pub dns_failures: Option<u64>,
    pub invalid_packets: Option<u64>,
    pub fragments: Option<u64>,
    pub unsupported_protocols: Option<u64>,
    pub icmp_dropped: Option<u64>,
    pub dropped_inbound: Option<u64>,
    pub dropped_egress: Option<u64>,
    pub queue_high: Option<u64>,
    pub queued_packets: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosPrepareResult {
    pub version: String,
    pub engines: Vec<String>,
    pub files: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosSelected {
    pub selected: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosOnDemandResult {
    pub enabled: bool,
    #[serde(default)]
    pub trusted_ssids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosSecretGetResult {
    pub found: bool,
    #[serde(default)]
    pub value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosSecretDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutsProfileEntry {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutsGroupEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    pub nodes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutsIndex {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Vec<ShortcutsProfileEntry>,
    #[serde(default)]
    pub groups: Vec<ShortcutsGroupEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosShortcutsIndexSummary {
    pub profiles: usize,
    pub groups: usize,
}

/// Today's recorded traffic with the local date it belongs to, so a widget
/// can drop it after midnight.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetUsage {
    pub date: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetQuota {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire: Option<u64>,
}

/// Everything the iOS widgets may show, written to `widget/<engine>.json` in the
/// App Group. Only names and counters: never a subscription link, a server
/// address or a password. The connection state is read from the system.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct WidgetState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The custom-node profile, which the widget names in the system language.
    #[serde(default)]
    pub custom_profile: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The exit server after following nested groups.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub today: Option<WidgetUsage>,
    /// False when this process cannot read the history; the host then keeps the
    /// usage already in the file.
    #[serde(default)]
    pub today_known: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota: Option<WidgetQuota>,
    #[serde(default)]
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "action")]
pub enum IosIntentRequest {
    #[serde(rename = "setMode")]
    SetMode { mode: String },
    #[serde(rename = "switchProfile", rename_all = "camelCase")]
    SwitchProfile {
        profile_id: String,
        #[serde(default)]
        profile_name: Option<String>,
    },
    #[serde(rename = "selectNode")]
    SelectNode { group: String, node: String },
}

/// Failures the App Intents explain in the system language.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum IosIntentReason {
    InvalidRequest,
    UnsupportedMode,
    ProfileNotFound,
}

/// What an intent did. Swift words it in the system language, so no display
/// text is sent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IosIntentOutcome {
    ModeSet { mode: String },
    ProfileSwitched { profile: String },
    NodeSelected { group: String, node: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct IosIntentPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<IosIntentOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_reload: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_reconnect: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosIntentResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<IosIntentPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<IosVpnError>,
}

impl IosIntentResponse {
    pub fn ok(payload: IosIntentPayload) -> Self {
        Self {
            ok: true,
            data: Some(payload),
            error: None,
        }
    }

    pub fn err(code: i32, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(IosVpnError::new(code, message)),
        }
    }

    pub fn refuse(code: i32, reason: IosIntentReason, message: impl Into<String>) -> Self {
        let mut response = Self::err(code, message);
        if let Some(error) = response.error.as_mut() {
            error.reason = Some(reason);
        }
        response
    }

    #[allow(dead_code)]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| {
            r#"{"ok":false,"error":{"code":0,"message":"intent response encoding failed","domain":"app.billow.client.ios_vpn"}}"#.to_string()
        })
    }
}

/// Parsed IPv4 or IPv6 CIDR entry suitable for `NEIPv4Route` / `NEIPv6Route`.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedCidrRoute {
    V4 {
        address: Ipv4Addr,
        subnet_mask: Ipv4Addr,
        prefix: u8,
    },
    V6 {
        address: Ipv6Addr,
        prefix: u8,
    },
}

#[allow(dead_code)]
impl ParsedCidrRoute {
    pub fn canonical(&self) -> String {
        match self {
            Self::V4 { address, prefix, .. } => format!("{address}/{prefix}"),
            Self::V6 { address, prefix } => format!("{address}/{prefix}"),
        }
    }
}

/// Parses an IPv4/IPv6 CIDR string (or bare IP address, treated as `/32` or
/// `/128`) into a masked network route. Malformed addresses, invalid prefix
/// lengths, and zone-scoped strings return `None`.
#[allow(dead_code)]
pub fn parse_cidr_route(raw: &str) -> Option<ParsedCidrRoute> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = trimmed.split('/');
    let host_part = parts.next()?.trim();
    let prefix_part = parts.next();
    if parts.next().is_some() || host_part.is_empty() || host_part.contains('%') {
        return None;
    }
    let parsed_prefix = match prefix_part {
        Some(raw_prefix) => {
            let p = raw_prefix.trim();
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(p.parse::<u8>().ok()?)
        }
        None => None,
    };

    if let Ok(ip) = host_part.parse::<Ipv4Addr>() {
        let prefix = parsed_prefix.unwrap_or(32);
        if prefix > 32 {
            return None;
        }
        let mask_u32 = if prefix == 0 {
            0u32
        } else {
            !0u32 << (32 - u32::from(prefix))
        };
        let net_u32 = u32::from(ip) & mask_u32;
        return Some(ParsedCidrRoute::V4 {
            address: Ipv4Addr::from(net_u32),
            subnet_mask: Ipv4Addr::from(mask_u32),
            prefix,
        });
    }

    if let Ok(ip) = host_part.parse::<Ipv6Addr>() {
        let prefix = parsed_prefix.unwrap_or(128);
        if prefix > 128 {
            return None;
        }
        let mask_u128 = if prefix == 0 {
            0u128
        } else {
            !0u128 << (128 - u32::from(prefix))
        };
        let net_u128 = u128::from(ip) & mask_u128;
        return Some(ParsedCidrRoute::V6 {
            address: Ipv6Addr::from(net_u128),
            prefix,
        });
    }

    None
}

/// Validates and canonicalizes a list of route-exclude CIDR entries, ignoring
/// invalid items and deduplicating while preserving order.
#[allow(dead_code)]
pub fn sanitize_route_exclude_address<S: AsRef<str>>(entries: &[S]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        if let Some(parsed) = parse_cidr_route(entry.as_ref()) {
            let canonical = parsed.canonical();
            if !out.contains(&canonical) {
                out.push(canonical);
            }
        }
    }
    out
}

/// Accepts `0` (use platform default 9000) or `576..=9000`; out-of-range values
/// return `None`.
#[allow(dead_code)]
pub fn sanitize_tunnel_mtu(mtu: u32) -> Option<u32> {
    if mtu == 0 || (MIN_TUNNEL_MTU..=MAX_TUNNEL_MTU).contains(&mtu) {
        Some(mtu)
    } else {
        None
    }
}

/// Trims, strips control characters, and deduplicates `dns-hijack` entries
/// (capped at 20 items to match `TunSettings`).
#[allow(dead_code)]
pub fn sanitize_dns_hijack<S: AsRef<str>>(entries: &[S]) -> Vec<String> {
    let mut out = Vec::new();
    for entry in entries {
        let cleaned: String = entry
            .as_ref()
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(300)
            .collect();
        if !cleaned.is_empty() && !out.contains(&cleaned) {
            out.push(cleaned);
        }
        if out.len() >= 20 {
            break;
        }
    }
    out
}

/// Apple Packet Tunnel network tuning parameters passed alongside host tunnel
/// lifecycle commands (`connect` / `reload`) and mirrored in `config.yaml`.
#[allow(dead_code)]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IosTunnelTuning {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_exclude_address: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_hijack: Option<Vec<String>>,
}

#[allow(dead_code)]
impl IosTunnelTuning {
    /// Builds a sanitized tuning payload from raw TUN settings values so
    /// `profile.rs` / `lib.rs` can forward `route_exclude_address`, `mtu`,
    /// and `dns_hijack` directly.
    pub fn from_tun_settings(
        route_exclude_address: Option<&[String]>,
        mtu: u32,
        dns_hijack: Option<&[String]>,
    ) -> Self {
        Self {
            route_exclude_address: route_exclude_address.map(sanitize_route_exclude_address),
            mtu: sanitize_tunnel_mtu(mtu),
            dns_hijack: dns_hijack.map(sanitize_dns_hijack),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.route_exclude_address.is_none() && self.mtu.is_none() && self.dns_hijack.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostRequest {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, rename = "stagedDir", skip_serializing_if = "Option::is_none")]
    pub staged_dir: Option<String>,
    #[serde(default, rename = "makeActive", skip_serializing_if = "Option::is_none")]
    pub make_active: Option<bool>,
    #[serde(default, rename = "identifyByContents", skip_serializing_if = "Option::is_none")]
    pub identify_by_contents: Option<bool>,
    #[serde(default, rename = "preparedFrom", skip_serializing_if = "Option::is_none")]
    pub prepared_from: Option<String>,
    #[serde(default, rename = "startedAtMs", skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, rename = "trustedSsids", skip_serializing_if = "Option::is_none")]
    pub trusted_ssids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeping: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<ShortcutsIndex>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<WidgetState>,
    #[serde(default, rename = "allowLan", skip_serializing_if = "Option::is_none")]
    pub allow_lan: Option<bool>,
    #[serde(default, rename = "routeExcludeAddress", skip_serializing_if = "Option::is_none")]
    pub route_exclude_address: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtu: Option<u32>,
    #[serde(default, rename = "dnsHijack", skip_serializing_if = "Option::is_none")]
    pub dns_hijack: Option<Vec<String>>,
}

impl HostRequest {
    fn new(command: &str) -> Self {
        Self {
            command: command.to_string(),
            engine: None,
            version: None,
            staged_dir: None,
            make_active: None,
            identify_by_contents: None,
            prepared_from: None,
            started_at_ms: None,
            enabled: None,
            trusted_ssids: None,
            keeping: None,
            service: None,
            account: None,
            value: None,
            index: None,
            state: None,
            allow_lan: None,
            route_exclude_address: None,
            mtu: None,
            dns_hijack: None,
        }
    }

    fn engine(mut self, engine: &str) -> Self {
        self.engine = Some(engine.to_string());
        self
    }

    fn version(mut self, version: &str) -> Self {
        self.version = Some(version.to_string());
        self
    }

    fn staged_dir(mut self, staged_dir: &str) -> Self {
        self.staged_dir = Some(staged_dir.to_string());
        self
    }

    #[cfg(any(target_os = "macos", test))]
    fn make_active(mut self, active: bool) -> Self {
        self.make_active = Some(active);
        self
    }

    fn keeping(mut self, keeping: Vec<String>) -> Self {
        self.keeping = Some(keeping);
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_route_exclude_address<S: AsRef<str>>(mut self, routes: &[S]) -> Self {
        self.route_exclude_address = Some(sanitize_route_exclude_address(routes));
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_mtu(mut self, mtu: u32) -> Self {
        self.mtu = sanitize_tunnel_mtu(mtu);
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_dns_hijack<S: AsRef<str>>(mut self, entries: &[S]) -> Self {
        self.dns_hijack = Some(sanitize_dns_hijack(entries));
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_tunnel_tuning(mut self, tuning: &IosTunnelTuning) -> Self {
        if let Some(routes) = tuning.route_exclude_address.as_deref() {
            self.route_exclude_address = Some(sanitize_route_exclude_address(routes));
        }
        if let Some(mtu) = tuning.mtu.and_then(sanitize_tunnel_mtu) {
            self.mtu = Some(mtu);
        }
        if let Some(entries) = tuning.dns_hijack.as_deref() {
            self.dns_hijack = Some(sanitize_dns_hijack(entries));
        }
        self
    }

    #[allow(dead_code)]
    pub(crate) fn connect_request(
        engine: &str,
        version: &str,
        tuning: Option<&IosTunnelTuning>,
    ) -> Self {
        let req = Self::new("connect").engine(engine).version(version);
        match tuning {
            Some(tuning) => req.with_tunnel_tuning(tuning),
            None => req,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn reload_request(engine: &str, tuning: Option<&IosTunnelTuning>) -> Self {
        let req = Self::new("reload").engine(engine);
        match tuning {
            Some(tuning) => req.with_tunnel_tuning(tuning),
            None => req,
        }
    }
}

#[derive(Debug, Deserialize)]
struct HostResponse {
    ok: bool,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    error: Option<HostError>,
}

#[derive(Debug, Deserialize)]
struct HostError {
    #[serde(default)]
    code: i32,
    #[serde(default)]
    message: String,
    #[serde(default)]
    domain: String,
}

/// Transport seam for unit tests; the production implementation is the C ABI
/// exported by the host Swift target.
pub(crate) trait HostTransport {
    fn request(&self, payload: &str) -> Result<String, IosVpnError>;
}

pub(crate) struct PlatformTransport;

#[cfg(any(target_os = "macos", test))]
fn embedded_mac_bridge(executable: &std::path::Path) -> Option<std::path::PathBuf> {
    let bin = executable.parent()?;
    let contents = bin.parent()?;
    (bin.ends_with("MacOS") && contents.ends_with("Contents")
        && contents.join("PlugIns/BillowRust.appex").is_dir())
        .then(|| contents.join("Frameworks/libBillowVPN.dylib"))
}

#[cfg(target_os = "macos")]
fn mac_bridge_path() -> Option<&'static std::path::Path> {
    static PATH: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| embedded_mac_bridge(&std::env::current_exe().ok()?)).as_deref()
}

pub(crate) fn mac_packet_tunnel() -> bool {
    #[cfg(target_os = "macos")]
    { mac_bridge_path().is_some() }
    #[cfg(not(target_os = "macos"))]
    { false }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
type RequestFn = unsafe extern "C" fn(*const std::ffi::c_char) -> *mut std::ffi::c_char;
#[cfg(any(target_os = "ios", target_os = "macos"))]
type FreeFn = unsafe extern "C" fn(*mut std::ffi::c_char);

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn bridge_request(payload: &str, request: RequestFn, free: FreeFn) -> Result<String, IosVpnError> {
    let input = std::ffi::CString::new(payload)
        .map_err(|_| IosVpnError::bad_response("request contained a NUL byte"))?;
    let pointer = unsafe { request(input.as_ptr()) };
    if pointer.is_null() { return Err(IosVpnError::bad_response("host bridge returned no response")); }
    let text = unsafe { std::ffi::CStr::from_ptr(pointer) }.to_string_lossy().into_owned();
    unsafe { free(pointer) };
    Ok(text)
}

impl HostTransport for PlatformTransport {
    fn request(&self, payload: &str) -> Result<String, IosVpnError> {
        #[cfg(target_os = "ios")]
        {
            unsafe extern "C" {
                fn billow_mobile_request(request: *const std::ffi::c_char) -> *mut std::ffi::c_char;
                fn billow_mobile_free(pointer: *mut std::ffi::c_char);
            }
            bridge_request(payload, billow_mobile_request, billow_mobile_free)
        }
        #[cfg(target_os = "macos")]
        {
            let path = mac_bridge_path().ok_or_else(IosVpnError::not_ios)?;
            // The Swift singleton and its async callbacks must outlive individual requests.
            static LIB: std::sync::OnceLock<Result<libloading::Library, String>> = std::sync::OnceLock::new();
            let library = LIB.get_or_init(|| unsafe { libloading::Library::new(path) }
                .map_err(|error| format!("load {}: {error}", path.display())))
                .as_ref().map_err(|error| IosVpnError::host(error.clone()))?;
            unsafe {
                let request = library.get::<RequestFn>(b"billow_mobile_request")
                    .map_err(|error| IosVpnError::host(error.to_string()))?;
                let free = library.get::<FreeFn>(b"billow_mobile_free")
                    .map_err(|error| IosVpnError::host(error.to_string()))?;
                bridge_request(payload, *request, *free)
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            let _ = payload;
            Err(IosVpnError::not_ios())
        }
    }
}

pub(crate) fn dispatch<T: HostTransport>(
    transport: &T,
    request: &HostRequest,
) -> Result<Value, IosVpnError> {
    let payload = serde_json::to_string(request)
        .map_err(|error| IosVpnError::bad_response(format!("request encoding failed: {error}")))?;
    let text = transport.request(&payload)?;
    let response: HostResponse = serde_json::from_str(&text).map_err(|error| {
        IosVpnError::bad_response(format!("host bridge returned invalid JSON: {error}"))
    })?;
    if response.ok {
        return Ok(response.data.unwrap_or(Value::Null));
    }
    let error = response.error.unwrap_or(HostError {
        code: 0,
        message: "host bridge rejected the request without a message".to_string(),
        domain: ERROR_DOMAIN.to_string(),
    });
    Err(IosVpnError {
        code: error.code,
        message: if error.message.is_empty() {
            "host bridge error".to_string()
        } else {
            error.message
        },
        domain: if error.domain.is_empty() {
            ERROR_DOMAIN.to_string()
        } else {
            error.domain
        },
        reason: None,
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn mac_login_item(command: &str) -> Result<bool, IosVpnError> {
    decode(dispatch(&PlatformTransport, &HostRequest::new(command))?)
}

fn decode<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, IosVpnError> {
    serde_json::from_value(value)
        .map_err(|error| IosVpnError::bad_response(format!("host response shape: {error}")))
}

fn run<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, IosVpnError> + Send + 'static,
) -> impl std::future::Future<Output = Result<T, IosVpnError>> {
    async move {
        tauri::async_runtime::spawn_blocking(call)
            .await
            .map_err(|error| IosVpnError::bad_response(format!("host bridge task failed: {error}")))?
    }
}

#[tauri::command]
pub async fn ios_vpn_engines() -> Result<Vec<IosEngineState>, IosVpnError> {
    run(engine_states).await
}

pub(crate) fn engine_states() -> Result<Vec<IosEngineState>, IosVpnError> {
    decode(dispatch(&PlatformTransport, &HostRequest::new("engines"))?)
}

#[cfg(any(target_os = "ios", test))]
pub(crate) fn launch_ios_tunnel(
    transport: &impl HostTransport,
    stage: impl FnOnce(&str) -> Result<(String, tempfile::TempDir), IosVpnError>,
) -> Result<(), IosVpnError> {
    let selected: IosSelected = decode(dispatch(transport, &HostRequest::new("selected"))?)?;
    let engine = selected.selected;
    let (version, directory) = stage(&engine)?;
    // Staging GEO and providers can take seconds. System Settings or another
    // host surface may have connected while we were copying those files.
    let rows: Vec<IosEngineState> = decode(dispatch(transport, &HostRequest::new("engines"))?)?;
    if rows.iter().any(|row| row.connected) { return Ok(()); }
    if !rows.iter().any(|row| row.engine == engine && row.installed) {
        return Err(IosVpnError::host("Selected Packet Tunnel is unavailable"));
    }
    let prepared = prepare_with_transport(transport, &version, &directory.path().to_string_lossy(), Some(&engine), engine == "rust")?;
    dispatch(transport, &HostRequest::new("select").engine(&engine))?;
    dispatch(transport, &HostRequest::new("connect").engine(&engine).version(&prepared.version))?;
    Ok(())
}

/// Each version is a separate App Group directory. A running Rust engine
/// retains its original directory, so cross-version changes need a new session.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn apply_rust_tunnel(
    transport: &impl HostTransport,
    version: &str,
    staged: &str,
    live_version: Option<&str>,
    force: bool,
) -> Result<(), IosVpnError> {
    apply_rust_tunnel_with_tuning(transport, version, staged, live_version, force, None)
}

#[allow(dead_code)]
#[cfg(any(target_os = "macos", test))]
pub(crate) fn apply_rust_tunnel_with_tuning(
    transport: &impl HostTransport,
    version: &str,
    staged: &str,
    live_version: Option<&str>,
    force: bool,
    tuning: Option<&IosTunnelTuning>,
) -> Result<(), IosVpnError> {
    let prepared: IosPrepareResult = decode(dispatch(transport,
        &HostRequest::new("prepare").engine("rust").version(version).staged_dir(staged).make_active(false),
    )?)?;
    let version = prepared.version.as_str();
    let reconnect = live_version.is_some_and(|live| live != version || force);
    let previous = live_version.filter(|live| reconnect && !live.is_empty()).map(|live| {
        let mut request = HostRequest::new("activeVersion");
        request.prepared_from = Some(live.to_string());
        let recovery = dispatch(transport, &request).ok()
            .and_then(|value| value.as_str().filter(|version| !version.is_empty()).map(str::to_string))
            .unwrap_or_else(|| live.to_string());
        (live, recovery)
    });
    if reconnect { disconnect_tunnel(transport)?; }
    let start = live_version.is_none() || reconnect;
    let command = if start {
        HostRequest::connect_request("rust", version, tuning)
    } else {
        HostRequest::reload_request("rust", tuning)
    };
    let result = dispatch(transport, &command).and_then(|_| activate_rust_resources(transport, version));
    if let Err(error) = result {
        if start {
            let restore = |version: &str| {
                dispatch(transport, &HostRequest::new("connect").engine("rust").version(version))?;
                activate_rust_resources(transport, version)
            };
            let rollback = || {
                // The system may have accepted a start before verification failed.
                disconnect_tunnel(transport)?;
                let Some((live, recovery)) = &previous else { return Ok(false); };
                match restore(recovery) {
                    Ok(()) => Ok(false),
                    Err(first) if *live != recovery.as_str() => {
                        disconnect_tunnel(transport).and_then(|()| restore(live)).map_err(|second| {
                            IosVpnError::new(first.code, format!("{first}. Earlier version: {second}"))
                        })?;
                        Ok(true)
                    }
                    Err(error) => Err(error),
                }
            };
            match rollback() {
                Ok(false) => {}
                Ok(true) => return Err(IosVpnError::new(error.code, format!("{error}. VPN recovered with the earlier resource version"))),
                Err(recovery) => return Err(IosVpnError::new(error.code, format!("{error}. VPN recovery: {recovery}"))),
            }
        }
        return Err(error);
    }
    // The active version and any other running session are also protected by Swift.
    let keeping = live_version.into_iter().map(str::to_string).collect();
    let _ = dispatch(transport, &HostRequest::new("prune").keeping(keeping));
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn connect_with_tuning(
    transport: &impl HostTransport,
    engine: &str,
    version: &str,
    tuning: Option<&IosTunnelTuning>,
) -> Result<(), IosVpnError> {
    dispatch(transport, &HostRequest::connect_request(engine, version, tuning))?;
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn reload_with_tuning(
    transport: &impl HostTransport,
    engine: &str,
    tuning: Option<&IosTunnelTuning>,
) -> Result<(), IosVpnError> {
    dispatch(transport, &HostRequest::reload_request(engine, tuning))?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn activate_rust_resources(transport: &impl HostTransport, version: &str) -> Result<(), IosVpnError> {
    dispatch(transport, &HostRequest::new("activate").engine("rust").version(version))?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn prepare_rust_resources(transport: &impl HostTransport, version: &str, staged: &str) -> Result<(), IosVpnError> {
    dispatch(transport, &HostRequest::new("prepare").engine("rust").version(version).staged_dir(staged))?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn prepare_rust_inbound_resources(
    transport: &impl HostTransport, version: &str, staged: &str, running: &str, started_at_ms: Option<u64>,
) -> Result<(), IosVpnError> {
    let mut request = HostRequest::new("prepare").engine("rust").version(version).staged_dir(staged).make_active(false);
    request.prepared_from = Some(running.to_string());
    request.started_at_ms = started_at_ms;
    dispatch(transport, &request).map(|_| ())
}

pub(crate) fn disconnect_tunnel(transport: &impl HostTransport) -> Result<(), IosVpnError> {
    dispatch(transport, &HostRequest::new("disconnect"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn set_mac_recovery(enabled: bool) -> Result<(), IosVpnError> {
    let mut request = HostRequest::new("setRecovery");
    request.enabled = Some(enabled);
    dispatch(&PlatformTransport, &request)?;
    Ok(())
}

/// Kill Switch flags the host reports back after saving them (R5).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct IosKillSwitch {
    pub enabled: bool,
    #[serde(rename = "allowLan")]
    pub allow_lan: bool,
}

/// `{"command":"setKillSwitch","enabled":…,"allowLan":…}` (R5). The host
/// sets `includeAllNetworks` / `excludeLocalNetworks`; they apply on the next
/// tunnel start.
pub(crate) fn set_kill_switch_with(
    transport: &impl HostTransport,
    enabled: bool,
    allow_lan: bool,
) -> Result<IosKillSwitch, IosVpnError> {
    let mut request = HostRequest::new("setKillSwitch");
    request.enabled = Some(enabled);
    request.allow_lan = Some(allow_lan);
    decode(dispatch(transport, &request)?)
}

pub(crate) fn set_kill_switch(enabled: bool, allow_lan: bool) -> Result<IosKillSwitch, IosVpnError> {
    set_kill_switch_with(&PlatformTransport, enabled, allow_lan)
}

/// Stop the tunnel: with `includeAllNetworks` the system blocks while a
/// failed tunnel stays configured, so 恢复网络 / switching off stops it (R5).
pub(crate) fn stop_tunnel() -> Result<(), IosVpnError> {
    disconnect_tunnel(&PlatformTransport)
}

#[tauri::command]
pub async fn ios_vpn_active_version() -> Result<Option<String>, IosVpnError> {
    run(|| {
        let value = dispatch(&PlatformTransport, &HostRequest::new("activeVersion"))?;
        Ok(value.as_str().map(str::to_string))
    })
    .await
}

#[tauri::command]
pub async fn ios_vpn_selected() -> Result<IosSelected, IosVpnError> {
    run(|| decode(dispatch(&PlatformTransport, &HostRequest::new("selected"))?)).await
}

#[tauri::command]
pub async fn ios_vpn_prepare(
    version: String,
    staged_dir: String,
    engine: Option<String>,
) -> Result<IosPrepareResult, IosVpnError> {
    run(move || prepare_staged(&version, &staged_dir, engine.as_deref(), false)).await
}

pub(crate) fn prepare_staged(version: &str, directory: &str, engine: Option<&str>, identify_by_contents: bool) -> Result<IosPrepareResult, IosVpnError> {
    prepare_with_transport(&PlatformTransport, version, directory, engine, identify_by_contents)
}

fn prepare_with_transport(transport: &impl HostTransport, version: &str, directory: &str, engine: Option<&str>, identify_by_contents: bool) -> Result<IosPrepareResult, IosVpnError> {
    let mut request = HostRequest::new("prepare").version(version).staged_dir(directory);
    if let Some(engine) = engine {
        request = request.engine(engine);
    }
    request.identify_by_contents = identify_by_contents.then_some(true);
    decode(dispatch(transport, &request)?)
}

#[tauri::command]
pub async fn ios_vpn_select(engine: String) -> Result<IosSelected, IosVpnError> {
    run(move || {
        decode(dispatch(
            &PlatformTransport,
            &HostRequest::new("select").engine(&engine),
        )?)
    })
    .await
}

#[tauri::command]
pub async fn ios_vpn_connect(engine: String, version: String) -> Result<(), IosVpnError> {
    run(move || {
        dispatch(
            &PlatformTransport,
            &HostRequest::new("connect").engine(&engine).version(&version),
        )?;
        Ok(())
    })
    .await
}

fn disconnect_with<T: HostTransport>(
    transport: &T,
    cancel_node_test: impl FnOnce(),
    checkpoint: impl FnOnce(),
) -> Result<(), IosVpnError> {
    cancel_node_test();
    checkpoint();
    dispatch(transport, &HostRequest::new("disconnect"))?;
    Ok(())
}

#[tauri::command]
pub async fn ios_vpn_disconnect(app: tauri::AppHandle) -> Result<(), IosVpnError> {
    run(move || {
        disconnect_with(
            &PlatformTransport,
            || {
                crate::cancel_active_node_test(&app);
            },
            || {
                crate::with_profile(&app, |session| {
                    crate::checkpoint_traffic_history(&app, session);
                    // A user stop is never a Kill Switch block (R5).
                    session.book.note_packet_user_disconnect();
                });
            },
        )
    })
    .await
}

#[tauri::command]
pub async fn ios_vpn_status(engine: String) -> Result<Option<IosStatus>, IosVpnError> {
    run(move || status(&PlatformTransport, &engine)).await
}

/// Shared by the command and the tests: an absent status reply is `Ok(None)`,
/// a present one carries the same `stats` object the extension sent.
fn status<T: HostTransport>(
    transport: &T,
    engine: &str,
) -> Result<Option<IosStatus>, IosVpnError> {
    let value = dispatch(transport, &HostRequest::new("status").engine(engine))?;
    if value.is_null() {
        return Ok(None);
    }
    decode(value).map(Some)
}

#[tauri::command]
pub async fn ios_vpn_reload(engine: String) -> Result<(), IosVpnError> {
    run(move || {
        dispatch(
            &PlatformTransport,
            &HostRequest::new("reload").engine(&engine),
        )?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn ios_vpn_prune(keeping: Vec<String>) -> Result<(), IosVpnError> {
    run(move || {
        dispatch(
            &PlatformTransport,
            &HostRequest::new("prune").keeping(keeping),
        )?;
        Ok(())
    })
    .await
}

/// Explicit iOS capability boundary for Wi-Fi scene rules (R11).
/// The ad-hoc signed iOS IPA intentionally omits `wifi-info` and CoreLocation
/// entitlements so users can re-sign with Network Extensions + App Groups
/// profiles; iOS therefore relies solely on native `NEOnDemandRule` Wi-Fi SSID
/// disconnect/reconnect triggers and does not read SSIDs in-app to switch
/// profiles, modes, or proxy group nodes.
#[allow(dead_code)]
pub const IOS_SCENE_CAPABILITY_NOTE: &str =
    "iOS 版为免去定位与 Wi-Fi 额外签名权限（便于仅用 Network Extensions + App Groups 重签），仅通过系统原生 NEOnDemandRule 支持按指定 Wi-Fi SSID 自动断开或离开后重连，不支持在应用内按网络条件自动切换订阅配置、出站模式或代理组节点。";

/// Derives the ordered, deduplicated SSID list eligible for iOS native
/// `NEOnDemandRule` background disconnect/bypass from `WifiSceneSettings` (R11).
#[allow(dead_code)]
pub fn ios_on_demand_ssids(settings: &crate::shell::WifiSceneSettings) -> Vec<String> {
    let normalized = settings.clone().normalized();
    if !normalized.enabled {
        return Vec::new();
    }
    let mut ssids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for rule in &normalized.rules {
        if !rule.enabled || rule.condition != crate::shell::SceneConditionKind::WifiSsid {
            continue;
        }
        let background_eligible =
            rule.actions.disconnect || rule.actions.mode.as_deref() == Some("direct");
        if !background_eligible {
            continue;
        }
        for ssid in &rule.ssids {
            if seen.insert(ssid.clone()) {
                ssids.push(ssid.clone());
            }
        }
    }
    ssids
}

#[allow(dead_code)]
pub(crate) fn sync_scene_on_demand_with(
    transport: &impl HostTransport,
    settings: &crate::shell::WifiSceneSettings,
    engine: Option<&str>,
) -> Result<IosOnDemandResult, IosVpnError> {
    let ssids = ios_on_demand_ssids(settings);
    let enabled = settings.enabled && !ssids.is_empty();
    set_on_demand_with(transport, enabled, ssids, engine)
}

#[allow(dead_code)]
pub(crate) fn set_on_demand_with(
    transport: &impl HostTransport,
    enabled: bool,
    trusted_ssids: Vec<String>,
    engine: Option<&str>,
) -> Result<IosOnDemandResult, IosVpnError> {
    let mut request = HostRequest::new("setOnDemand");
    request.enabled = Some(enabled);
    request.trusted_ssids = Some(trusted_ssids);
    if let Some(engine) = engine.filter(|value| !value.trim().is_empty()) {
        request = request.engine(engine);
    }
    decode(dispatch(transport, &request)?)
}

#[allow(dead_code)]
pub(crate) fn set_on_demand(
    enabled: bool,
    trusted_ssids: Vec<String>,
    engine: Option<&str>,
) -> Result<IosOnDemandResult, IosVpnError> {
    set_on_demand_with(&PlatformTransport, enabled, trusted_ssids, engine)
}

#[allow(dead_code)]
pub(crate) fn secret_get_with(
    transport: &impl HostTransport,
    service: &str,
    account: &str,
) -> Result<Option<String>, IosVpnError> {
    let mut request = HostRequest::new("secretGet");
    if !service.trim().is_empty() {
        request.service = Some(service.trim().to_string());
    }
    request.account = Some(account.trim().to_string());
    let result: IosSecretGetResult = decode(dispatch(transport, &request)?)?;
    Ok(if result.found { result.value } else { None })
}

#[allow(dead_code)]
pub(crate) fn secret_get(service: &str, account: &str) -> Result<Option<String>, IosVpnError> {
    secret_get_with(&PlatformTransport, service, account)
}

#[allow(dead_code)]
pub(crate) fn secret_set_with(
    transport: &impl HostTransport,
    service: &str,
    account: &str,
    value: &str,
) -> Result<(), IosVpnError> {
    let mut request = HostRequest::new("secretSet");
    if !service.trim().is_empty() {
        request.service = Some(service.trim().to_string());
    }
    request.account = Some(account.trim().to_string());
    request.value = Some(value.to_string());
    dispatch(transport, &request)?;
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn secret_set(service: &str, account: &str, value: &str) -> Result<(), IosVpnError> {
    secret_set_with(&PlatformTransport, service, account, value)
}

#[allow(dead_code)]
pub(crate) fn secret_delete_with(
    transport: &impl HostTransport,
    service: &str,
    account: &str,
) -> Result<bool, IosVpnError> {
    let mut request = HostRequest::new("secretDelete");
    if !service.trim().is_empty() {
        request.service = Some(service.trim().to_string());
    }
    request.account = Some(account.trim().to_string());
    let result: IosSecretDeleteResult = decode(dispatch(transport, &request)?)?;
    Ok(result.deleted)
}

#[allow(dead_code)]
pub(crate) fn secret_delete(service: &str, account: &str) -> Result<bool, IosVpnError> {
    secret_delete_with(&PlatformTransport, service, account)
}

#[allow(dead_code)]
pub(crate) fn build_shortcuts_index(
    snapshot: &crate::profile::ProfileSnapshot,
    now_ms: u64,
) -> ShortcutsIndex {
    let mut profiles: Vec<ShortcutsProfileEntry> = snapshot
        .profiles
        .iter()
        .map(|entry| ShortcutsProfileEntry {
            id: entry.id.clone(),
            name: entry.name.clone(),
            active: Some(snapshot.active_id.as_deref() == Some(entry.id.as_str())),
        })
        .collect();
    if snapshot.custom_profile_active
        || snapshot.custom_nodes.nodes.iter().any(|node| node.enabled)
    {
        if !profiles.iter().any(|entry| entry.id == "__custom__") {
            profiles.push(ShortcutsProfileEntry {
                id: "__custom__".to_string(),
                name: match crate::i18n::locale() {
                    crate::i18n::Locale::En => "Custom Nodes".to_string(),
                    crate::i18n::Locale::ZhCn => "自建节点".to_string(),
                },
                active: Some(snapshot.custom_profile_active),
            });
        }
    }
    let groups: Vec<ShortcutsGroupEntry> = snapshot
        .node_catalog
        .iter()
        .filter(|group| !group.hidden && (group.kind == "manual" || group.pinnable) && !group.nodes.is_empty())
        .map(|group| ShortcutsGroupEntry {
            name: group.name.clone(),
            kind: Some(group.kind.clone()),
            current: (!group.now.trim().is_empty()).then(|| group.now.clone()),
            nodes: group.nodes.iter().map(|node| node.name.clone()).collect(),
        })
        .collect();
    ShortcutsIndex {
        mode: snapshot.mode.clone(),
        active_profile_id: snapshot.active_id.clone(),
        profiles,
        groups,
        updated_at_ms: Some(now_ms),
    }
}

#[allow(dead_code)]
pub(crate) fn update_shortcuts_index_with(
    transport: &impl HostTransport,
    index: ShortcutsIndex,
) -> Result<IosShortcutsIndexSummary, IosVpnError> {
    let mut request = HostRequest::new("updateShortcutsIndex");
    request.index = Some(index);
    decode(dispatch(transport, &request)?)
}

#[allow(dead_code)]
pub(crate) fn update_shortcuts_index(
    index: ShortcutsIndex,
) -> Result<IosShortcutsIndexSummary, IosVpnError> {
    update_shortcuts_index_with(&PlatformTransport, index)
}

/// `today` is `None` when this process has no access to the traffic history and
/// `Some(None)` when recording is off.
#[allow(dead_code)]
pub(crate) fn build_widget_state(
    snapshot: &crate::profile::ProfileSnapshot,
    today: Option<Option<WidgetUsage>>,
    now_ms: u64,
) -> WidgetState {
    let active = snapshot
        .profiles
        .iter()
        .find(|entry| snapshot.active_id.as_deref() == Some(entry.id.as_str()));
    let quota = active
        .map(|entry| WidgetQuota { used: entry.used, total: entry.total, expire: entry.expire })
        .filter(|quota| quota.total.is_some() || quota.expire.is_some());
    WidgetState {
        profile: active.map(|entry| entry.name.clone()),
        custom_profile: snapshot.custom_profile_active,
        mode: snapshot.outbound_mode().map(str::to_string),
        node: snapshot.exit_node(),
        today_known: today.is_some(),
        today: today.flatten(),
        quota,
        updated_at_ms: now_ms,
    }
}

/// Traffic alone rewrites the widget file at most this often. The system limits
/// how often a widget may refresh, and every write asks for one.
#[allow(dead_code)]
pub(crate) const WIDGET_USAGE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);

/// Decides which widget states are worth writing: a changed name, node, mode or
/// allowance at once, growing traffic every [`WIDGET_USAGE_INTERVAL`], and an
/// unchanged state never.
#[allow(dead_code)]
#[derive(Default)]
pub(crate) struct WidgetPublisher {
    last: Option<(String, WidgetState, std::time::Instant)>,
}

#[allow(dead_code)]
impl WidgetPublisher {
    pub(crate) const fn new() -> Self {
        Self { last: None }
    }

    /// Whether the interval for traffic-only updates has passed, checked before
    /// a snapshot is built for one.
    pub(crate) fn usage_due(&self, now: std::time::Instant) -> bool {
        self.last
            .as_ref()
            .is_none_or(|(_, _, at)| now.saturating_duration_since(*at) >= WIDGET_USAGE_INTERVAL)
    }

    fn accepts(&self, engine: &str, next: &WidgetState, now: std::time::Instant) -> bool {
        let Some((last_engine, last, _)) = &self.last else { return true };
        let without_usage = |state: &WidgetState| WidgetState {
            today: None,
            today_known: false,
            updated_at_ms: 0,
            ..state.clone()
        };
        if last_engine != engine || without_usage(last) != without_usage(next) {
            return true;
        }
        if !next.today_known || (last.today_known && last.today == next.today) {
            return false;
        }
        match (&last.today, &next.today) {
            // A new day or cleared history must not wait behind the old number.
            (Some(old), Some(new)) if old.date == new.date && new.bytes >= old.bytes => self.usage_due(now),
            _ => true,
        }
    }

    /// Returns whether the state was handed to the host. A failed write is not
    /// remembered, so the next change tries again.
    pub(crate) fn publish_with(
        &mut self,
        transport: &impl HostTransport,
        engine: &str,
        state: WidgetState,
        now: std::time::Instant,
    ) -> Result<bool, IosVpnError> {
        if !self.accepts(engine, &state, now) {
            return Ok(false);
        }
        let mut request = HostRequest::new("updateWidgetState").engine(engine);
        request.state = Some(state.clone());
        dispatch(transport, &request)?;
        self.last = Some((engine.to_string(), state, now));
        Ok(true)
    }
}

#[allow(dead_code)]
static WIDGET_PUBLISHER: std::sync::Mutex<WidgetPublisher> = std::sync::Mutex::new(WidgetPublisher::new());

#[allow(dead_code)]
fn widget_publisher() -> std::sync::MutexGuard<'static, WidgetPublisher> {
    WIDGET_PUBLISHER.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[allow(dead_code)]
pub(crate) fn publish_widget_state(engine: &str, state: WidgetState) -> Result<bool, IosVpnError> {
    widget_publisher().publish_with(&PlatformTransport, engine, state, std::time::Instant::now())
}

#[allow(dead_code)]
pub(crate) fn widget_usage_due() -> bool {
    widget_publisher().usage_due(std::time::Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Mock {
        reply: String,
        seen: RefCell<Vec<String>>,
    }

    impl Mock {
        fn new(reply: &str) -> Self {
            Self {
                reply: reply.to_string(),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl HostTransport for Mock {
        fn request(&self, payload: &str) -> Result<String, IosVpnError> {
            self.seen.borrow_mut().push(payload.to_string());
            Ok(self.reply.clone())
        }
    }

    #[test]
    fn mac_packet_tunnel_requires_an_embedded_extension_and_never_falls_back_for_a_missing_bridge() {
        let root = std::env::temp_dir().join(format!("billow-channel-{}", std::process::id()));
        let contents = root.join("Contents");
        let executable = contents.join("MacOS/Billow");
        assert_eq!(embedded_mac_bridge(&executable), None);
        std::fs::create_dir_all(contents.join("PlugIns/BillowRust.appex")).unwrap();
        assert_eq!(embedded_mac_bridge(&executable), Some(contents.join("Frameworks/libBillowVPN.dylib")));
        assert_eq!(embedded_mac_bridge(&contents.join("Resources/Billow")), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mac_packet_tunnel_switches_resource_directories_and_confirms_the_provider_version() {
        use serde_json::json;

        struct SwitchHost {
            live: RefCell<Option<String>>,
            active: RefCell<Option<String>>,
            fail: Option<&'static str>,
            fail_recovery: bool,
            commands: RefCell<Vec<HostRequest>>,
        }
        impl HostTransport for SwitchHost {
            fn request(&self, payload: &str) -> Result<String, IosVpnError> {
                let request: HostRequest = serde_json::from_str(payload).unwrap();
                self.commands.borrow_mut().push(request.clone());
                let version = request.version.as_deref();
                let fails = self.fail == Some(request.command.as_str());
                let data = match request.command.as_str() {
                    "prepare" => {
                        assert_eq!(version, Some("profile"));
                        assert_eq!(request.make_active, Some(false));
                        if fails { return Err(IosVpnError::host("prepare failed")); }
                        if let Some(running) = request.prepared_from.as_deref() {
                            assert_eq!(self.live.borrow().as_deref(), Some(running));
                            assert_eq!(request.started_at_ms, Some(1234));
                            self.active.replace(Some("new".into()));
                        }
                        json!({"version":"new","engines":["rust"],"files":1})
                    }
                    "activeVersion" => {
                        assert_eq!(request.prepared_from.as_deref(), self.live.borrow().as_deref());
                        json!(self.active.borrow().as_deref())
                    }
                    "disconnect" => { self.live.replace(None); Value::Null }
                    "connect" => {
                        self.live.replace(request.version);
                        if fails && self.live.borrow().as_deref() == Some("new") {
                            return Err(IosVpnError::host("connect failed"));
                        }
                        if self.fail_recovery && self.live.borrow().as_deref() == Some("saved") {
                            return Err(IosVpnError::host("recovery version failed"));
                        }
                        Value::Null
                    }
                    "activate" => {
                        assert_eq!(self.live.borrow().as_deref(), version);
                        if fails && version == Some("new") { return Err(IosVpnError::host("confirmation failed")); }
                        self.active.replace(request.version);
                        Value::Null
                    }
                    _ => Value::Null,
                };
                Ok(json!({"ok":true,"data":data}).to_string())
            }
        }

        for (live, force, fail, commands) in [
            (None, false, None, vec!["prepare", "connect", "activate", "prune"]),
            (Some("old"), false, None, vec!["prepare", "activeVersion", "disconnect", "connect", "activate", "prune"]),
            (Some("new"), false, None, vec!["prepare", "reload", "activate", "prune"]),
            (Some("new"), true, None, vec!["prepare", "activeVersion", "disconnect", "connect", "activate", "prune"]),
            (Some("old"), false, Some("prepare"), vec!["prepare"]),
            (Some("old"), false, Some("connect"), vec!["prepare", "activeVersion", "disconnect", "connect", "disconnect", "connect", "activate"]),
            (Some("old"), false, Some("activate"), vec!["prepare", "activeVersion", "disconnect", "connect", "activate", "disconnect", "connect", "activate"]),
        ] {
            let host = SwitchHost {
                live: RefCell::new(live.map(str::to_owned)),
                active: RefCell::new(live.map(str::to_owned)),
                fail,
                fail_recovery: false,
                commands: RefCell::default(),
            };
            let result = apply_rust_tunnel(&host, "profile", "/stage", live, force);
            assert_eq!(result.is_err(), fail.is_some(), "{result:?}");
            assert_eq!(host.commands.borrow().iter().map(|r| r.command.as_str()).collect::<Vec<_>>(), commands);
            let expected = if fail.is_some() { live } else { Some("new") };
            assert_eq!(host.live.borrow().as_deref(), expected);
            assert_eq!(host.active.borrow().as_deref(), expected);
        }

        for fail_recovery in [false, true] {
            let host = SwitchHost {
                live: RefCell::new(Some("old".into())),
                active: RefCell::new(Some("saved".into())),
                fail: Some("connect"),
                fail_recovery,
                commands: RefCell::default(),
            };
            let error = apply_rust_tunnel(&host, "profile", "/stage", Some("old"), false).unwrap_err();
            let expected = if fail_recovery { "old" } else { "saved" };
            assert_eq!(host.live.borrow().as_deref(), Some(expected));
            assert_eq!(host.active.borrow().as_deref(), Some(expected));
            assert_eq!(error.message.contains("earlier resource version"), fail_recovery);
        }

        let host = SwitchHost {
            live: RefCell::new(Some("old".into())), active: RefCell::new(Some("old".into())),
            fail: None, fail_recovery: false, commands: RefCell::default(),
        };
        prepare_rust_inbound_resources(&host, "profile", "/stage", "old", Some(1234)).unwrap();
        assert_eq!(host.commands.borrow().iter().map(|r| r.command.as_str()).collect::<Vec<_>>(), ["prepare"]);
        assert_eq!(host.live.borrow().as_deref(), Some("old"));
        assert_eq!(host.active.borrow().as_deref(), Some("new"));
    }

    #[test]
    fn ios_native_auto_connect_stages_and_selects_the_persisted_extension() {
        struct LaunchHost { engine: &'static str, connected: bool, commands: RefCell<Vec<HostRequest>> }
        impl HostTransport for LaunchHost {
            fn request(&self, payload: &str) -> Result<String, IosVpnError> {
                let request: HostRequest = serde_json::from_str(payload).unwrap();
                let data = match request.command.as_str() {
                    "selected" => serde_json::json!({"selected":self.engine}),
                    "engines" => serde_json::json!([{"engine":self.engine,"installed":true,"connected":self.connected}]),
                    "prepare" => {
                        let version = if self.engine == "rust" { "rust-asset-version" } else { "v3" };
                        serde_json::json!({"version":version,"engines":[self.engine],"files":1})
                    }
                    _ => serde_json::Value::Null,
                };
                self.commands.borrow_mut().push(request);
                Ok(serde_json::json!({"ok": true, "data": data}).to_string())
            }
        }
        for (engine, connected, prepared_version) in [
            ("mihomo", false, "v3"), ("rust", false, "rust-asset-version"), ("rust", true, "rust-asset-version"),
        ] {
            let host = LaunchHost { engine, connected, commands: RefCell::default() };
            launch_ios_tunnel(&host, |selected| {
                assert_eq!(selected, engine);
                Ok(("v3".into(), tempfile::tempdir().unwrap()))
            }).unwrap();
            let seen = host.commands.into_inner();
            let commands = seen.iter().map(|r| r.command.as_str()).collect::<Vec<_>>();
            if connected {
                assert_eq!(commands, ["selected", "engines"]);
            } else {
                assert_eq!(commands, ["selected", "engines", "prepare", "select", "connect"]);
                assert!(seen[2..].iter().all(|r| r.engine.as_deref() == Some(engine)));
                assert_eq!(seen[2].identify_by_contents, (engine == "rust").then_some(true));
                assert_eq!(seen[4].version.as_deref(), Some(prepared_version));
            }
        }
    }

    #[test]
    fn engines_decode_the_host_rows() {
        let mock = Mock::new(
            r#"{"ok":true,"data":[{"engine":"rust","installed":true,"connected":false,
                "version":"v1","engineVersion":"billow-rust 0.1.0","lastError":null}]}"#,
        );
        let value = dispatch(&mock, &HostRequest::new("engines")).unwrap();
        let rows: Vec<IosEngineState> = decode(value).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].engine, "rust");
        assert!(rows[0].installed);
        assert!(!rows[0].connected);
        assert_eq!(rows[0].engine_version.as_deref(), Some("billow-rust 0.1.0"));
        assert_eq!(rows[0].last_error, None);
    }

    #[test]
    fn host_errors_keep_the_stable_code_and_domain() {
        let mock = Mock::new(
            r#"{"ok":false,"error":{"code":4,"message":"libapp.a not linked",
                "domain":"app.billow.client.vpn"}}"#,
        );
        let error = dispatch(&mock, &HostRequest::new("connect")).unwrap_err();
        assert_eq!(error.code, 4);
        assert_eq!(error.message, "libapp.a not linked");
        assert_eq!(error.domain, "app.billow.client.vpn");
    }

    #[test]
    fn malformed_host_replies_are_named() {
        let mock = Mock::new("not json");
        let error = dispatch(&mock, &HostRequest::new("status")).unwrap_err();
        assert_eq!(error.code, CODE_BAD_RESPONSE);
        assert!(error.message.contains("invalid JSON"));
    }

    #[test]
    fn request_payload_uses_the_host_field_names() {
        let mock = Mock::new(r#"{"ok":true,"data":{}}"#);
        let request = HostRequest::new("prepare")
            .version("v1")
            .staged_dir("/tmp/stage")
            .engine("rust");
        dispatch(&mock, &request).unwrap();
        let seen = mock.seen.borrow();
        let sent: Value = serde_json::from_str(&seen[0]).unwrap();
        assert_eq!(sent["command"], "prepare");
        assert_eq!(sent["stagedDir"], "/tmp/stage");
        assert_eq!(sent["engine"], "rust");
        assert!(sent.get("keeping").is_none());
    }

    #[test]
    fn connect_payload_carries_engine_and_version() {
        let mock = Mock::new(r#"{"ok":true,"data":{}}"#);
        dispatch(
            &mock,
            &HostRequest::new("connect").engine("rust").version("v7"),
        )
        .unwrap();
        let seen = mock.seen.borrow();
        let sent: Value = serde_json::from_str(&seen[0]).unwrap();
        assert_eq!(sent["command"], "connect");
        assert_eq!(sent["engine"], "rust");
        assert_eq!(sent["version"], "v7");
    }

    #[test]
    fn null_status_is_not_an_error() {
        let mock = Mock::new(r#"{"ok":true,"data":null}"#);
        let value = dispatch(
            &mock,
            &HostRequest::new("status").engine("rust"),
        )
        .unwrap();
        assert!(value.is_null());
    }

    #[test]
    fn status_reply_carries_the_rust_stats_for_the_r4_entry() {
        let mock = Mock::new(
            r#"{"ok":true,"data":{
                "extensionId":"app.billow.client.rust","engine":"rust",
                "embeddedVersion":"billow-rust 0.1.0","running":true,
                "version":"v7","loopbackPort":null,"loopbackListen":null,
                "lastError":null,"errorCode":null,
                "startedAt":"2026-11-24T00:00:00Z",
                "stats":{"running":true,"version":"billow-rust 0.1.0",
                    "generation":3,"reloads":2,"peakRssBytes":28491776,
                    "footprintBytes":22000000,"peakFootprintBytes":25000000,
                    "tcpFlows":8,"tcpOpened":12,"tcpClosed":4,
                    "queuedPackets":0,"queueHigh":7,
                    "udpFlows":2,"dnsQueries":5}
            }}"#,
        );
        let status = status(&mock, "rust").unwrap().expect("status");
        assert!(status.running);
        assert_eq!(status.version.as_deref(), Some("v7"));
        let stats = status.stats.expect("stats passthrough");
        assert_eq!(stats.generation, Some(3));
        assert_eq!(stats.reloads, Some(2));
        assert_eq!(stats.peak_rss_bytes, Some(28_491_776));
        assert_eq!(stats.footprint_bytes, Some(22_000_000));
        assert_eq!(stats.peak_footprint_bytes, Some(25_000_000));
        assert_eq!(stats.tcp_flows, Some(8));
        assert_eq!(stats.tcp_opened, Some(12));
        assert_eq!(stats.queued_packets, Some(0));
        assert_eq!(stats.queue_high, Some(7));
        assert_eq!(stats.dns_queries, Some(5));
    }

    #[test]
    fn status_reply_without_stats_stays_compatible() {
        let mock = Mock::new(
            r#"{"ok":true,"data":{
                "extensionId":"app.billow.client.mihomo","engine":"mihomo",
                "embeddedVersion":"v1.19.34","running":true,"version":"v1",
                "loopbackPort":1234,"loopbackListen":"127.0.0.1:1234",
                "lastError":null,"errorCode":null,"startedAt":null
            }}"#,
        );
        let status = status(&mock, "mihomo").unwrap().expect("status");
        assert_eq!(status.loopback_port, Some(1234));
        assert_eq!(status.stats, None);
    }

    #[test]
    fn stats_keys_unknown_to_this_build_do_not_break_decoding() {
        let mock = Mock::new(
            r#"{"ok":true,"data":{
                "extensionId":"app.billow.client.rust","engine":"rust",
                "embeddedVersion":null,"running":false,"version":null,
                "loopbackPort":null,"loopbackListen":null,"lastError":null,
                "errorCode":null,"startedAt":null,
                "stats":{"generation":1,"futureCounter":99}
            }}"#,
        );
        let status = status(&mock, "rust").unwrap().expect("status");
        assert_eq!(status.stats.unwrap().generation, Some(1));
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn non_ios_platform_reports_not_ios() {
        let error = PlatformTransport
            .request(r#"{"command":"engines"}"#)
            .unwrap_err();
        assert_eq!(error.code, CODE_NOT_IOS);
    }

    #[test]
    fn ios_vpn_disconnect_cancels_active_node_test_before_dispatching() {
        use std::sync::atomic::Ordering;

        let dir = tempfile::tempdir().unwrap();
        let store = crate::ProfileStore::new(crate::ProfileSession {
            book: crate::profile::ProfileBook::open(dir.path()),
            runtime: crate::profile::ProcessRuntime::new(dir.path()),
            proxy: crate::takeover::host_proxy(),
            tun: crate::takeover::host_tun(),
            vpn: crate::takeover::host_vpn(),
        });
        let (_run_id, cancel) = store.begin_node_test();
        assert!(!cancel.load(Ordering::Acquire));

        struct OrderedTransport<'a> {
            steps: &'a RefCell<Vec<&'static str>>,
            cancel: &'a std::sync::atomic::AtomicBool,
            fail: bool,
        }
        impl HostTransport for OrderedTransport<'_> {
            fn request(&self, payload: &str) -> Result<String, IosVpnError> {
                let req: HostRequest = serde_json::from_str(payload).unwrap();
                assert_eq!(req.command, "disconnect");
                assert!(
                    self.cancel.load(Ordering::Acquire),
                    "active node test must be cancelled before disconnect is dispatched"
                );
                self.steps.borrow_mut().push("disconnect");
                if self.fail {
                    Err(IosVpnError::host("bridge failure"))
                } else {
                    Ok(r#"{"ok":true,"data":null}"#.to_string())
                }
            }
        }

        let steps = RefCell::new(Vec::new());
        let transport = OrderedTransport {
            steps: &steps,
            cancel: cancel.as_ref(),
            fail: false,
        };
        disconnect_with(
            &transport,
            || {
                assert!(store.cancel_node_test());
                steps.borrow_mut().push("cancel");
            },
            || {
                assert!(cancel.load(Ordering::Acquire));
                steps.borrow_mut().push("checkpoint");
            },
        )
        .unwrap();
        assert_eq!(*steps.borrow(), ["cancel", "checkpoint", "disconnect"]);
        assert!(cancel.load(Ordering::Acquire));
        assert!(!store.cancel_node_test());

        // Even when the host bridge fails to disconnect, cancellation already took effect.
        let (_run_id2, cancel2) = store.begin_node_test();
        let fail_steps = RefCell::new(Vec::new());
        let fail_transport = OrderedTransport {
            steps: &fail_steps,
            cancel: cancel2.as_ref(),
            fail: true,
        };
        assert!(disconnect_with(
            &fail_transport,
            || {
                store.cancel_node_test();
                fail_steps.borrow_mut().push("cancel");
            },
            || fail_steps.borrow_mut().push("checkpoint"),
        )
        .is_err());
        assert_eq!(*fail_steps.borrow(), ["cancel", "checkpoint", "disconnect"]);
        assert!(cancel2.load(Ordering::Acquire));
    }

    #[test]
    fn on_demand_secret_and_shortcuts_index_requests_match_swift_bridge_contract() {
        let on_demand_mock = Mock::new(r#"{"ok":true,"data":{"enabled":true,"trustedSsids":["Home","Office"]}}"#);
        let applied = set_on_demand_with(
            &on_demand_mock,
            true,
            vec!["Home".into(), "Office".into()],
            Some("rust"),
        )
        .unwrap();
        assert!(applied.enabled);
        assert_eq!(applied.trusted_ssids, vec!["Home", "Office"]);
        let sent: serde_json::Value = serde_json::from_str(&on_demand_mock.seen.borrow()[0]).unwrap();
        assert_eq!(sent["command"], "setOnDemand");
        assert_eq!(sent["enabled"], true);
        assert_eq!(sent["trustedSsids"], serde_json::json!(["Home", "Office"]));
        assert_eq!(sent["engine"], "rust");

        let get_mock = Mock::new(r#"{"ok":true,"data":{"found":true,"value":"s3cr3t"}}"#);
        assert_eq!(
            secret_get_with(&get_mock, "app.billow.client", "webdav-sync-passphrase").unwrap(),
            Some("s3cr3t".to_string())
        );
        let sent_get: serde_json::Value = serde_json::from_str(&get_mock.seen.borrow()[0]).unwrap();
        assert_eq!(sent_get["command"], "secretGet");
        assert_eq!(sent_get["service"], "app.billow.client");
        assert_eq!(sent_get["account"], "webdav-sync-passphrase");

        let set_mock = Mock::new(r#"{"ok":true,"data":{"stored":true}}"#);
        secret_set_with(&set_mock, "app.billow.client", "webdav-sync-passphrase", "pw").unwrap();
        let sent_set: serde_json::Value = serde_json::from_str(&set_mock.seen.borrow()[0]).unwrap();
        assert_eq!(sent_set["command"], "secretSet");
        assert_eq!(sent_set["value"], "pw");

        let del_mock = Mock::new(r#"{"ok":true,"data":{"deleted":true}}"#);
        assert!(secret_delete_with(&del_mock, "app.billow.client", "webdav-sync-passphrase").unwrap());

        let idx_mock = Mock::new(r#"{"ok":true,"data":{"profiles":1,"groups":1}}"#);
        let summary = update_shortcuts_index_with(
            &idx_mock,
            ShortcutsIndex {
                mode: Some("rule".into()),
                active_profile_id: Some("p1".into()),
                profiles: vec![ShortcutsProfileEntry {
                    id: "p1".into(),
                    name: "Main".into(),
                    active: Some(true),
                }],
                groups: vec![ShortcutsGroupEntry {
                    name: "Proxy".into(),
                    kind: Some("manual".into()),
                    current: Some("HK-01".into()),
                    nodes: vec!["HK-01".into(), "JP-01".into()],
                }],
                updated_at_ms: Some(12345),
            },
        )
        .unwrap();
        assert_eq!(summary.profiles, 1);
        assert_eq!(summary.groups, 1);
        let sent_idx: serde_json::Value = serde_json::from_str(&idx_mock.seen.borrow()[0]).unwrap();
        assert_eq!(sent_idx["command"], "updateShortcutsIndex");
        assert_eq!(sent_idx["index"]["activeProfileId"], "p1");
        assert_eq!(sent_idx["index"]["groups"][0]["name"], "Proxy");
    }

    #[test]
    fn intent_request_and_response_round_trip_matches_swift_app_intents() {
        let set_mode: IosIntentRequest =
            serde_json::from_str(r#"{"action":"setMode","mode":"direct"}"#).unwrap();
        assert_eq!(set_mode, IosIntentRequest::SetMode { mode: "direct".into() });

        let switch_profile: IosIntentRequest = serde_json::from_str(
            r#"{"action":"switchProfile","profileId":"p2","profileName":"Work"}"#,
        )
        .unwrap();
        assert_eq!(
            switch_profile,
            IosIntentRequest::SwitchProfile {
                profile_id: "p2".into(),
                profile_name: Some("Work".into()),
            }
        );

        let select_node: IosIntentRequest =
            serde_json::from_str(r#"{"action":"selectNode","group":"Proxy","node":"HK-01"}"#)
                .unwrap();
        assert_eq!(
            select_node,
            IosIntentRequest::SelectNode {
                group: "Proxy".into(),
                node: "HK-01".into(),
            }
        );

        let reply = IosIntentResponse::ok(IosIntentPayload {
            outcome: Some(IosIntentOutcome::ProfileSwitched { profile: "Work".into() }),
            needs_reload: Some(true),
            needs_reconnect: Some(false),
            version: Some("v2".into()),
        })
        .to_json();
        let parsed: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["data"]["needsReload"], true);
        assert_eq!(parsed["data"]["needsReconnect"], false);
        assert_eq!(parsed["data"]["version"], "v2");
        assert_eq!(
            parsed["data"]["outcome"],
            serde_json::json!({ "kind": "profileSwitched", "profile": "Work" })
        );
        let outcome = |value: IosIntentOutcome| serde_json::to_value(value).unwrap();
        assert_eq!(
            outcome(IosIntentOutcome::ModeSet { mode: "rule".into() }),
            serde_json::json!({ "kind": "modeSet", "mode": "rule" })
        );
        assert_eq!(
            outcome(IosIntentOutcome::NodeSelected { group: "Proxy".into(), node: "HK-01".into() }),
            serde_json::json!({ "kind": "nodeSelected", "group": "Proxy", "node": "HK-01" })
        );

        let refused: serde_json::Value = serde_json::from_str(
            &IosIntentResponse::refuse(2, IosIntentReason::ProfileNotFound, "x").to_json(),
        )
        .unwrap();
        assert_eq!(refused["error"]["reason"], "profileNotFound");
        let plain: serde_json::Value =
            serde_json::from_str(&IosIntentResponse::err(0, "x").to_json()).unwrap();
        assert!(plain["error"].get("reason").is_none());
    }

    fn widget_state(node: &str, usage: Option<(&str, u64)>) -> WidgetState {
        WidgetState {
            profile: Some("Main".into()),
            mode: Some("rule".into()),
            node: Some(node.into()),
            today: usage.map(|(date, bytes)| WidgetUsage { date: date.into(), bytes }),
            today_known: true,
            updated_at_ms: 1,
            ..WidgetState::default()
        }
    }

    #[test]
    fn widget_state_is_written_at_once_for_choices_and_throttled_for_traffic() {
        use std::time::{Duration, Instant};
        let host = Mock::new(r#"{"ok":true,"data":{}}"#);
        let mut publisher = WidgetPublisher::new();
        let start = Instant::now();
        let day = "2026-12-31";
        assert!(publisher.usage_due(start));
        let mut publish = |state: WidgetState, after: u64| {
            publisher.publish_with(&host, "rust", state, start + Duration::from_secs(after)).unwrap()
        };
        assert!(publish(widget_state("HK", Some((day, 10))), 0));
        // The same content is not written again, whatever its timestamp says.
        assert!(!publish(WidgetState { updated_at_ms: 9, ..widget_state("HK", Some((day, 10))) }, 1));
        // Traffic waits for the interval, a node switch does not.
        assert!(!publish(widget_state("HK", Some((day, 20))), 299));
        assert!(publish(widget_state("JP", Some((day, 20))), 299));
        assert!(!publish(widget_state("JP", Some((day, 30))), 400));
        assert!(publish(widget_state("JP", Some((day, 30))), 599));
        // A new day, cleared history and switched-off recording are not delayed.
        assert!(publish(widget_state("JP", Some(("2027-01-01", 40))), 600));
        assert!(publish(widget_state("JP", Some(("2027-01-01", 0))), 601));
        assert!(publish(widget_state("JP", None), 602));
        // A process without the history has nothing new to say about usage.
        assert!(!publish(WidgetState { today_known: false, ..widget_state("JP", None) }, 9000));
        assert_eq!(host.seen.borrow().len(), 6);

        let sent: serde_json::Value = serde_json::from_str(&host.seen.borrow()[0]).unwrap();
        assert_eq!(sent["command"], "updateWidgetState");
        assert_eq!(sent["engine"], "rust");
        assert_eq!(sent["state"]["node"], "HK");
        assert_eq!(sent["state"]["today"], serde_json::json!({ "date": day, "bytes": 10 }));
        assert_eq!(sent["state"]["todayKnown"], true);
    }

    #[test]
    fn a_failed_widget_write_is_tried_again() {
        let mut publisher = WidgetPublisher::new();
        let now = std::time::Instant::now();
        let broken = Mock::new(r#"{"ok":false,"error":{"code":1,"message":"App Group unavailable","domain":"d"}}"#);
        assert!(publisher.publish_with(&broken, "rust", widget_state("HK", None), now).is_err());
        let host = Mock::new(r#"{"ok":true,"data":{}}"#);
        assert!(publisher.publish_with(&host, "rust", widget_state("HK", None), now).unwrap());
    }

    #[test]
    fn widget_state_names_the_exit_server_and_carries_no_links_or_secrets() {
        use crate::profile::ProfileBook;
        let dir = tempfile::tempdir().unwrap();
        let mut book = ProfileBook::open(dir.path());
        let empty = build_widget_state(&book.snapshot(), Some(None), 1);
        assert_eq!((empty.profile, empty.node, empty.quota), (None, None, None));

        let added = book.add_local(
            "Main",
            "mode: rule\nproxies:\n  - {name: HK-01, type: ss, server: secret.example.com, port: 443, cipher: aes-128-gcm, password: hunter2}\nproxy-groups:\n  - {name: Proxy, type: select, proxies: [Region]}\n  - {name: Region, type: select, proxies: [HK-01]}\nrules:\n  - MATCH,Proxy\n",
        );
        let id = added.profiles[0].id.clone();
        let mut snapshot = book.snapshot();
        snapshot.active_id = Some(id);
        snapshot.mode = Some("rule".into());
        snapshot.profiles[0].source = "https://sub.example.com/?token=abc".into();
        snapshot.profiles[0].used = Some(3);
        snapshot.profiles[0].total = Some(10);
        snapshot.profiles[0].expire = Some(1_800_000_000);
        let group = |name: &str, now: &str| crate::nodes::NodeGroupView {
            name: name.into(),
            now: now.into(),
            nodes: vec![crate::nodes::NodeItemView { name: now.into(), ..Default::default() }],
            ..Default::default()
        };
        snapshot.node_catalog = vec![group("Proxy", "Region"), group("Region", "HK-01")];

        let usage = WidgetUsage { date: "2026-12-31".into(), bytes: 7 };
        let state = build_widget_state(&snapshot, Some(Some(usage.clone())), 42);
        assert_eq!(state.profile.as_deref(), Some("Main"));
        assert_eq!(state.node.as_deref(), Some("HK-01"));
        assert_eq!(state.today, Some(usage));
        assert_eq!(state.quota, Some(WidgetQuota { used: Some(3), total: Some(10), expire: Some(1_800_000_000) }));
        assert_eq!(state.updated_at_ms, 42);
        let json = serde_json::to_string(&state).unwrap();
        for secret in ["http", "token", "example.com", "hunter2", "password", "server"] {
            assert!(!json.contains(secret), "{secret} leaked into {json}");
        }

        snapshot.mode = Some("Direct".into());
        let direct = build_widget_state(&snapshot, None, 42);
        assert_eq!((direct.mode.as_deref(), direct.node), (Some("direct"), None));
        assert!(!direct.today_known);
    }


    #[test]
    fn kill_switch_request_carries_the_two_flags_and_decodes_the_reply() {
        let mock = Mock::new(r#"{"ok":true,"data":{"enabled":true,"allowLan":false}}"#);
        let applied = set_kill_switch_with(&mock, true, false).unwrap();
        assert_eq!(applied, IosKillSwitch { enabled: true, allow_lan: false });
        let sent: serde_json::Value = serde_json::from_str(&mock.seen.borrow()[0]).unwrap();
        assert_eq!(sent, serde_json::json!({"command": "setKillSwitch", "enabled": true, "allowLan": false}));
        // Other requests never carry allowLan.
        let other = serde_json::to_string(&HostRequest::new("disconnect")).unwrap();
        assert!(!other.contains("allowLan"), "{other}");
    }

    #[test]
    fn tunnel_tuning_serializes_camel_case_and_omits_unset_fields() {
        let tuning = IosTunnelTuning::from_tun_settings(
            Some(&[
                "10.0.0.0/8".into(),
                "192.168.1.42/24".into(),
                "fc00::1/7".into(),
                "1.1.1.1".into(),
                "not-a-cidr".into(),
                "10.0.0.0/8".into(),
            ]),
            1400,
            Some(&[
                " any:53 ".into(),
                "tcp://any:53".into(),
                "any:53".into(),
                "".into(),
            ]),
        );
        assert_eq!(
            tuning.route_exclude_address,
            Some(vec![
                "10.0.0.0/8".to_string(),
                "192.168.1.0/24".to_string(),
                "fc00::/7".to_string(),
                "1.1.1.1/32".to_string(),
            ])
        );
        assert_eq!(tuning.mtu, Some(1400));
        assert_eq!(
            tuning.dns_hijack,
            Some(vec!["any:53".to_string(), "tcp://any:53".to_string()])
        );

        let connect_mock = Mock::new(r#"{"ok":true,"data":{}}"#);
        connect_with_tuning(&connect_mock, "rust", "v9", Some(&tuning)).unwrap();
        let sent_connect: Value = serde_json::from_str(&connect_mock.seen.borrow()[0]).unwrap();
        assert_eq!(
            sent_connect,
            serde_json::json!({
                "command": "connect",
                "engine": "rust",
                "version": "v9",
                "routeExcludeAddress": ["10.0.0.0/8", "192.168.1.0/24", "fc00::/7", "1.1.1.1/32"],
                "mtu": 1400,
                "dnsHijack": ["any:53", "tcp://any:53"]
            })
        );

        let reload_mock = Mock::new(r#"{"ok":true,"data":{}}"#);
        let reset_mtu = IosTunnelTuning::from_tun_settings(None, 0, None);
        assert_eq!(reset_mtu.mtu, Some(0));
        reload_with_tuning(&reload_mock, "mihomo", Some(&reset_mtu)).unwrap();
        let sent_reload: Value = serde_json::from_str(&reload_mock.seen.borrow()[0]).unwrap();
        assert_eq!(
            sent_reload,
            serde_json::json!({
                "command": "reload",
                "engine": "mihomo",
                "mtu": 0
            })
        );
        assert!(sent_reload.get("routeExcludeAddress").is_none());
        assert!(sent_reload.get("dnsHijack").is_none());

        // Plain requests without tuning keep legacy wire shape.
        let plain = serde_json::to_string(&HostRequest::connect_request("rust", "v1", None)).unwrap();
        assert!(!plain.contains("routeExcludeAddress"), "{plain}");
        assert!(!plain.contains("\"mtu\""), "{plain}");
        assert!(!plain.contains("dnsHijack"), "{plain}");
    }

    #[test]
    fn tunnel_mtu_validation_accepts_zero_and_range_and_rejects_out_of_bounds() {
        assert_eq!(sanitize_tunnel_mtu(0), Some(0));
        assert_eq!(sanitize_tunnel_mtu(576), Some(576));
        assert_eq!(sanitize_tunnel_mtu(1500), Some(1500));
        assert_eq!(sanitize_tunnel_mtu(9000), Some(9000));
        assert_eq!(sanitize_tunnel_mtu(1), None);
        assert_eq!(sanitize_tunnel_mtu(575), None);
        assert_eq!(sanitize_tunnel_mtu(9001), None);

        let req = HostRequest::new("reload").engine("rust").with_mtu(575);
        assert_eq!(req.mtu, None);
        let req_valid = HostRequest::new("reload").engine("rust").with_mtu(8900);
        assert_eq!(req_valid.mtu, Some(8900));
    }

    #[test]
    fn cidr_route_parser_handles_ipv4_ipv6_masks_and_rejects_invalid_entries() {
        assert_eq!(
            parse_cidr_route("10.1.2.3/8"),
            Some(ParsedCidrRoute::V4 {
                address: Ipv4Addr::new(10, 0, 0, 0),
                subnet_mask: Ipv4Addr::new(255, 0, 0, 0),
                prefix: 8,
            })
        );
        assert_eq!(
            parse_cidr_route("192.168.10.99/24"),
            Some(ParsedCidrRoute::V4 {
                address: Ipv4Addr::new(192, 168, 10, 0),
                subnet_mask: Ipv4Addr::new(255, 255, 255, 0),
                prefix: 24,
            })
        );
        assert_eq!(
            parse_cidr_route("0.0.0.0/0"),
            Some(ParsedCidrRoute::V4 {
                address: Ipv4Addr::new(0, 0, 0, 0),
                subnet_mask: Ipv4Addr::new(0, 0, 0, 0),
                prefix: 0,
            })
        );
        assert_eq!(
            parse_cidr_route("1.1.1.1"),
            Some(ParsedCidrRoute::V4 {
                address: Ipv4Addr::new(1, 1, 1, 1),
                subnet_mask: Ipv4Addr::new(255, 255, 255, 255),
                prefix: 32,
            })
        );
        assert_eq!(
            parse_cidr_route("fc00::1234/7"),
            Some(ParsedCidrRoute::V6 {
                address: "fc00::".parse().unwrap(),
                prefix: 7,
            })
        );
        assert_eq!(
            parse_cidr_route("::1"),
            Some(ParsedCidrRoute::V6 {
                address: "::1".parse().unwrap(),
                prefix: 128,
            })
        );
        assert_eq!(
            parse_cidr_route("::/0"),
            Some(ParsedCidrRoute::V6 {
                address: "::".parse().unwrap(),
                prefix: 0,
            })
        );

        for invalid in [
            "",
            "   ",
            "300.1.1.0/24",
            "10.0.0.0/33",
            "10.0.0.0/-1",
            "10.0.0.0/",
            "10.0.0.0/8/1",
            "fc00::/129",
            "fe80::1%en0/64",
            "not-an-ip",
            "10.0.0.0/+8",
        ] {
            assert_eq!(parse_cidr_route(invalid), None, "expected invalid: {invalid}");
        }
    }

    #[test]
    fn legacy_host_request_json_without_new_fields_still_deserializes() {
        let legacy: HostRequest = serde_json::from_str(
            r#"{"command":"connect","engine":"rust","version":"v4"}"#,
        )
        .unwrap();
        assert_eq!(legacy.command, "connect");
        assert_eq!(legacy.engine.as_deref(), Some("rust"));
        assert_eq!(legacy.version.as_deref(), Some("v4"));
        assert_eq!(legacy.route_exclude_address, None);
        assert_eq!(legacy.mtu, None);
        assert_eq!(legacy.dns_hijack, None);

        let full: HostRequest = serde_json::from_str(
            r#"{"command":"reload","engine":"rust","routeExcludeAddress":["10.0.0.0/8"],"mtu":1450,"dnsHijack":["198.18.0.1:53"]}"#,
        )
        .unwrap();
        assert_eq!(full.route_exclude_address, Some(vec!["10.0.0.0/8".into()]));
        assert_eq!(full.mtu, Some(1450));
        assert_eq!(full.dns_hijack, Some(vec!["198.18.0.1:53".into()]));
    }

    #[test]
    fn apply_rust_tunnel_with_tuning_forwards_tuning_on_connect_and_reload() {
        use serde_json::json;

        struct CaptureHost {
            requests: RefCell<Vec<HostRequest>>,
        }
        impl HostTransport for CaptureHost {
            fn request(&self, payload: &str) -> Result<String, IosVpnError> {
                let req: HostRequest = serde_json::from_str(payload).unwrap();
                let data = match req.command.as_str() {
                    "prepare" => json!({"version":"v2","engines":["rust"],"files":1}),
                    _ => Value::Null,
                };
                self.requests.borrow_mut().push(req);
                Ok(json!({"ok":true,"data":data}).to_string())
            }
        }

        let tuning = IosTunnelTuning::from_tun_settings(
            Some(&["192.168.0.0/16".into()]),
            1420,
            Some(&["any:53".into()]),
        );

        let connect_host = CaptureHost { requests: RefCell::default() };
        apply_rust_tunnel_with_tuning(&connect_host, "profile", "/stage", None, false, Some(&tuning)).unwrap();
        let connect_reqs = connect_host.requests.borrow();
        let connect_cmd = connect_reqs.iter().find(|r| r.command == "connect").unwrap();
        assert_eq!(connect_cmd.route_exclude_address, Some(vec!["192.168.0.0/16".into()]));
        assert_eq!(connect_cmd.mtu, Some(1420));
        assert_eq!(connect_cmd.dns_hijack, Some(vec!["any:53".into()]));

        let reload_host = CaptureHost { requests: RefCell::default() };
        apply_rust_tunnel_with_tuning(&reload_host, "profile", "/stage", Some("v2"), false, Some(&tuning)).unwrap();
        let reload_reqs = reload_host.requests.borrow();
        let reload_cmd = reload_reqs.iter().find(|r| r.command == "reload").unwrap();
        assert_eq!(reload_cmd.route_exclude_address, Some(vec!["192.168.0.0/16".into()]));
        assert_eq!(reload_cmd.mtu, Some(1420));
        assert_eq!(reload_cmd.dns_hijack, Some(vec!["any:53".into()]));
    }

    #[test]
    fn ios_scene_on_demand_syncs_only_background_eligible_wifi_rules() {
        use crate::shell::{SceneConditionKind, SceneRule, SceneRuleActions, WifiSceneSettings};

        let settings = WifiSceneSettings {
            enabled: true,
            rules: vec![
                SceneRule {
                    id: "home".into(),
                    name: "Home".into(),
                    enabled: true,
                    condition: SceneConditionKind::WifiSsid,
                    ssids: vec!["Home-5G".into()],
                    actions: SceneRuleActions {
                        mode: Some("direct".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                SceneRule {
                    id: "office".into(),
                    name: "Office".into(),
                    enabled: true,
                    condition: SceneConditionKind::WifiSsid,
                    ssids: vec!["Office-WiFi".into()],
                    actions: SceneRuleActions {
                        profile_id: Some("p-work".into()),
                        mode: Some("rule".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
                SceneRule {
                    id: "dorm".into(),
                    name: "Dorm".into(),
                    enabled: true,
                    condition: SceneConditionKind::WifiSsid,
                    ssids: vec!["Dorm".into()],
                    actions: SceneRuleActions {
                        disconnect: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                SceneRule {
                    id: "disabled".into(),
                    name: "Disabled".into(),
                    enabled: false,
                    condition: SceneConditionKind::WifiSsid,
                    ssids: vec!["Disabled-WiFi".into()],
                    actions: SceneRuleActions {
                        disconnect: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(ios_on_demand_ssids(&settings), vec!["Home-5G", "Dorm"]);

        let mock = Mock::new(r#"{"ok":true,"data":{"enabled":true,"trustedSsids":["Home-5G","Dorm"]}}"#);
        let applied = sync_scene_on_demand_with(&mock, &settings, Some("rust")).unwrap();
        assert!(applied.enabled);
        assert_eq!(applied.trusted_ssids, vec!["Home-5G", "Dorm"]);
        let sent: serde_json::Value = serde_json::from_str(&mock.seen.borrow()[0]).unwrap();
        assert_eq!(sent["command"], "setOnDemand");
        assert_eq!(sent["trustedSsids"], serde_json::json!(["Home-5G", "Dorm"]));
        assert!(IOS_SCENE_CAPABILITY_NOTE.contains("NEOnDemandRule"));
        assert!(!IOS_SCENE_CAPABILITY_NOTE.contains("前台支持全部"));

        // Non-background-eligible Wi-Fi rules still mirror into `trusted_ssids`,
        // but `ios_on_demand_ssids` must be empty so startup/sync clears stale rules.
        let non_bg_only = WifiSceneSettings {
            enabled: true,
            rules: vec![SceneRule {
                id: "office-only".into(),
                name: "Office".into(),
                enabled: true,
                condition: SceneConditionKind::WifiSsid,
                ssids: vec!["Office-WiFi".into()],
                actions: SceneRuleActions {
                    profile_id: Some("p-work".into()),
                    mode: Some("rule".into()),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        }
        .normalized();
        assert_eq!(non_bg_only.trusted_ssids, vec!["Office-WiFi"]);
        assert!(ios_on_demand_ssids(&non_bg_only).is_empty());
        let clear_mock = Mock::new(r#"{"ok":true,"data":{"enabled":false,"trustedSsids":[]}}"#);
        let cleared = sync_scene_on_demand_with(&clear_mock, &non_bg_only, Some("rust")).unwrap();
        assert!(!cleared.enabled);
        assert!(cleared.trusted_ssids.is_empty());
    }
}
