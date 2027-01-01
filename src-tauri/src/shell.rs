use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const DEFAULT_WIDTH: f64 = 960.0;
pub const DEFAULT_HEIGHT: f64 = 680.0;
pub const MIN_WIDTH: f64 = 360.0;
pub const MIN_HEIGHT: f64 = 480.0;
const MAX_EDGE: f64 = 10000.0;
pub const MAX_FAVORITE_GROUPS: usize = 200;
pub const MAX_FAVORITE_NODES_PER_GROUP: usize = 200;
pub const MAX_HOME_PINNED_GROUPS: usize = 64;
pub const MAX_WEBSITE_CHECK_TARGETS: usize = 12;
pub const FLOATING_WIDTH: f64 = 204.0;
pub const FLOATING_HEIGHT: f64 = 48.0;
pub const FLOATING_MARGIN: f64 = 24.0;

/// Canonical optional module IDs for Home Bento customization (R4).
pub const HOME_LAYOUT_MODULES: &[&str] = &[
    "traffic",
    "runtime",
    "plan",
    "today_usage",
    "exit_ip",
    "websites",
    "groups",
    "tailscale",
];

/// Persisted order and visibility of optional Home Bento modules (R4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HomeLayoutConfig {
    pub order: Vec<String>,
    pub hidden: Vec<String>,
}

impl Default for HomeLayoutConfig {
    fn default() -> Self {
        Self {
            order: HOME_LAYOUT_MODULES.iter().map(|id| (*id).to_string()).collect(),
            hidden: Vec::new(),
        }
    }
}

impl HomeLayoutConfig {
    pub fn normalized(self) -> Self {
        let mut order = Vec::with_capacity(HOME_LAYOUT_MODULES.len());
        let mut seen_order = std::collections::HashSet::new();
        for raw in self.order {
            let id = raw.trim();
            if HOME_LAYOUT_MODULES.contains(&id) && seen_order.insert(id.to_string()) {
                order.push(id.to_string());
            }
        }
        for &id in HOME_LAYOUT_MODULES {
            if seen_order.insert(id.to_string()) {
                order.push(id.to_string());
            }
        }
        let mut hidden = Vec::new();
        let mut seen_hidden = std::collections::HashSet::new();
        for raw in self.hidden {
            let id = raw.trim();
            if HOME_LAYOUT_MODULES.contains(&id) && seen_hidden.insert(id.to_string()) {
                hidden.push(id.to_string());
            }
        }
        Self { order, hidden }
    }

    pub fn is_hidden(&self, id: &str) -> bool {
        self.hidden.iter().any(|item| item == id)
    }

    pub fn set_hidden(&mut self, id: &str, hide: bool) {
        if !HOME_LAYOUT_MODULES.contains(&id) {
            return;
        }
        if hide {
            if !self.is_hidden(id) {
                self.hidden.push(id.to_string());
            }
        } else {
            self.hidden.retain(|item| item != id);
        }
    }

    /// Reconcile `exit_ip` and `today_usage` visibility with single-source flags.
    pub fn sync_flags(mut self, auto_exit_ip: bool, home_today_usage: bool) -> Self {
        self = self.normalized();
        self.set_hidden("exit_ip", !auto_exit_ip);
        self.set_hidden("today_usage", !home_today_usage);
        self
    }
}

/// One user-configurable target for the Home on-demand website connectivity probe (R6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebsiteCheckTarget {
    pub id: String,
    pub name: String,
    pub url: String,
}

/// Built-in representative website targets (R6).
pub fn default_website_check_targets() -> Vec<WebsiteCheckTarget> {
    [
        ("google", "Google", "https://www.google.com/generate_204"),
        ("github", "GitHub", "https://github.com"),
        ("youtube", "YouTube", "https://www.youtube.com/generate_204"),
        ("chatgpt", "ChatGPT", "https://chatgpt.com"),
        ("cloudflare", "Cloudflare", "https://cp.cloudflare.com/generate_204"),
    ]
    .into_iter()
    .map(|(id, name, url)| WebsiteCheckTarget {
        id: id.to_string(),
        name: name.to_string(),
        url: url.to_string(),
    })
    .collect()
}

/// Clean and validate website probe targets (`http`/`https` only, deduped, capped at 12).
pub fn clean_website_check_targets(raw: &[WebsiteCheckTarget]) -> Vec<WebsiteCheckTarget> {
    let mut cleaned = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_urls = std::collections::HashSet::new();
    for (idx, item) in raw.iter().enumerate() {
        if cleaned.len() >= MAX_WEBSITE_CHECK_TARGETS {
            break;
        }
        let url = clean_field(&item.url, 512, true);
        let Some(parsed) = crate::http_url::parse(&url) else {
            continue;
        };
        let url_key = url.to_ascii_lowercase();
        if !seen_urls.insert(url_key) {
            continue;
        }
        let mut name = clean_field(&item.name, 48, true);
        if name.is_empty() {
            name = parsed
                .host_str()
                .unwrap_or("Site")
                .trim_start_matches("www.")
                .to_string();
        }
        let mut id = clean_field(&item.id, 64, true);
        if id.is_empty() || !seen_ids.insert(id.clone()) {
            let mut seq = idx + 1;
            loop {
                let candidate = format!("site-{seq}");
                if seen_ids.insert(candidate.clone()) {
                    id = candidate;
                    break;
                }
                seq += 1;
            }
        }
        cleaned.push(WebsiteCheckTarget { id, name, url });
    }
    cleaned
}

/// Screen bounds in logical pixels used to keep the desktop floating status window visible (R10).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Validates saved floating window coordinates against available monitors.
/// - Finite coordinates overlapping a monitor are clamped inside that monitor.
/// - Missing, non-finite, or off-screen coordinates (e.g. `(-5000, -5000)` or an
///   unplugged monitor) reset to the primary monitor's bottom-right safe corner.
pub fn clamp_floating_position(
    saved: Option<(f64, f64)>,
    window_width: f64,
    window_height: f64,
    monitors: &[MonitorRect],
    primary: Option<MonitorRect>,
) -> (f64, f64) {
    let w = if window_width.is_finite() && window_width > 0.0 {
        window_width
    } else {
        FLOATING_WIDTH
    };
    let h = if window_height.is_finite() && window_height > 0.0 {
        window_height
    } else {
        FLOATING_HEIGHT
    };
    let valid_monitor = |m: &MonitorRect| {
        m.x.is_finite() && m.y.is_finite() && m.width.is_finite() && m.height.is_finite() && m.width > 0.0 && m.height > 0.0
    };
    let valid_monitors: Vec<MonitorRect> = monitors.iter().copied().filter(valid_monitor).collect();
    let valid_primary = primary.filter(valid_monitor);
    let fallback = valid_primary.or_else(|| valid_monitors.first().copied());
    let Some(fallback_rect) = fallback else {
        return (FLOATING_MARGIN, FLOATING_MARGIN);
    };

    let clamp_into = |x: f64, y: f64, rect: MonitorRect| {
        let max_x = rect.x + (rect.width - w).max(0.0);
        let max_y = rect.y + (rect.height - h).max(0.0);
        (x.clamp(rect.x, max_x), y.clamp(rect.y, max_y))
    };

    let default_corner = |rect: MonitorRect| {
        let x = rect.x + (rect.width - w - FLOATING_MARGIN).max(0.0);
        let y = rect.y + (rect.height - h - FLOATING_MARGIN).max(0.0);
        (x, y)
    };

    if let Some((x, y)) = saved {
        if x.is_finite() && y.is_finite() {
            let cx = x + w * 0.5;
            let cy = y + h * 0.5;
            let candidates: Vec<MonitorRect> = if valid_monitors.is_empty() {
                vec![fallback_rect]
            } else {
                valid_monitors
            };
            if let Some(m) = candidates
                .iter()
                .find(|m| cx >= m.x && cx <= m.x + m.width && cy >= m.y && cy <= m.y + m.height)
            {
                return clamp_into(x, y, *m);
            }
            let min_overlap_w = 16.0_f64.min(w * 0.25);
            let min_overlap_h = 12.0_f64.min(h * 0.25);
            if let Some(m) = candidates.iter().find(|m| {
                let ox = (x + w).min(m.x + m.width) - x.max(m.x);
                let oy = (y + h).min(m.y + m.height) - y.max(m.y);
                ox >= min_overlap_w && oy >= min_overlap_h
            }) {
                return clamp_into(x, y, *m);
            }
        }
    }

    default_corner(fallback_rect)
}

/// Decides whether an already-open floating window must be repositioned after a
/// display resolution, monitor layout, or DPI scale change (R10).
/// Returns `Some((x, y))` only when monitor geometry is available and the
/// clamped position differs from the candidate position by at least 1 logical px.
pub fn reclamp_floating_decision(
    current: Option<(f64, f64)>,
    saved: Option<(f64, f64)>,
    window_width: f64,
    window_height: f64,
    monitors: &[MonitorRect],
    primary: Option<MonitorRect>,
) -> Option<(f64, f64)> {
    let valid_monitor = |m: &MonitorRect| {
        m.x.is_finite()
            && m.y.is_finite()
            && m.width.is_finite()
            && m.height.is_finite()
            && m.width > 0.0
            && m.height > 0.0
    };
    let has_geometry =
        monitors.iter().any(valid_monitor) || primary.is_some_and(|m| valid_monitor(&m));
    if !has_geometry {
        return None;
    }
    let candidate = current.or(saved);
    let (x, y) = clamp_floating_position(candidate, window_width, window_height, monitors, primary);
    let moved = match candidate {
        Some((cx, cy)) => {
            !cx.is_finite() || !cy.is_finite() || (cx - x).abs() >= 1.0 || (cy - y).abs() >= 1.0
        }
        None => true,
    };
    moved.then_some((x, y))
}
pub const MAX_TRUSTED_SSIDS: usize = 100;
pub const MAX_SCENE_RULES: usize = 64;
pub const MAX_SCENE_NODE_SELECTIONS: usize = 16;
pub const DEFAULT_SYNC_INTERVAL_MINS: u32 = 15;
pub const DEFAULT_SYNC_MAX_REMOTE: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WifiSceneAction {
    #[default]
    Direct,
    Disconnect,
}

/// Active physical network transport reported by platform probes (R11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SceneNetworkKind {
    #[default]
    Unknown,
    Wifi,
    Cellular,
    Wired,
    None,
}

/// Windows NLA network category reported by `INetworkListManager` (R7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowsNetworkCategory {
    Public,
    Private,
    Domain,
}

impl WindowsNetworkCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
            Self::Domain => "domain",
        }
    }

    pub fn parse_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "public" => Some(Self::Public),
            "private" => Some(Self::Private),
            "domain" | "domain_authenticated" => Some(Self::Domain),
            _ => None,
        }
    }
}

/// Match mode for `SceneConditionKind::InterfaceName` (R7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceMatchMode {
    #[default]
    Contains,
    Exact,
}

fn is_default_interface_match_mode(mode: &InterfaceMatchMode) -> bool {
    *mode == InterfaceMatchMode::Contains
}

fn is_true(v: &bool) -> bool {
    *v
}

/// Policy for standalone LAN Exposure Guard (R7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LanGuardPolicy {
    /// Narrow LAN listeners on Windows Public networks (and startup unconfirmed state).
    #[default]
    PublicOnly,
    /// Narrow LAN listeners unless the current network matches an explicit trusted network.
    TrustedOnly,
}

/// Standalone LAN Exposure Guard settings (R7). Independent from ordinary
/// network scene rules and preserved across `unlock-all` (R8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LanGuardSettings {
    pub enabled: bool,
    pub policy: LanGuardPolicy,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_ssids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_gateways: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_cidrs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_interfaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_dns_suffixes: Vec<String>,
    /// Optional opt-in for `TrustedOnly`: treat Windows Private/Domain networks as trusted.
    #[serde(default)]
    pub allow_private_and_domain: bool,
}

impl LanGuardSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn normalized(mut self) -> Self {
        self.trusted_ssids = clean_ssid_list(self.trusted_ssids);
        self.trusted_gateways = clean_ipv4_gateway_list(self.trusted_gateways);
        self.trusted_cidrs = clean_cidr_list(self.trusted_cidrs);
        self.trusted_interfaces = clean_interface_name_list(self.trusted_interfaces);
        self.trusted_dns_suffixes = clean_dns_suffix_list(self.trusted_dns_suffixes);
        self
    }
}

/// Trigger condition of a scene rule (R11 / R7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SceneConditionKind {
    #[default]
    WifiSsid,
    Cellular,
    Wired,
    DefaultFallback,
    /// Match active IPv4 default gateway(s), e.g. `192.168.1.1`.
    Ipv4Gateway,
    /// Match local interface IP/subnet against CIDR(s), e.g. `10.20.0.0/16`.
    LocalCidr,
    /// Match active adapter or VPN interface name (contains or exact).
    InterfaceName,
    /// Match connection DNS suffix(es), e.g. `corp.example.com`.
    DnsSuffix,
    /// Match Windows NLA network category (`public`, `private`, `domain`).
    WindowsNetworkCategory,
    /// Combine multiple sub-conditions with `match_all` (AND / OR).
    Composite,
}

/// One atomic matcher inside a composite / multi-condition scene rule (R7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneMatchCondition {
    pub kind: SceneConditionKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    #[serde(default, skip_serializing_if = "is_default_interface_match_mode")]
    pub interface_match_mode: InterfaceMatchMode,
}

impl Default for SceneMatchCondition {
    fn default() -> Self {
        Self {
            kind: SceneConditionKind::WifiSsid,
            values: Vec::new(),
            interface_match_mode: InterfaceMatchMode::Contains,
        }
    }
}

impl SceneMatchCondition {
    pub fn normalized(mut self) -> Option<Self> {
        if self.kind == SceneConditionKind::Composite {
            return None;
        }
        self.values = normalize_condition_values(self.kind, self.values);
        if self.kind != SceneConditionKind::InterfaceName {
            self.interface_match_mode = InterfaceMatchMode::Contains;
        }
        if condition_requires_values(self.kind) && self.values.is_empty() {
            return None;
        }
        Some(self)
    }
}

/// Group -> node selection action within a scene rule (R11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SceneNodeSelection {
    pub group: String,
    pub node: String,
}

/// Actions executed when a scene rule matches (R11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SceneRuleActions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_selections: Vec<SceneNodeSelection>,
    #[serde(default)]
    pub disconnect: bool,
}

impl SceneRuleActions {
    pub fn normalized(mut self) -> Self {
        self.profile_id = self
            .profile_id
            .map(|raw| clean_field(&raw, 128, true))
            .filter(|id| !id.is_empty());
        self.mode = self
            .mode
            .map(|raw| raw.trim().to_ascii_lowercase())
            .filter(|mode| matches!(mode.as_str(), "rule" | "global" | "direct"));
        let mut seen_groups = std::collections::HashSet::new();
        let mut clean_selections = Vec::new();
        for item in self.node_selections {
            let group = clean_field(&item.group, 128, false);
            let node = clean_field(&item.node, 256, false);
            if group.trim().is_empty() || node.trim().is_empty() {
                continue;
            }
            if seen_groups.insert(group.clone()) {
                clean_selections.push(SceneNodeSelection { group, node });
                if clean_selections.len() >= MAX_SCENE_NODE_SELECTIONS {
                    break;
                }
            }
        }
        self.node_selections = clean_selections;
        self
    }

    pub fn is_empty(&self) -> bool {
        !self.disconnect
            && self.profile_id.is_none()
            && self.mode.is_none()
            && self.node_selections.is_empty()
    }
}

/// One ordered network-scene automation rule (R11 / R7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub condition: SceneConditionKind,
    #[serde(default)]
    pub ssids: Vec<String>,
    /// Condition match values for R7 conditions (`Ipv4Gateway`, `LocalCidr`,
    /// `InterfaceName`, `DnsSuffix`, `WindowsNetworkCategory`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<String>,
    /// Match mode for `InterfaceName` (`contains` or `exact`).
    #[serde(default, skip_serializing_if = "is_default_interface_match_mode")]
    pub interface_match_mode: InterfaceMatchMode,
    /// Optional sub-conditions combined via `match_all` (AND / OR).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<SceneMatchCondition>,
    /// `true` = all conditions must match (AND); `false` = any matches (OR).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub match_all: bool,
    pub actions: SceneRuleActions,
}

impl Default for SceneRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            condition: SceneConditionKind::WifiSsid,
            ssids: Vec::new(),
            values: Vec::new(),
            interface_match_mode: InterfaceMatchMode::Contains,
            conditions: Vec::new(),
            match_all: true,
            actions: SceneRuleActions::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct WifiSceneSettings {
    pub enabled: bool,
    /// Legacy trusted SSIDs; kept for seamless migration & backward compatibility.
    pub trusted_ssids: Vec<String>,
    /// Legacy action; kept for seamless migration & backward compatibility.
    pub action: WifiSceneAction,
    /// Ordered multi-rule scene list evaluated top-to-bottom (R11).
    pub rules: Vec<SceneRule>,
    /// Distinguishes v2 payloads that explicitly supply `rules` (including
    /// `rules: []`) from legacy payloads that omit `rules` entirely.
    #[serde(skip)]
    pub rules_explicit: bool,
}

impl PartialEq for WifiSceneSettings {
    fn eq(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.trusted_ssids == other.trusted_ssids
            && self.action == other.action
            && self.rules == other.rules
    }
}

impl Eq for WifiSceneSettings {}

impl<'de> Deserialize<'de> for WifiSceneSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct RawWifiSceneSettings {
            enabled: bool,
            trusted_ssids: Vec<String>,
            action: WifiSceneAction,
            rules: Option<Vec<SceneRule>>,
        }
        let raw = RawWifiSceneSettings::deserialize(deserializer)?;
        let rules_explicit = raw.rules.is_some();
        Ok(Self {
            enabled: raw.enabled,
            trusted_ssids: raw.trusted_ssids,
            action: raw.action,
            rules: raw.rules.unwrap_or_default(),
            rules_explicit,
        })
    }
}

const MAX_SCENE_VALUES: usize = 32;
const MAX_SCENE_COMPOSITE_CONDITIONS: usize = 8;

fn clean_ssid_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .map(|raw| clean_field(&raw, 64, true))
        .filter(|ssid| !ssid.is_empty() && seen.insert(ssid.clone()))
        .take(MAX_TRUSTED_SSIDS)
        .collect()
}

pub fn clean_ipv4_gateway_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter_map(|raw| {
            let trimmed = clean_field(&raw, 64, true);
            let ip: std::net::Ipv4Addr = trimmed.parse().ok()?;
            if ip.is_unspecified() {
                return None;
            }
            let text = ip.to_string();
            seen.insert(text.clone()).then_some(text)
        })
        .take(MAX_SCENE_VALUES)
        .collect()
}

pub fn parse_cidr_canonical(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (ip_str, prefix_str) = trimmed.split_once('/')?;
    let ip: std::net::IpAddr = ip_str.trim().parse().ok()?;
    let prefix: u8 = prefix_str.trim().parse().ok()?;
    match ip {
        std::net::IpAddr::V4(v4) => {
            if prefix > 32 {
                return None;
            }
            let mask = if prefix == 0 {
                0u32
            } else {
                u32::MAX << (32 - u32::from(prefix))
            };
            let net = std::net::Ipv4Addr::from(u32::from(v4) & mask);
            Some(format!("{net}/{prefix}"))
        }
        std::net::IpAddr::V6(v6) => {
            if prefix > 128 {
                return None;
            }
            let mask = if prefix == 0 {
                0u128
            } else {
                u128::MAX << (128 - u32::from(prefix))
            };
            let net = std::net::Ipv6Addr::from(u128::from(v6) & mask);
            Some(format!("{net}/{prefix}"))
        }
    }
}

pub fn clean_cidr_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter_map(|raw| {
            let canonical = parse_cidr_canonical(&clean_field(&raw, 64, true))?;
            seen.insert(canonical.clone()).then_some(canonical)
        })
        .take(MAX_SCENE_VALUES)
        .collect()
}

pub fn clean_interface_name_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter_map(|raw| {
            let cleaned = clean_field(&raw, 128, true);
            if cleaned.is_empty() {
                return None;
            }
            let key = cleaned.to_ascii_lowercase();
            seen.insert(key).then_some(cleaned)
        })
        .take(MAX_SCENE_VALUES)
        .collect()
}

pub fn clean_dns_suffix_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter_map(|raw| {
            let cleaned = clean_field(&raw, 253, true)
                .trim_matches('.')
                .to_ascii_lowercase();
            if cleaned.is_empty()
                || cleaned.contains(char::is_whitespace)
                || cleaned.contains("..")
            {
                return None;
            }
            seen.insert(cleaned.clone()).then_some(cleaned)
        })
        .take(MAX_SCENE_VALUES)
        .collect()
}

pub fn clean_windows_category_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .filter_map(|raw| {
            let cat = WindowsNetworkCategory::parse_lossy(&raw)?;
            let text = cat.as_str().to_string();
            seen.insert(text.clone()).then_some(text)
        })
        .take(3)
        .collect()
}

fn condition_requires_values(kind: SceneConditionKind) -> bool {
    matches!(
        kind,
        SceneConditionKind::WifiSsid
            | SceneConditionKind::Ipv4Gateway
            | SceneConditionKind::LocalCidr
            | SceneConditionKind::InterfaceName
            | SceneConditionKind::DnsSuffix
            | SceneConditionKind::WindowsNetworkCategory
    )
}

fn normalize_condition_values(kind: SceneConditionKind, values: Vec<String>) -> Vec<String> {
    match kind {
        SceneConditionKind::WifiSsid => clean_ssid_list(values),
        SceneConditionKind::Ipv4Gateway => clean_ipv4_gateway_list(values),
        SceneConditionKind::LocalCidr => clean_cidr_list(values),
        SceneConditionKind::InterfaceName => clean_interface_name_list(values),
        SceneConditionKind::DnsSuffix => clean_dns_suffix_list(values),
        SceneConditionKind::WindowsNetworkCategory => clean_windows_category_list(values),
        SceneConditionKind::Cellular
        | SceneConditionKind::Wired
        | SceneConditionKind::DefaultFallback
        | SceneConditionKind::Composite => Vec::new(),
    }
}

impl WifiSceneSettings {
    pub fn normalized(mut self) -> Self {
        self.trusted_ssids = clean_ssid_list(self.trusted_ssids);

        // Seamless migration: only legacy payloads where `rules` was omitted
        // (`!rules_explicit`) convert `trusted_ssids` + `action` into an
        // equivalent ordered `WifiSsid` scene rule (R11). Explicit `rules: []`
        // clears both `rules` and mirrored `trusted_ssids` without resurrecting
        // a legacy rule.
        if !self.rules_explicit && self.rules.is_empty() && !self.trusted_ssids.is_empty() {
            let actions = match self.action {
                WifiSceneAction::Direct => SceneRuleActions {
                    mode: Some("direct".to_string()),
                    ..Default::default()
                },
                WifiSceneAction::Disconnect => SceneRuleActions {
                    disconnect: true,
                    ..Default::default()
                },
            };
            self.rules.push(SceneRule {
                id: "legacy-trusted-wifi".to_string(),
                name: "信任 Wi-Fi".to_string(),
                enabled: true,
                condition: SceneConditionKind::WifiSsid,
                ssids: self.trusted_ssids.clone(),
                actions,
                ..Default::default()
            });
        }

        let mut seen_ids = std::collections::HashSet::new();
        let mut clean_rules = Vec::new();
        for (idx, mut rule) in self.rules.into_iter().take(MAX_SCENE_RULES).enumerate() {
            let mut id = clean_field(&rule.id, 64, true);
            if id.is_empty() || !seen_ids.insert(id.clone()) {
                let mut seq = idx + 1;
                loop {
                    let candidate = format!("rule-{seq}");
                    if seen_ids.insert(candidate.clone()) {
                        id = candidate;
                        break;
                    }
                    seq += 1;
                }
            }
            rule.id = id;
            rule.name = clean_field(&rule.name, 64, true);
            if rule.condition == SceneConditionKind::WifiSsid {
                let mut merged = rule.ssids;
                merged.extend(rule.values);
                rule.ssids = clean_ssid_list(merged);
                rule.values = Vec::new();
            } else {
                rule.ssids = Vec::new();
                rule.values = normalize_condition_values(rule.condition, rule.values);
            }
            if rule.condition != SceneConditionKind::InterfaceName {
                rule.interface_match_mode = InterfaceMatchMode::Contains;
            }
            rule.conditions = rule
                .conditions
                .into_iter()
                .filter_map(SceneMatchCondition::normalized)
                .take(MAX_SCENE_COMPOSITE_CONDITIONS)
                .collect();
            rule.actions = rule.actions.normalized();
            clean_rules.push(rule);
        }
        self.rules = clean_rules;

        // Keep legacy `trusted_ssids` mirrored from enabled Wi-Fi rules.
        // When `rules` is explicitly empty, this clears stale mirrored SSIDs.
        let mut mirrored = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for rule in &self.rules {
            if !rule.enabled || rule.condition != SceneConditionKind::WifiSsid {
                continue;
            }
            for ssid in &rule.ssids {
                if seen.insert(ssid.clone()) {
                    mirrored.push(ssid.clone());
                    if mirrored.len() >= MAX_TRUSTED_SSIDS {
                        break;
                    }
                }
            }
            if mirrored.len() >= MAX_TRUSTED_SSIDS {
                break;
            }
        }
        self.trusted_ssids = mirrored;
        self.rules_explicit = true;
        self
    }

    #[allow(dead_code)]
    pub fn has_any_enabled_rule(&self) -> bool {
        self.rules.iter().any(|rule| {
            if !rule.enabled || rule.actions.is_empty() {
                return false;
            }
            match rule.condition {
                SceneConditionKind::WifiSsid => !rule.ssids.is_empty(),
                SceneConditionKind::Ipv4Gateway
                | SceneConditionKind::LocalCidr
                | SceneConditionKind::InterfaceName
                | SceneConditionKind::DnsSuffix
                | SceneConditionKind::WindowsNetworkCategory => !rule.values.is_empty(),
                SceneConditionKind::Composite => !rule.conditions.is_empty(),
                SceneConditionKind::Cellular
                | SceneConditionKind::Wired
                | SceneConditionKind::DefaultFallback => true,
            }
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShellState {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_palette")]
    pub palette: String,
    #[serde(default = "default_entry")]
    pub last_entry: String,
    #[serde(default = "default_width")]
    pub width: f64,
    #[serde(default = "default_height")]
    pub height: f64,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default)]
    pub silent_start: bool,
    /// Release the main webview when the window is closed to give its memory
    /// back (R44). Only has an effect while `close_to_tray` is on, where the
    /// window would otherwise stay hidden instead of closing; off by default.
    #[serde(default)]
    pub release_ui_on_close: bool,
    /// UI language preference: `system`, `zh-CN` or `en` (R42).
    #[serde(default = "default_language")]
    pub language: String,
    /// WebDAV backup storage (R38). Plain text like the age identities; never
    /// written to a backup file, so an imported file cannot repoint it.
    #[serde(default)]
    pub webdav_url: String,
    #[serde(default)]
    pub webdav_user: String,
    #[serde(default)]
    pub webdav_password: String,
    /// Desktop global shortcut per action id (R39). Nothing is bound by default.
    /// A same-platform backup carries it so a cleared restore brings it back; a
    /// restore from the other platform keeps this machine's (see `ShellBackup`).
    #[serde(default)]
    pub hotkeys: BTreeMap<String, String>,
    /// Query the exit IP automatically after connecting or switching (R40).
    /// On for new installations; the tray and background tasks never query.
    #[serde(default)]
    pub auto_exit_ip: bool,
    /// Keep a daily traffic history per profile, group and node (R43). On for new
    /// installations; turning it off leaves the existing history in place.
    #[serde(default)]
    pub traffic_history: bool,
    /// Show live upload/download speed next to the macOS menu bar icon (R3).
    /// Off by default to avoid unnecessary background polling when idle.
    #[serde(default)]
    pub show_tray_speed: bool,
    /// Favorited node names per proxy group (R7), synced via `ShellBackup`.
    #[serde(default)]
    pub favorite_nodes: BTreeMap<String, Vec<String>>,
    /// Pinned proxy group names on the Home page (R7), synced via `ShellBackup`.
    #[serde(default)]
    pub home_pinned_groups: Vec<String>,
    /// Cross-platform Wi-Fi / SSID automation settings (R5), synced via `ShellBackup`.
    #[serde(default)]
    pub wifi_scene: WifiSceneSettings,
    /// Standalone LAN Exposure Guard settings (R7), synced via `ShellBackup` and preserved across `unlock-all`.
    #[serde(default, skip_serializing_if = "LanGuardSettings::is_default")]
    pub lan_guard: LanGuardSettings,
    /// Machine-local WebDAV bidirectional auto-sync switch (R6). Never in `ShellBackup`.
    #[serde(default)]
    pub webdav_auto_sync: bool,
    /// Machine-local WebDAV auto-sync check interval in minutes (5/15/30/60, default 15).
    #[serde(default = "default_sync_interval_mins")]
    pub webdav_sync_interval_mins: u32,
    /// Machine-local WebDAV auto-sync remote revision cap (3..=30, default 10).
    #[serde(default = "default_sync_max_remote")]
    pub webdav_sync_max_remote: u32,
    /// Machine-local flag for encrypted WebDAV auto-sync (passphrase lives only in OS keystore).
    #[serde(default)]
    pub webdav_sync_encrypted: bool,
    /// Fetch ASN organisation / IP type / risk for the exit IP (R3). On for new
    /// installations; when off the exit IP query makes exactly the request it made before.
    #[serde(default)]
    pub exit_ip_details: bool,
    /// Mark nodes whose YAML is statically insecure (R4). Off by default; when
    /// off the node payload carries no `insecure` field.
    #[serde(default)]
    pub insecure_node_marks: bool,
    /// Record per-app / per-domain traffic insights on top of the traffic
    /// history (R7). On for new installations; needs `traffic_history` to record.
    #[serde(default)]
    pub traffic_insights: bool,
    /// Show the "today's usage" card on Home (R7). On for new installations.
    #[serde(default)]
    pub home_today_usage: bool,
    /// Optional Home Bento module order and hidden set (R4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_layout: Option<HomeLayoutConfig>,
    /// Optional custom website connectivity probe targets (R6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website_check_targets: Option<Vec<WebsiteCheckTarget>>,
    /// Compact always-on-top floating speed status window on Windows/Linux (R10).
    #[serde(default)]
    pub floating_window: bool,
    /// Last saved logical X coordinate of the floating window (machine-local, R10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floating_window_x: Option<f64>,
    /// Last saved logical Y coordinate of the floating window (machine-local, R10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floating_window_y: Option<f64>,
}

impl ShellState {
    /// Effective normalized Home layout reconciled with single-source flags (R4).
    pub fn effective_home_layout(&self) -> HomeLayoutConfig {
        self.home_layout
            .clone()
            .unwrap_or_default()
            .sync_flags(self.auto_exit_ip, self.home_today_usage)
    }

    /// Effective website probe targets, falling back to built-in defaults (R6).
    pub fn effective_website_check_targets(&self) -> Vec<WebsiteCheckTarget> {
        match &self.website_check_targets {
            Some(targets) => clean_website_check_targets(targets),
            None => default_website_check_targets(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_palette() -> String {
    "sapphire".to_string()
}

fn default_language() -> String {
    "system".to_string()
}

fn default_entry() -> String {
    "home".to_string()
}

fn default_width() -> f64 {
    DEFAULT_WIDTH
}

fn default_height() -> f64 {
    DEFAULT_HEIGHT
}

fn default_sync_interval_mins() -> u32 {
    DEFAULT_SYNC_INTERVAL_MINS
}

fn default_sync_max_remote() -> u32 {
    DEFAULT_SYNC_MAX_REMOTE
}

/// A new installation. Everything under Home & statistics starts on here only: a
/// state file or backup without these fields predates the change, and an update
/// must not start recording or looking up addresses by itself.
impl Default for ShellState {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            palette: default_palette(),
            last_entry: default_entry(),
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            close_to_tray: true,
            silent_start: false,
            release_ui_on_close: false,
            language: default_language(),
            webdav_url: String::new(),
            webdav_user: String::new(),
            webdav_password: String::new(),
            hotkeys: BTreeMap::new(),
            auto_exit_ip: true,
            traffic_history: true,
            show_tray_speed: false,
            favorite_nodes: BTreeMap::new(),
            home_pinned_groups: Vec::new(),
            wifi_scene: WifiSceneSettings::default(),
            lan_guard: LanGuardSettings::default(),
            webdav_auto_sync: false,
            webdav_sync_interval_mins: DEFAULT_SYNC_INTERVAL_MINS,
            webdav_sync_max_remote: DEFAULT_SYNC_MAX_REMOTE,
            webdav_sync_encrypted: false,
            exit_ip_details: true,
            insecure_node_marks: false,
            traffic_insights: true,
            home_today_usage: true,
            home_layout: None,
            website_check_targets: None,
            floating_window: false,
            floating_window_x: None,
            floating_window_y: None,
        }
    }
}

/// The app settings a backup carries (R38). Window size, the last page and the
/// WebDAV account are machine specific and stay out of the file; a restore keeps
/// this machine's. Global shortcuts are written to the file so a cleared
/// restore brings them back, but a file from the other platform keeps this
/// machine's bindings (see `backup::merge_platform`, R39).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellBackup {
    pub theme: String,
    pub palette: String,
    pub close_to_tray: bool,
    pub silent_start: bool,
    /// Lightweight mode travels with "stay in tray" (R44).
    pub release_ui_on_close: bool,
    pub language: String,
    /// Automatic exit IP queries are a behaviour preference, not a machine
    /// detail, so they travel with the theme and language (R40).
    pub auto_exit_ip: bool,
    /// Desktop global shortcut per action id (R39). Per-machine values, kept
    /// local when the backup came from the other platform.
    pub hotkeys: BTreeMap<String, String>,
    /// The traffic-recording switch, not its rows (R43). Only the switch is an
    /// app setting; the history data stays out of every backup (R38).
    pub traffic_history: bool,
    /// macOS menu bar live speed toggle (R3).
    pub show_tray_speed: bool,
    /// Favorited nodes per proxy group (R7).
    pub favorite_nodes: BTreeMap<String, Vec<String>>,
    /// Pinned proxy groups on Home (R7).
    pub home_pinned_groups: Vec<String>,
    /// Wi-Fi / SSID automation preferences (R5).
    pub wifi_scene: WifiSceneSettings,
    /// Standalone LAN Exposure Guard settings (R7).
    #[serde(default, skip_serializing_if = "LanGuardSettings::is_default")]
    pub lan_guard: LanGuardSettings,
    /// Exit IP details opt-in (R3).
    pub exit_ip_details: bool,
    /// Insecure node marks opt-in (R4).
    pub insecure_node_marks: bool,
    /// The traffic-insights switch, never its data (R7).
    pub traffic_insights: bool,
    /// Home "today's usage" card opt-in (R7).
    pub home_today_usage: bool,
    /// Home Bento module order and hidden set (R4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_layout: Option<HomeLayoutConfig>,
    /// Website connectivity probe targets (R6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website_check_targets: Option<Vec<WebsiteCheckTarget>>,
    /// Windows/Linux desktop floating status window toggle (R10).
    #[serde(default)]
    pub floating_window: bool,
}

impl Default for ShellBackup {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            palette: default_palette(),
            close_to_tray: true,
            silent_start: false,
            release_ui_on_close: false,
            language: default_language(),
            auto_exit_ip: false,
            hotkeys: BTreeMap::new(),
            traffic_history: false,
            show_tray_speed: false,
            favorite_nodes: BTreeMap::new(),
            home_pinned_groups: Vec::new(),
            wifi_scene: WifiSceneSettings::default(),
            lan_guard: LanGuardSettings::default(),
            exit_ip_details: false,
            insecure_node_marks: false,
            traffic_insights: false,
            home_today_usage: false,
            home_layout: None,
            website_check_targets: None,
            floating_window: false,
        }
    }
}

impl ShellBackup {
    pub fn of(state: &ShellState) -> Self {
        Self {
            theme: state.theme.clone(),
            palette: state.palette.clone(),
            close_to_tray: state.close_to_tray,
            silent_start: state.silent_start,
            release_ui_on_close: state.release_ui_on_close,
            language: state.language.clone(),
            auto_exit_ip: state.auto_exit_ip,
            hotkeys: state.hotkeys.clone(),
            traffic_history: state.traffic_history,
            show_tray_speed: state.show_tray_speed,
            favorite_nodes: clean_favorite_nodes(&state.favorite_nodes),
            home_pinned_groups: clean_home_pinned_groups(&state.home_pinned_groups),
            wifi_scene: state.wifi_scene.clone().normalized(),
            lan_guard: state.lan_guard.clone().normalized(),
            exit_ip_details: state.exit_ip_details,
            insecure_node_marks: state.insecure_node_marks,
            traffic_insights: state.traffic_insights,
            home_today_usage: state.home_today_usage,
            home_layout: state
                .home_layout
                .clone()
                .map(|layout| layout.sync_flags(state.auto_exit_ip, state.home_today_usage)),
            website_check_targets: state
                .website_check_targets
                .as_deref()
                .map(clean_website_check_targets),
            floating_window: state.floating_window,
        }
    }

    /// Apply these settings onto the current state. Everything a backup leaves
    /// out is taken from `current`, so a restore never moves the window or
    /// replaces the WebDAV account or local auto-sync switches on this machine.
    pub fn apply(&self, current: &ShellState) -> ShellState {
        ShellState {
            theme: resolve_theme(&self.theme).to_string(),
            palette: resolve_palette(&self.palette).to_string(),
            close_to_tray: self.close_to_tray,
            silent_start: self.silent_start,
            release_ui_on_close: self.release_ui_on_close,
            language: resolve_language(&self.language).to_string(),
            auto_exit_ip: self.auto_exit_ip,
            // Same cleanup the stored state goes through, so the in-memory
            // state matches what `write_shell_state` saves (R39).
            hotkeys: crate::hotkeys::clean_bindings(&self.hotkeys),
            traffic_history: self.traffic_history,
            show_tray_speed: self.show_tray_speed,
            favorite_nodes: clean_favorite_nodes(&self.favorite_nodes),
            home_pinned_groups: clean_home_pinned_groups(&self.home_pinned_groups),
            wifi_scene: self.wifi_scene.clone().normalized(),
            lan_guard: self.lan_guard.clone().normalized(),
            exit_ip_details: self.exit_ip_details,
            insecure_node_marks: self.insecure_node_marks,
            traffic_insights: self.traffic_insights,
            home_today_usage: self.home_today_usage,
            home_layout: self
                .home_layout
                .clone()
                .map(|layout| layout.sync_flags(self.auto_exit_ip, self.home_today_usage)),
            website_check_targets: self
                .website_check_targets
                .as_deref()
                .map(clean_website_check_targets),
            floating_window: self.floating_window,
            ..current.clone()
        }
    }
}

pub fn resolve_entry(value: &str) -> &'static str {
    match value {
        "home" => "home",
        "nodes" | "proxies" => "proxies",
        "profiles" => "profiles",
        "connections" => "connections",
        "rules" => "rules",
        "resources" => "resources",
        "logs" => "logs",
        "settings" => "settings",
        // Android only, but a released window or a restored page may ask for it.
        "apps" => "apps",
        _ => "home",
    }
}

/// The page a released window starts on when the tray asks for `target`.
///
/// Troubleshooting is a tool, not a page to return to later: the value only has
/// to reach the window that is about to open, and reading a stored state turns it
/// back into Home.
#[cfg_attr(mobile, allow(dead_code))]
pub fn released_entry(target: &str) -> &'static str {
    match target {
        "add-profile" => "profiles",
        "troubleshooting" => "diagnostics",
        other => resolve_entry(other),
    }
}

/// Closing the window frees the webview only when the window would otherwise
/// stay in the tray (R44). With "stay in tray" off the option is hidden in the
/// settings and must not change what closing does.
pub fn releases_ui_on_close(state: &ShellState) -> bool {
    state.close_to_tray && state.release_ui_on_close
}

pub fn resolve_theme(value: &str) -> &'static str {
    match value {
        "system" => "system",
        "light" => "light",
        "dark" => "dark",
        _ => "system",
    }
}

pub fn resolve_palette(value: &str) -> &'static str {
    match value {
        "sapphire" => "sapphire",
        "teal" => "teal",
        "indigo" => "indigo",
        "terracotta" => "terracotta",
        "berry" => "berry",
        "graphite" => "graphite",
        "newyear" => "newyear",
        _ => "sapphire",
    }
}

/// Only two languages exist (R46): anything unknown follows the system again.
pub fn resolve_language(value: &str) -> &'static str {
    match value {
        "zh-CN" => "zh-CN",
        "en" => "en",
        _ => "system",
    }
}

pub fn usable_window_size(width: f64, height: f64) -> Option<(f64, f64)> {
    if !width.is_finite() || !height.is_finite() {
        return None;
    }
    if width < MIN_WIDTH || height < MIN_HEIGHT || width > MAX_EDGE || height > MAX_EDGE {
        return None;
    }
    Some((width, height))
}

pub fn normalize(mut state: ShellState) -> ShellState {
    state.theme = resolve_theme(&state.theme).to_string();
    state.palette = resolve_palette(&state.palette).to_string();
    state.last_entry = resolve_entry(&state.last_entry).to_string();
    state.language = resolve_language(&state.language).to_string();
    state.webdav_url = clean_field(&state.webdav_url, 500, true);
    state.webdav_user = clean_field(&state.webdav_user, 200, true);
    // A password may legitimately hold spaces, so only control characters go.
    state.webdav_password = clean_field(&state.webdav_password, 500, false);
    state.hotkeys = crate::hotkeys::clean_bindings(&state.hotkeys);
    state.favorite_nodes = clean_favorite_nodes(&state.favorite_nodes);
    state.home_pinned_groups = clean_home_pinned_groups(&state.home_pinned_groups);
    state.home_layout = state
        .home_layout
        .map(|layout| layout.sync_flags(state.auto_exit_ip, state.home_today_usage));
    state.website_check_targets = state
        .website_check_targets
        .as_deref()
        .map(clean_website_check_targets);
    if state.floating_window_x.is_some_and(|v| !v.is_finite())
        || state.floating_window_y.is_some_and(|v| !v.is_finite())
    {
        state.floating_window_x = None;
        state.floating_window_y = None;
    }
    state.wifi_scene = state.wifi_scene.normalized();
    state.lan_guard = state.lan_guard.normalized();
    state.webdav_sync_interval_mins = resolve_sync_interval_mins(state.webdav_sync_interval_mins);
    state.webdav_sync_max_remote = resolve_sync_max_remote(state.webdav_sync_max_remote);
    if usable_window_size(state.width, state.height).is_none() {
        state.width = DEFAULT_WIDTH;
        state.height = DEFAULT_HEIGHT;
    }
    state
}

pub fn resolve_sync_interval_mins(value: u32) -> u32 {
    match value {
        5 | 15 | 30 | 60 => value,
        _ => DEFAULT_SYNC_INTERVAL_MINS,
    }
}

pub fn resolve_sync_max_remote(value: u32) -> u32 {
    if value == 0 {
        DEFAULT_SYNC_MAX_REMOTE
    } else {
        value.clamp(3, 30)
    }
}

pub fn clean_favorite_nodes(raw: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, Vec<String>> {
    let mut cleaned = BTreeMap::new();
    for (group, nodes) in raw {
        if cleaned.len() >= MAX_FAVORITE_GROUPS {
            break;
        }
        let group = clean_field(group, 128, true);
        if group.is_empty() {
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        let items: Vec<String> = nodes
            .iter()
            .map(|node| clean_field(node, 200, true))
            .filter(|node| !node.is_empty() && seen.insert(node.clone()))
            .take(MAX_FAVORITE_NODES_PER_GROUP)
            .collect();
        if !items.is_empty() {
            cleaned.insert(group, items);
        }
    }
    cleaned
}

pub fn clean_home_pinned_groups(raw: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    raw.iter()
        .map(|group| clean_field(group, 128, true))
        .filter(|group| !group.is_empty() && seen.insert(group.clone()))
        .take(MAX_HOME_PINNED_GROUPS)
        .collect()
}

fn clean_field(raw: &str, limit: usize, trim: bool) -> String {
    let value: String = raw.chars().filter(|ch| !ch.is_control()).take(limit).collect();
    if trim { value.trim().to_string() } else { value }
}

pub fn read_shell_state(path: &Path) -> ShellState {
    let Ok(text) = fs::read_to_string(path) else {
        return ShellState::default();
    };
    match serde_json::from_str::<ShellState>(&text) {
        Ok(state) => normalize(state),
        Err(_) => ShellState::default(),
    }
}

pub fn write_shell_state(path: &Path, state: &ShellState) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
    }
    let data = serde_json::to_vec_pretty(&normalize(state.clone())).map_err(|err| err.to_string())?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, data).map_err(|err| err.to_string())?;
    fs::rename(&temporary, path).map_err(|err| err.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_file(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("billow-{name}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        (dir.clone(), dir.join("shell-state.json"))
    }

    #[test]
    fn unknown_entry_returns_home_and_unknown_theme_follows_system() {
        assert_eq!(resolve_entry("nodes"), "proxies");
        assert_eq!(resolve_entry("settings"), "settings");
        assert_eq!(resolve_entry("logs"), "logs");
        // The tool pages keep their own page instead of falling back to home,
        // so a released window can come back where it was (R44).
        assert_eq!(resolve_entry("resources"), "resources");
        assert_eq!(resolve_entry("apps"), "apps");
        assert_eq!(resolve_entry("diagnostics"), "home");
        assert_eq!(resolve_entry("theme"), "home");
        assert_eq!(resolve_theme("dark"), "dark");
        assert_eq!(resolve_theme("light"), "light");
        assert_eq!(resolve_theme("blue"), "system");
        assert_eq!(resolve_language("zh-CN"), "zh-CN");
        assert_eq!(resolve_language("en"), "en");
        assert_eq!(resolve_language("zh-TW"), "system");
        assert_eq!(resolve_language("en-US"), "system");
    }

    #[test]
    fn a_released_window_starts_where_the_tray_points() {
        assert_eq!(released_entry("troubleshooting"), "diagnostics");
        assert_eq!(released_entry("add-profile"), "profiles");
        // The page itself maps the former page names to its tabs.
        for target in ["connections", "logs", "rules", "settings"] {
            assert_eq!(released_entry(target), target);
        }
        assert_eq!(released_entry("unknown"), "home");
        // Diagnostics is never a stored entry of its own.
        assert_eq!(resolve_entry(released_entry("troubleshooting")), "home");
    }

    #[test]
    fn an_older_state_without_a_language_follows_the_system() {
        let state: ShellState = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(state.language, "system");
        assert_eq!(state.last_entry, "home");
        assert!(state.close_to_tray);
        // Lightweight mode is off until the user turns it on (R44).
        assert!(!state.release_ui_on_close);
        // Automatic exit IP queries are off until the user turns them on (R40).
        assert!(!state.auto_exit_ip);
        // Traffic history is recorded only after the user opts in (R43).
        assert!(!state.traffic_history);
        // Tray live speed is off until the user opts in (R3).
        assert!(!state.show_tray_speed);
    }

    #[test]
    fn releasing_the_ui_needs_stay_in_tray() {
        let mut state = ShellState { release_ui_on_close: true, ..ShellState::default() };
        assert!(releases_ui_on_close(&state));
        // Without "stay in tray" the option is hidden and does nothing: closing
        // still ends the app instead of leaving the kernel running alone (R44).
        state.close_to_tray = false;
        assert!(!releases_ui_on_close(&state));
        state.close_to_tray = true;
        state.release_ui_on_close = false;
        assert!(!releases_ui_on_close(&state));
    }

    #[test]
    fn unusable_window_size_is_rejected() {
        assert!(usable_window_size(800.0, 600.0).is_some());
        assert!(usable_window_size(0.0, 600.0).is_none());
        assert!(usable_window_size(800.0, f64::NAN).is_none());
        assert!(usable_window_size(10.0, 10.0).is_none());
        assert!(usable_window_size(20_000.0, 600.0).is_none());
    }

    #[test]
    fn corrupt_or_invalid_state_still_opens_with_defaults() {
        let (dir, path) = temporary_file("corrupt");
        fs::write(&path, b"{not json").unwrap();
        assert_eq!(read_shell_state(&path), ShellState::default());

        let mut state = ShellState::default();
        state.theme = "nope".to_string();
        state.last_entry = "diagnostics".to_string();
        state.language = "fr".to_string();
        state.width = 12.0;
        state.height = 12.0;
        write_shell_state(&path, &state).unwrap();
        let loaded = read_shell_state(&path);
        assert_eq!(loaded.theme, "system");
        assert_eq!(loaded.last_entry, "home");
        assert_eq!(loaded.language, "system");
        assert_eq!(loaded.width, DEFAULT_WIDTH);
        assert_eq!(loaded.height, DEFAULT_HEIGHT);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn valid_state_round_trips() {
        let (dir, path) = temporary_file("round");
        let state = ShellState {
            theme: "dark".to_string(),
            palette: "indigo".to_string(),
            last_entry: "proxies".to_string(),
            width: 1024.0,
            height: 700.0,
            close_to_tray: false,
            silent_start: true,
            release_ui_on_close: true,
            language: "en".to_string(),
            webdav_url: " https://dav.example.com/remote.php/dav/files/me ".to_string(),
            webdav_user: "me".to_string(),
            webdav_password: "p a s s".to_string(),
            hotkeys: [("proxy".to_string(), "Ctrl+Alt+P".to_string())].into_iter().collect(),
            auto_exit_ip: true,
            traffic_history: true,
            show_tray_speed: true,
            favorite_nodes: [("Proxy".to_string(), vec!["HK-01".to_string(), "JP-01".to_string()])]
                .into_iter()
                .collect(),
            home_pinned_groups: vec!["Proxy".to_string()],
            wifi_scene: WifiSceneSettings {
                enabled: true,
                trusted_ssids: vec!["HomeWiFi".to_string()],
                action: WifiSceneAction::Disconnect,
                ..Default::default()
            },
            lan_guard: LanGuardSettings::default(),
            webdav_auto_sync: true,
            webdav_sync_interval_mins: 30,
            webdav_sync_max_remote: 15,
            webdav_sync_encrypted: true,
            exit_ip_details: true,
            insecure_node_marks: true,
            traffic_insights: true,
            home_today_usage: true,
            home_layout: None,
            website_check_targets: None,
            floating_window: false,
            floating_window_x: None,
            floating_window_y: None,
        };
        write_shell_state(&path, &state).unwrap();
        let loaded = read_shell_state(&path);
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.palette, "indigo");
        assert_eq!(loaded.last_entry, "proxies");
        assert_eq!(loaded.width, 1024.0);
        assert_eq!(loaded.close_to_tray, false);
        assert_eq!(loaded.silent_start, true);
        assert!(loaded.release_ui_on_close);
        assert!(loaded.auto_exit_ip);
        assert!(loaded.traffic_history);
        assert!(loaded.show_tray_speed);
        assert!(loaded.exit_ip_details);
        assert!(loaded.insecure_node_marks);
        assert!(loaded.traffic_insights);
        assert!(loaded.home_today_usage);
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.hotkeys.get("proxy").map(String::as_str), Some("Ctrl+Alt+P"));
        // Saved as typed, trimmed, with spaces inside the password kept.
        assert_eq!(loaded.webdav_url, "https://dav.example.com/remote.php/dav/files/me");
        assert_eq!(loaded.webdav_user, "me");
        assert_eq!(loaded.webdav_password, "p a s s");
        assert_eq!(read_shell_state(Path::new("/missing/billow-shell-state.json")).last_entry, "home");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_backup_applies_app_settings_and_keeps_what_it_leaves_out() {
        let current = ShellState {
            width: 1280.0,
            height: 800.0,
            last_entry: "logs".to_string(),
            // This machine has both switches off and one shortcut bound; the
            // backup turns the switches on and binds another action.
            release_ui_on_close: false,
            auto_exit_ip: false,
            hotkeys: [("tun".to_string(), "Ctrl+Alt+T".to_string())].into_iter().collect(),
            webdav_url: "https://dav.example.com/billow/".to_string(),
            webdav_user: "me".to_string(),
            webdav_password: "secret".to_string(),
            ..ShellState::default()
        };
        let backup: ShellBackup = serde_json::from_str(
            r#"{"theme":"dark","close_to_tray":false,"silent_start":true,"release_ui_on_close":true,"language":"en","auto_exit_ip":true,"hotkeys":{"proxy":"Ctrl+Alt+P"},"traffic_history":true,"show_tray_speed":true}"#,
        )
        .unwrap();
        let restored = backup.apply(&current);
        assert_eq!(restored.theme, "dark");
        assert!(!restored.close_to_tray);
        assert!(restored.silent_start);
        assert_eq!(restored.language, "en");
        // Every behaviour switch travels with the backup (R38, R40, R43, R44, R3).
        assert!(restored.release_ui_on_close);
        assert!(restored.auto_exit_ip);
        assert!(restored.traffic_history, "the recording switch is an app setting (R43)");
        assert!(restored.show_tray_speed);
        // The same-platform restore takes the file's bindings; only a file from
        // the other platform keeps this machine's (R39, backup::merge_platform).
        assert_eq!(restored.hotkeys, backup.hotkeys);
        assert_eq!(restored.hotkeys.get("proxy").map(String::as_str), Some("Ctrl+Alt+P"));
        // Excluded from every backup: window size, current page and WebDAV credentials.
        assert_eq!(restored.width, 1280.0);
        assert_eq!(restored.height, 800.0);
        assert_eq!(restored.last_entry, "logs");
        assert_eq!(restored.webdav_url, "https://dav.example.com/billow/");
        assert_eq!(restored.webdav_password, "secret");

        // Export -> clear -> import brings every switch and shortcut back.
        let reimported = ShellBackup::of(&restored).apply(&ShellState::default());
        assert!(reimported.release_ui_on_close);
        assert!(reimported.auto_exit_ip);
        assert!(reimported.traffic_history);
        assert!(reimported.show_tray_speed);
        assert_eq!(reimported.hotkeys, backup.hotkeys);
        assert_eq!(reimported.theme, "dark");

        // Unknown values fall back like every other stored preference.
        let odd: ShellBackup =
            serde_json::from_str(r#"{"theme":"blue","language":"fr"}"#).unwrap();
        assert_eq!(odd.apply(&current).theme, "system");
        assert_eq!(odd.apply(&current).language, "system");
        assert!(odd.close_to_tray, "an omitted flag keeps its default");
        // A backup written before the switches and shortcuts existed brings
        // none of them: recording stays off and the local bindings are gone
        // instead of silently keeping another machine's.
        let switched = ShellState {
            release_ui_on_close: true,
            auto_exit_ip: true,
            traffic_history: true,
            show_tray_speed: true,
            hotkeys: [("tun".to_string(), "Ctrl+Alt+T".to_string())].into_iter().collect(),
            ..current.clone()
        };
        assert!(!odd.apply(&switched).release_ui_on_close);
        assert!(!odd.apply(&switched).auto_exit_ip);
        assert!(!odd.apply(&switched).traffic_history);
        assert!(!odd.apply(&switched).show_tray_speed);
        assert!(odd.apply(&switched).hotkeys.is_empty());
        assert_eq!(ShellBackup::of(&current).theme, "system");
    }

    #[test]
    fn export_clear_import_restores_shortcuts_and_the_recording_switch() {
        let state = ShellState {
            hotkeys: [
                ("proxy".to_string(), "Ctrl+Alt+P".to_string()),
                ("tun".to_string(), "Ctrl+Alt+T".to_string()),
            ]
            .into_iter()
            .collect(),
            traffic_history: true,
            ..ShellState::default()
        };
        let text = serde_json::to_string(&ShellBackup::of(&state)).unwrap();
        // The switch travels; the history rows (and their file) do not.
        assert!(text.contains("\"traffic_history\":true"), "{text}");
        assert!(!text.contains("traffic-history"), "{text}");
        assert!(!text.contains("entries"), "{text}");

        let restored = serde_json::from_str::<ShellBackup>(&text)
            .unwrap()
            .apply(&ShellState::default());
        assert!(restored.traffic_history);
        assert_eq!(restored.hotkeys, state.hotkeys);
    }

    #[test]
    fn package_window_is_named_billow_and_matches_default_size() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["productName"], "Billow");
        assert_eq!(config["app"]["windows"][0]["title"], "Billow");
        assert_eq!(config["app"]["windows"][0]["width"], DEFAULT_WIDTH);
        assert_eq!(config["app"]["windows"][0]["height"], DEFAULT_HEIGHT);
        let license = config["bundle"]["license"].as_str().unwrap();
        assert!(license.contains("GPL-3"));
        let description = config["bundle"]["longDescription"].as_str().unwrap();
        assert!(description.contains("Billow"));
        assert!(description.contains("GPL-3"));
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let permissions = capability["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item.as_str())
            .collect::<Vec<_>>();
        assert!(permissions.contains(&"allow-shell-state"));
        assert!(permissions.contains(&"allow-set-theme"));
        assert!(permissions.contains(&"allow-set-palette"));
        assert!(permissions.contains(&"allow-set-language"));
        assert!(permissions.contains(&"allow-set-last-entry"));
        // Exit IP lookup and its opt-in (R40) must stay reachable from the window.
        assert!(permissions.contains(&"allow-exit-ip"));
        assert!(permissions.contains(&"allow-set-exit-ip-auto"));
        // Traffic history and its switch (R43) are reachable from the window too.
        assert!(permissions.contains(&"allow-traffic-history"));
        assert!(permissions.contains(&"allow-set-traffic-history"));
        assert!(permissions.contains(&"allow-clear-traffic-history"));
        // Each capability entry also needs its permission definition, or the
        // command silently drops out of the window.
        assert!(include_str!("../permissions/app.toml").contains("identifier = \"allow-exit-ip\""));
        assert!(
            include_str!("../permissions/shell.toml").contains("identifier = \"allow-set-palette\"")
        );
        assert!(
            include_str!("../permissions/shell.toml").contains("identifier = \"allow-set-exit-ip-auto\"")
        );
        assert!(
            include_str!("../permissions/traffic.toml").contains("identifier = \"allow-traffic-history\"")
        );
    }

    #[test]
    fn resolve_palette_accepts_known_palettes_and_falls_back_to_sapphire() {
        for known in ["sapphire", "teal", "indigo", "terracotta", "berry", "graphite", "newyear"] {
            assert_eq!(resolve_palette(known), known);
        }
        assert_eq!(resolve_palette(""), "sapphire");
        assert_eq!(resolve_palette("neon"), "sapphire");

        // Older backups without `palette` default cleanly to `sapphire`.
        let legacy: ShellBackup = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(legacy.palette, "sapphire");
        assert_eq!(legacy.apply(&ShellState::default()).palette, "sapphire");

        // Known palettes (including `newyear`) survive export/import; unknown values fall back to `sapphire`.
        for expected in ["indigo", "newyear"] {
            let state = ShellState {
                palette: expected.to_string(),
                ..ShellState::default()
            };
            let encoded = serde_json::to_string(&ShellBackup::of(&state)).unwrap();
            let restored = serde_json::from_str::<ShellBackup>(&encoded)
                .unwrap()
                .apply(&ShellState::default());
            assert_eq!(restored.palette, expected);
        }

        let state = ShellState {
            palette: "newyear".to_string(),
            ..ShellState::default()
        };
        let invalid: ShellBackup = serde_json::from_str(r#"{"palette":"rainbow"}"#).unwrap();
        assert_eq!(invalid.apply(&state).palette, "sapphire");
    }

    #[test]
    fn show_tray_speed_defaults_off_and_round_trips_in_state_and_backup() {
        let defaults = ShellState::default();
        assert!(!defaults.show_tray_speed);
        assert!(!ShellBackup::default().show_tray_speed);

        let enabled = ShellState { show_tray_speed: true, ..defaults };
        let encoded = serde_json::to_string(&ShellBackup::of(&enabled)).unwrap();
        assert!(encoded.contains("\"show_tray_speed\":true"), "{encoded}");
        let restored = serde_json::from_str::<ShellBackup>(&encoded)
            .unwrap()
            .apply(&ShellState::default());
        assert!(restored.show_tray_speed);

        let legacy: ShellBackup = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert!(!legacy.show_tray_speed);
        assert!(!legacy.apply(&enabled).show_tray_speed);
    }

    #[test]
    fn favorites_pinned_groups_wifi_scene_and_sync_fields_normalize_and_backup_cleanly() {
        let mut raw = ShellState::default();
        raw.favorite_nodes.insert(
            "Proxy".into(),
            vec!["HK-01".into(), "HK-01".into(), "".into(), "JP-01".into()],
        );
        raw.home_pinned_groups = vec!["Proxy".into(), "Proxy".into(), "Media".into()];
        raw.wifi_scene = WifiSceneSettings {
            enabled: true,
            trusted_ssids: vec![" Home ".into(), "Home".into(), "".into()],
            action: WifiSceneAction::Disconnect,
            ..Default::default()
        };
        raw.webdav_auto_sync = true;
        raw.webdav_sync_interval_mins = 99; // invalid -> fallback 15
        raw.webdav_sync_max_remote = 50; // clamped -> 30
        raw.webdav_sync_encrypted = true;

        let normalized = normalize(raw);
        assert_eq!(normalized.favorite_nodes["Proxy"], vec!["HK-01", "JP-01"]);
        assert_eq!(normalized.home_pinned_groups, vec!["Proxy", "Media"]);
        assert_eq!(normalized.wifi_scene.trusted_ssids, vec!["Home"]);
        assert_eq!(normalized.webdav_sync_interval_mins, 15);
        assert_eq!(normalized.webdav_sync_max_remote, 30);

        // Backup carries favorites, pinned groups and wifi_scene, but leaves machine-local sync switches out.
        let backup = ShellBackup::of(&normalized);
        let json = serde_json::to_string(&backup).unwrap();
        assert!(!json.contains("webdav_auto_sync"), "{json}");
        assert!(!json.contains("webdav_sync_encrypted"), "{json}");

        let target = ShellState {
            webdav_auto_sync: false,
            webdav_sync_interval_mins: 5,
            webdav_sync_max_remote: 6,
            webdav_sync_encrypted: false,
            ..ShellState::default()
        };
        let restored = serde_json::from_str::<ShellBackup>(&json)
            .unwrap()
            .apply(&target);
        assert_eq!(restored.favorite_nodes["Proxy"], vec!["HK-01", "JP-01"]);
        assert_eq!(restored.home_pinned_groups, vec!["Proxy", "Media"]);
        assert!(restored.wifi_scene.enabled);
        assert_eq!(restored.wifi_scene.action, WifiSceneAction::Disconnect);
        assert!(!restored.webdav_auto_sync);
        assert_eq!(restored.webdav_sync_interval_mins, 5);
        assert_eq!(restored.webdav_sync_max_remote, 6);
        assert!(!restored.webdav_sync_encrypted);
    }

    #[test]
    fn home_and_statistics_start_on_for_new_installations_and_keep_a_saved_choice() {
        let switches = |state: &ShellState| {
            [state.auto_exit_ip, state.exit_ip_details, state.traffic_history, state.traffic_insights, state.home_today_usage]
        };
        let (dir, path) = temporary_file("stats-default");
        let fresh = read_shell_state(&path);
        assert_eq!(switches(&fresh), [true; 5]);
        // Files written before the change keep what they say, and missing fields stay off.
        fs::write(&path, r#"{"theme":"dark","traffic_history":false}"#).unwrap();
        assert_eq!(switches(&read_shell_state(&path)), [false; 5]);
        // The same goes for an older backup, even when restored on a new installation.
        let backup: ShellBackup = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(switches(&backup.apply(&fresh)), [false; 5]);
        write_shell_state(&path, &ShellState { auto_exit_ip: false, ..fresh }).unwrap();
        assert_eq!(switches(&read_shell_state(&path)), [false, true, true, true, true]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn switches_missing_from_older_files_stay_off_and_travel_with_backups() {
        // Older state / backup files carry none of the new switches (R9).
        let legacy: ShellState = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert!(!legacy.exit_ip_details);
        assert!(!legacy.insecure_node_marks);
        assert!(!legacy.traffic_insights);
        assert!(!legacy.home_today_usage);
        let legacy_backup: ShellBackup = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert!(!legacy_backup.exit_ip_details);
        assert!(!legacy_backup.traffic_insights);

        let enabled = ShellState {
            exit_ip_details: true,
            insecure_node_marks: true,
            traffic_insights: true,
            home_today_usage: true,
            ..ShellState::default()
        };
        let text = serde_json::to_string(&ShellBackup::of(&enabled)).unwrap();
        // Only the switch travels; insight rows live in their own file.
        assert!(text.contains("\"traffic_insights\":true"), "{text}");
        assert!(!text.contains("traffic-insights"), "{text}");
        let restored = serde_json::from_str::<ShellBackup>(&text)
            .unwrap()
            .apply(&ShellState::default());
        assert!(restored.exit_ip_details);
        assert!(restored.insecure_node_marks);
        assert!(restored.traffic_insights);
        assert!(restored.home_today_usage);
        // A backup from before the switches existed turns them off again.
        let cleared = legacy_backup.apply(&enabled);
        assert!(!cleared.exit_ip_details && !cleared.insecure_node_marks);
        assert!(!cleared.traffic_insights && !cleared.home_today_usage);
    }

    #[test]
    fn wifi_scene_migrates_legacy_trusted_ssids_and_normalizes_multi_rules() {
        // Legacy JSON without `rules` migrates seamlessly.
        let legacy: WifiSceneSettings = serde_json::from_str::<WifiSceneSettings>(
            r#"{"enabled":true,"trusted_ssids":[" Home ","Home"],"action":"direct"}"#,
        )
        .unwrap()
        .normalized();
        assert_eq!(legacy.rules.len(), 1);
        assert_eq!(legacy.rules[0].id, "legacy-trusted-wifi");
        assert_eq!(legacy.rules[0].condition, SceneConditionKind::WifiSsid);
        assert_eq!(legacy.rules[0].ssids, vec!["Home"]);
        assert_eq!(legacy.rules[0].actions.mode.as_deref(), Some("direct"));
        assert!(!legacy.rules[0].actions.disconnect);

        // Explicit `rules: []` clears rules and mirrored `trusted_ssids` without
        // resurrecting `legacy-trusted-wifi`.
        let cleared: WifiSceneSettings = serde_json::from_str::<WifiSceneSettings>(
            r#"{"enabled":true,"trusted_ssids":["Home"],"action":"direct","rules":[]}"#,
        )
        .unwrap()
        .normalized();
        assert!(cleared.rules.is_empty());
        assert!(cleared.trusted_ssids.is_empty());
        assert_eq!(
            cleared,
            WifiSceneSettings {
                enabled: true,
                trusted_ssids: vec![],
                action: WifiSceneAction::Direct,
                rules: vec![],
                ..Default::default()
            }
        );

        // Multi-rule normalization cleans modes, strips SSIDs on non-Wi-Fi rules, dedups IDs.
        let multi = WifiSceneSettings {
            enabled: true,
            trusted_ssids: vec![],
            action: WifiSceneAction::Direct,
            rules: vec![
                SceneRule {
                    id: "".into(),
                    name: "  Office  ".into(),
                    enabled: true,
                    condition: SceneConditionKind::WifiSsid,
                    ssids: vec!["Corp".into(), "Corp".into(), " ".into()],
                    actions: SceneRuleActions {
                        profile_id: Some(" p-work ".into()),
                        mode: Some("RULE".into()),
                        node_selections: vec![
                            SceneNodeSelection { group: "Proxy".into(), node: "SG-01".into() },
                            SceneNodeSelection { group: "Proxy".into(), node: "US-01".into() },
                        ],
                        disconnect: false,
                    },
                    ..Default::default()
                },
                SceneRule {
                    id: "rule-1".into(),
                    name: "Mobile".into(),
                    enabled: true,
                    condition: SceneConditionKind::Cellular,
                    ssids: vec!["ShouldBeStripped".into()],
                    actions: SceneRuleActions {
                        mode: Some("invalid-mode".into()),
                        disconnect: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
        .normalized();
        assert_eq!(multi.rules.len(), 2);
        assert_eq!(multi.rules[0].id, "rule-1");
        assert_eq!(multi.rules[0].name, "Office");
        assert_eq!(multi.rules[0].ssids, vec!["Corp"]);
        assert_eq!(multi.rules[0].actions.profile_id.as_deref(), Some("p-work"));
        assert_eq!(multi.rules[0].actions.mode.as_deref(), Some("rule"));
        assert_eq!(multi.rules[0].actions.node_selections.len(), 1);
        assert_eq!(multi.rules[1].id, "rule-2");
        assert!(multi.rules[1].ssids.is_empty());
        assert_eq!(multi.rules[1].actions.mode, None);
        assert!(multi.rules[1].actions.disconnect);
        assert_eq!(multi.trusted_ssids, vec!["Corp"]);
    }

    #[test]
    fn home_layout_and_website_targets_normalize_and_preserve_legacy_compatibility() {
        // Legacy JSON missing new fields deserializes cleanly without errors.
        let legacy_state: ShellState = serde_json::from_str(r#"{"theme":"dark","auto_exit_ip":false,"home_today_usage":true}"#).unwrap();
        assert_eq!(legacy_state.home_layout, None);
        assert_eq!(legacy_state.website_check_targets, None);
        assert!(!legacy_state.floating_window);
        assert_eq!(legacy_state.floating_window_x, None);
        assert_eq!(legacy_state.floating_window_y, None);
        let eff_layout = legacy_state.effective_home_layout();
        assert_eq!(eff_layout.order.len(), HOME_LAYOUT_MODULES.len());
        assert!(eff_layout.is_hidden("exit_ip"));
        assert!(!eff_layout.is_hidden("today_usage"));
        assert_eq!(legacy_state.effective_website_check_targets().len(), 5);

        let legacy_backup: ShellBackup = serde_json::from_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(legacy_backup.home_layout, None);
        assert_eq!(legacy_backup.website_check_targets, None);
        assert!(!legacy_backup.floating_window);

        // Layout normalization filters unknown IDs, deduplicates, appends missing IDs, and reconciles flags.
        let layout = HomeLayoutConfig {
            order: vec!["websites".into(), "unknown".into(), "websites".into(), "groups".into()],
            hidden: vec!["plan".into(), "plan".into(), "bogus".into()],
        }
        .sync_flags(true, false);
        assert_eq!(layout.order[0], "websites");
        assert_eq!(layout.order[1], "groups");
        assert_eq!(layout.order.len(), HOME_LAYOUT_MODULES.len());
        assert!(layout.is_hidden("plan"));
        assert!(layout.is_hidden("today_usage"));
        assert!(!layout.is_hidden("exit_ip"));

        // Website target cleaning rejects invalid URLs, deduplicates URLs/IDs, fills fallback names, and caps at 12.
        let mut raw_targets = vec![
            WebsiteCheckTarget { id: "g".into(), name: "Google".into(), url: "https://google.com".into() },
            WebsiteCheckTarget { id: "g".into(), name: "".into(), url: "https://example.org/ping".into() },
            WebsiteCheckTarget { id: "dup".into(), name: "Dup".into(), url: "HTTPS://GOOGLE.COM".into() },
            WebsiteCheckTarget { id: "bad1".into(), name: "Bad".into(), url: "javascript:alert(1)".into() },
            WebsiteCheckTarget { id: "bad2".into(), name: "Bad2".into(), url: "http:///no-host".into() },
        ];
        for i in 0..15 {
            raw_targets.push(WebsiteCheckTarget {
                id: format!("extra-{i}"),
                name: format!("Site {i}"),
                url: format!("https://site{i}.example.com"),
            });
        }
        let cleaned = clean_website_check_targets(&raw_targets);
        assert_eq!(cleaned.len(), MAX_WEBSITE_CHECK_TARGETS);
        assert_eq!(cleaned[0].id, "g");
        assert_eq!(cleaned[1].name, "example.org");
        assert_ne!(cleaned[1].id, "g");

        // Backup round-trip keeps portable layout/targets and keeps machine-local floating coords local.
        let mut current = ShellState::default();
        current.floating_window_x = Some(320.0);
        current.floating_window_y = Some(180.0);
        let mut source = ShellState::default();
        source.home_layout = Some(layout.clone());
        source.auto_exit_ip = true;
        source.home_today_usage = false;
        source.website_check_targets = Some(cleaned[..2].to_vec());
        source.floating_window = true;
        source.floating_window_x = Some(999.0);
        let backup = ShellBackup::of(&source);
        let restored = backup.apply(&current);
        assert_eq!(restored.home_layout, Some(layout));
        assert_eq!(restored.website_check_targets.as_ref().map(Vec::len), Some(2));
        assert!(restored.floating_window);
        assert_eq!(restored.floating_window_x, Some(320.0));
        assert_eq!(restored.floating_window_y, Some(180.0));
    }

    #[test]
    fn clamp_floating_position_handles_multi_monitor_edges_and_offscreen_reset() {
        let primary = MonitorRect { x: 0.0, y: 0.0, width: 1920.0, height: 1080.0 };
        let left = MonitorRect { x: -1920.0, y: 0.0, width: 1920.0, height: 1080.0 };
        let monitors = [primary, left];

        // Normal coordinate on primary monitor stays intact.
        assert_eq!(
            clamp_floating_position(Some((500.0, 200.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &monitors, Some(primary)),
            (500.0, 200.0)
        );

        // Negative coordinate on a left secondary monitor stays intact.
        assert_eq!(
            clamp_floating_position(Some((-600.0, 300.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &monitors, Some(primary)),
            (-600.0, 300.0)
        );

        // Partially clipping right/bottom edge clamps cleanly inside the monitor.
        assert_eq!(
            clamp_floating_position(Some((1860.0, 1060.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &monitors, Some(primary)),
            (1920.0 - FLOATING_WIDTH, 1080.0 - FLOATING_HEIGHT)
        );

        // Wildly off-screen corrupted coordinate `(-5000, -5000)` resets to primary bottom-right safe corner.
        let expected_corner = (
            1920.0 - FLOATING_WIDTH - FLOATING_MARGIN,
            1080.0 - FLOATING_HEIGHT - FLOATING_MARGIN,
        );
        assert_eq!(
            clamp_floating_position(Some((-5000.0, -5000.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &monitors, Some(primary)),
            expected_corner
        );

        // Unplugged monitor coordinate resets to primary safe corner.
        assert_eq!(
            clamp_floating_position(Some((2500.0, 200.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &[primary], Some(primary)),
            expected_corner
        );

        // Missing or NaN coordinates reset to primary safe corner.
        assert_eq!(
            clamp_floating_position(None, FLOATING_WIDTH, FLOATING_HEIGHT, &monitors, Some(primary)),
            expected_corner
        );
        assert_eq!(
            clamp_floating_position(Some((f64::NAN, 100.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &monitors, Some(primary)),
            expected_corner
        );

        // No monitors available falls back to safe margin.
        assert_eq!(
            clamp_floating_position(Some((-5000.0, -5000.0)), FLOATING_WIDTH, FLOATING_HEIGHT, &[], None),
            (FLOATING_MARGIN, FLOATING_MARGIN)
        );
    }

    #[test]
    fn reclamp_floating_decision_handles_scale_resolution_and_missing_geometry() {
        let primary_hd = MonitorRect { x: 0.0, y: 0.0, width: 1920.0, height: 1080.0 };
        let primary_scaled = MonitorRect { x: 0.0, y: 0.0, width: 1280.0, height: 720.0 };

        // Still inside bounds after scale change (or sub-pixel drift < 1px) -> no move.
        assert_eq!(
            reclamp_floating_decision(
                Some((400.0, 200.0)),
                Some((400.0, 200.0)),
                FLOATING_WIDTH,
                FLOATING_HEIGHT,
                &[primary_scaled],
                Some(primary_scaled),
            ),
            None
        );

        // Resolution/DPI change shrinks logical area so previous right-bottom position is off-screen -> resets to safe corner.
        let expected_scaled_corner = (
            1280.0 - FLOATING_WIDTH - FLOATING_MARGIN,
            720.0 - FLOATING_HEIGHT - FLOATING_MARGIN,
        );
        assert_eq!(
            reclamp_floating_decision(
                Some((1700.0, 980.0)),
                Some((1700.0, 980.0)),
                FLOATING_WIDTH,
                FLOATING_HEIGHT,
                &[primary_scaled],
                Some(primary_scaled),
            ),
            Some(expected_scaled_corner)
        );

        // Partially clipping right edge after resolution shrink -> clamps cleanly inside edge.
        assert_eq!(
            reclamp_floating_decision(
                Some((1220.0, 690.0)),
                None,
                FLOATING_WIDTH,
                FLOATING_HEIGHT,
                &[primary_scaled],
                Some(primary_scaled),
            ),
            Some((1280.0 - FLOATING_WIDTH, 720.0 - FLOATING_HEIGHT))
        );

        // Missing live outer_position falls back to corrupted saved coords and repairs them.
        assert_eq!(
            reclamp_floating_decision(
                None,
                Some((-5000.0, -5000.0)),
                FLOATING_WIDTH,
                FLOATING_HEIGHT,
                &[primary_hd],
                Some(primary_hd),
            ),
            Some((
                1920.0 - FLOATING_WIDTH - FLOATING_MARGIN,
                1080.0 - FLOATING_HEIGHT - FLOATING_MARGIN,
            ))
        );

        // No monitor geometry available (e.g. Wayland or display hotplug transient) -> do not jump window.
        assert_eq!(
            reclamp_floating_decision(
                Some((500.0, 300.0)),
                Some((500.0, 300.0)),
                FLOATING_WIDTH,
                FLOATING_HEIGHT,
                &[],
                None,
            ),
            None
        );
    }

    #[test]
    fn r7_multi_condition_scene_rules_and_lan_guard_normalize_and_round_trip() {
        let settings = WifiSceneSettings {
            enabled: true,
            rules: vec![
                SceneRule {
                    id: "gw".into(),
                    name: "Corp GW".into(),
                    enabled: true,
                    condition: SceneConditionKind::Ipv4Gateway,
                    values: vec!["10.0.0.1".into(), "0.0.0.0".into(), "bad".into(), "10.0.0.1".into()],
                    actions: SceneRuleActions { mode: Some("direct".into()), ..Default::default() },
                    ..Default::default()
                },
                SceneRule {
                    id: "cidr".into(),
                    name: "Office Subnet".into(),
                    enabled: true,
                    condition: SceneConditionKind::LocalCidr,
                    values: vec!["192.168.10.55/24".into(), "192.168.10.1/24".into(), "bad/99".into()],
                    actions: SceneRuleActions { mode: Some("rule".into()), ..Default::default() },
                    ..Default::default()
                },
                SceneRule {
                    id: "iface".into(),
                    name: "Corp VPN".into(),
                    enabled: true,
                    condition: SceneConditionKind::InterfaceName,
                    values: vec![" WireGuard ".into(), "wireguard".into(), "".into()],
                    interface_match_mode: InterfaceMatchMode::Exact,
                    actions: SceneRuleActions { mode: Some("direct".into()), ..Default::default() },
                    ..Default::default()
                },
                SceneRule {
                    id: "dns".into(),
                    name: "Corp DNS".into(),
                    enabled: true,
                    condition: SceneConditionKind::DnsSuffix,
                    values: vec![".Corp.Example.COM.".into(), "corp.example.com".into(), "bad..host".into()],
                    actions: SceneRuleActions { mode: Some("rule".into()), ..Default::default() },
                    ..Default::default()
                },
                SceneRule {
                    id: "win-cat".into(),
                    name: "Domain Net".into(),
                    enabled: true,
                    condition: SceneConditionKind::WindowsNetworkCategory,
                    values: vec!["DOMAIN".into(), "domain_authenticated".into(), "bogus".into()],
                    actions: SceneRuleActions { mode: Some("direct".into()), ..Default::default() },
                    ..Default::default()
                },
                SceneRule {
                    id: "combo".into(),
                    name: "Combo".into(),
                    enabled: true,
                    condition: SceneConditionKind::Composite,
                    conditions: vec![
                        SceneMatchCondition {
                            kind: SceneConditionKind::Ipv4Gateway,
                            values: vec!["10.10.0.1".into()],
                            ..Default::default()
                        },
                        SceneMatchCondition {
                            kind: SceneConditionKind::Composite, // nested composite dropped
                            values: vec![],
                            ..Default::default()
                        },
                        SceneMatchCondition {
                            kind: SceneConditionKind::DnsSuffix,
                            values: vec!["internal.lan".into()],
                            ..Default::default()
                        },
                    ],
                    match_all: false,
                    actions: SceneRuleActions { disconnect: true, ..Default::default() },
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
        .normalized();

        assert_eq!(settings.rules[0].values, vec!["10.0.0.1"]);
        assert_eq!(settings.rules[1].values, vec!["192.168.10.0/24"]);
        assert_eq!(settings.rules[2].values, vec!["WireGuard"]);
        assert_eq!(settings.rules[2].interface_match_mode, InterfaceMatchMode::Exact);
        assert_eq!(settings.rules[3].values, vec!["corp.example.com"]);
        assert_eq!(settings.rules[4].values, vec!["domain"]);
        assert_eq!(settings.rules[5].conditions.len(), 2);
        assert!(!settings.rules[5].match_all);
        assert!(settings.has_any_enabled_rule());

        // LanGuardSettings defaults off, normalizes, and round-trips through ShellBackup.
        let mut state = ShellState::default();
        assert!(!state.lan_guard.enabled);
        assert_eq!(state.lan_guard.policy, LanGuardPolicy::PublicOnly);
        state.lan_guard = LanGuardSettings {
            enabled: true,
            policy: LanGuardPolicy::TrustedOnly,
            trusted_ssids: vec![" Home ".into(), "Home".into()],
            trusted_gateways: vec!["192.168.1.1".into(), "0.0.0.0".into()],
            trusted_cidrs: vec!["192.168.1.99/24".into()],
            trusted_interfaces: vec!["Ethernet".into()],
            trusted_dns_suffixes: vec![".Home.LAN.".into()],
            allow_private_and_domain: true,
        };
        let norm = normalize(state);
        assert_eq!(norm.lan_guard.trusted_ssids, vec!["Home"]);
        assert_eq!(norm.lan_guard.trusted_gateways, vec!["192.168.1.1"]);
        assert_eq!(norm.lan_guard.trusted_cidrs, vec!["192.168.1.0/24"]);
        assert_eq!(norm.lan_guard.trusted_dns_suffixes, vec!["home.lan"]);

        let encoded = serde_json::to_string(&ShellBackup::of(&norm)).unwrap();
        let restored = serde_json::from_str::<ShellBackup>(&encoded)
            .unwrap()
            .apply(&ShellState::default());
        assert_eq!(restored.lan_guard, norm.lan_guard);
    }
}
