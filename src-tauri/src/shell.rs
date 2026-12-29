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

/// Trigger condition of a scene rule (R11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SceneConditionKind {
    #[default]
    WifiSsid,
    Cellular,
    Wired,
    DefaultFallback,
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

/// One ordered network-scene automation rule (R11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub condition: SceneConditionKind,
    #[serde(default)]
    pub ssids: Vec<String>,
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

fn clean_ssid_list(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    items
        .into_iter()
        .map(|raw| clean_field(&raw, 64, true))
        .filter(|ssid| !ssid.is_empty() && seen.insert(ssid.clone()))
        .take(MAX_TRUSTED_SSIDS)
        .collect()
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
            rule.ssids = if rule.condition == SceneConditionKind::WifiSsid {
                clean_ssid_list(rule.ssids)
            } else {
                Vec::new()
            };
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
            rule.enabled
                && !rule.actions.is_empty()
                && (rule.condition != SceneConditionKind::WifiSsid || !rule.ssids.is_empty())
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
            webdav_auto_sync: false,
            webdav_sync_interval_mins: DEFAULT_SYNC_INTERVAL_MINS,
            webdav_sync_max_remote: DEFAULT_SYNC_MAX_REMOTE,
            webdav_sync_encrypted: false,
            exit_ip_details: true,
            insecure_node_marks: false,
            traffic_insights: true,
            home_today_usage: true,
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
    /// Exit IP details opt-in (R3).
    pub exit_ip_details: bool,
    /// Insecure node marks opt-in (R4).
    pub insecure_node_marks: bool,
    /// The traffic-insights switch, never its data (R7).
    pub traffic_insights: bool,
    /// Home "today's usage" card opt-in (R7).
    pub home_today_usage: bool,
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
            exit_ip_details: false,
            insecure_node_marks: false,
            traffic_insights: false,
            home_today_usage: false,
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
            exit_ip_details: state.exit_ip_details,
            insecure_node_marks: state.insecure_node_marks,
            traffic_insights: state.traffic_insights,
            home_today_usage: state.home_today_usage,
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
            exit_ip_details: self.exit_ip_details,
            insecure_node_marks: self.insecure_node_marks,
            traffic_insights: self.traffic_insights,
            home_today_usage: self.home_today_usage,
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
    state.wifi_scene = state.wifi_scene.normalized();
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
            webdav_auto_sync: true,
            webdav_sync_interval_mins: 30,
            webdav_sync_max_remote: 15,
            webdav_sync_encrypted: true,
            exit_ip_details: true,
            insecure_node_marks: true,
            traffic_insights: true,
            home_today_usage: true,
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
        for known in ["sapphire", "teal", "indigo", "terracotta", "berry", "graphite"] {
            assert_eq!(resolve_palette(known), known);
        }
        assert_eq!(resolve_palette(""), "sapphire");
        assert_eq!(resolve_palette("neon"), "sapphire");

        // Older backups without `palette` default cleanly to `sapphire`.
        let legacy: ShellBackup = serde_json::from_str(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(legacy.palette, "sapphire");
        assert_eq!(legacy.apply(&ShellState::default()).palette, "sapphire");

        // Known palettes survive export/import; unknown values fall back to `sapphire`.
        let state = ShellState {
            palette: "indigo".to_string(),
            ..ShellState::default()
        };
        let encoded = serde_json::to_string(&ShellBackup::of(&state)).unwrap();
        let restored = serde_json::from_str::<ShellBackup>(&encoded)
            .unwrap()
            .apply(&ShellState::default());
        assert_eq!(restored.palette, "indigo");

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
}
