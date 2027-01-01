//! Custom local proxy inbounds (up to 16) and WSL 2 dedicated mixed channel
//! validation, runtime LAN Exposure Guard narrowing, and `listeners`/`sub-rules`
//! compilation for both Billow Rust and Mihomo kernels (R4, R5, R7).

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use serde_yaml::Value;

use crate::engine::Engine;

/// Maximum number of user-defined custom local proxy inbounds (R4).
pub const MAX_CUSTOM_INBOUNDS: usize = 16;
/// Canonical inbound name for WSL 2 traffic attribution (R5).
pub const WSL_INBOUND_NAME: &str = "WSL 代理";
pub const DEFAULT_WSL_PORT: u16 = 7898;

fn default_true() -> bool {
    true
}

/// Supported protocols for custom local proxy inbounds (R4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CustomInboundProtocol {
    #[default]
    Mixed,
    Socks5,
    Http,
}

impl CustomInboundProtocol {
    pub fn as_kernel_type(self) -> &'static str {
        match self {
            Self::Mixed => "mixed",
            Self::Socks5 => "socks",
            Self::Http => "http",
        }
    }

    pub fn url_scheme(self) -> &'static str {
        match self {
            Self::Mixed | Self::Http => "http",
            Self::Socks5 => "socks5",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mixed => "Mixed",
            Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
        }
    }

    pub fn supports_udp(self) -> bool {
        matches!(self, Self::Mixed | Self::Socks5)
    }
}

/// Outbound target kind for a custom local proxy inbound (R4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomInboundTargetType {
    #[default]
    Default,
    Group,
    Node,
    Direct,
}

/// One user-configured custom local proxy inbound (R4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomInbound {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub protocol: CustomInboundProtocol,
    pub port: u16,
    /// When `false`, listens on `127.0.0.1`. When `true`, listens on `listen` or `0.0.0.0`
    /// unless narrowed to `127.0.0.1` at runtime by LAN Exposure Guard (R7).
    #[serde(default)]
    pub allow_lan: bool,
    /// Optional explicit listen IP; empty uses `127.0.0.1` / `0.0.0.0` according to `allow_lan`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub listen: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default = "default_true")]
    pub udp: bool,
    #[serde(default = "default_true")]
    pub bypass_lan: bool,
    pub target_type: CustomInboundTargetType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default = "default_true")]
    pub fail_closed: bool,
}

impl Default for CustomInbound {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            protocol: CustomInboundProtocol::Mixed,
            port: 0,
            allow_lan: false,
            listen: String::new(),
            username: None,
            password: None,
            udp: true,
            bypass_lan: true,
            target_type: CustomInboundTargetType::Default,
            target: None,
            fail_closed: true,
        }
    }
}

impl CustomInbound {
    pub fn normalized(mut self) -> Self {
        self.id = clean_field(&self.id, 64);
        self.name = clean_field(&self.name, 64);
        self.listen = self
            .listen
            .trim()
            .chars()
            .filter(|ch| !ch.is_control() && !ch.is_whitespace())
            .take(64)
            .collect();
        self.username = self
            .username
            .map(|u| clean_field(&u, 128))
            .filter(|u| !u.is_empty());
        self.password = self
            .password
            .map(|p| {
                p.chars()
                    .filter(|ch| !ch.is_control())
                    .take(256)
                    .collect::<String>()
            })
            .filter(|p| !p.is_empty());
        self.target = self
            .target
            .map(|t| clean_field(&t, 128))
            .filter(|t| !t.is_empty());
        if matches!(
            self.target_type,
            CustomInboundTargetType::Default | CustomInboundTargetType::Direct
        ) {
            self.target = None;
        }
        if !self.protocol.supports_udp() {
            self.udp = false;
        }
        self
    }

    /// Computes the pure runtime listen address honoring LAN Exposure Guard narrowing
    /// without mutating the persisted `allow_lan` or `listen` fields (R7).
    pub fn effective_listen(&self, lan_narrowed: bool) -> String {
        if lan_narrowed || !self.allow_lan {
            "127.0.0.1".to_string()
        } else if self.listen.trim().is_empty() {
            "0.0.0.0".to_string()
        } else {
            self.listen.trim().to_string()
        }
    }

    /// Formats a clean, credential-free local proxy URL for UI / tray copy (R4 / R1).
    pub fn copyable_proxy_url(&self, lan_narrowed: bool) -> String {
        let listen = self.effective_listen(lan_narrowed);
        let host = if listen == "0.0.0.0" || listen == "::" || listen == "*" {
            "127.0.0.1"
        } else {
            listen.as_str()
        };
        let formatted_host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        format!("{}://{formatted_host}:{}", self.protocol.url_scheme(), self.port)
    }

    /// Returns a sanitized clone with username & password stripped (for plaintext export / MCP).
    pub fn sanitized(&self) -> Self {
        let mut copy = self.clone();
        copy.username = None;
        copy.password = None;
        copy
    }

    pub fn has_auth(&self) -> bool {
        self.username.as_deref().is_some_and(|u| !u.is_empty())
            && self.password.as_deref().is_some_and(|p| !p.is_empty())
    }
}

/// Persisted WSL 2 mixed proxy channel settings (R5).
/// Serde layout is 100% wire-compatible with `crate::wsl::WslProxyConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WslInboundConfig {
    /// Disabled by default (R1 / R13).
    pub enabled: bool,
    pub port: u16,
    /// `"default" | "group" | "node" | "direct"`.
    pub target_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub bypass_lan: bool,
    pub udp: bool,
    pub fail_closed: bool,
}

impl Default for WslInboundConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_WSL_PORT,
            target_type: "default".to_string(),
            target: None,
            bypass_lan: true,
            udp: true,
            fail_closed: true,
        }
    }
}

impl WslInboundConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn normalized(mut self) -> Self {
        if self.port == 0 {
            self.port = DEFAULT_WSL_PORT;
        }
        let kind = self.target_type.trim().to_ascii_lowercase();
        self.target_type = match kind.as_str() {
            "group" | "node" | "direct" | "default" => kind,
            _ => "default".to_string(),
        };
        self.target = self
            .target
            .map(|t| clean_field(&t, 128))
            .filter(|t| !t.is_empty());
        if matches!(self.target_type.as_str(), "default" | "direct") {
            self.target = None;
        }
        self
    }

    pub fn parsed_target_type(&self) -> CustomInboundTargetType {
        match self.target_type.trim().to_ascii_lowercase().as_str() {
            "group" => CustomInboundTargetType::Group,
            "node" => CustomInboundTargetType::Node,
            "direct" => CustomInboundTargetType::Direct,
            _ => CustomInboundTargetType::Default,
        }
    }
}

/// Read-only summary exposed in `ProfileSnapshot` and consumed by `tray.rs`
/// for the 「本地入口」 submenu (R4, R5, R7). Never contains plaintext credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomInboundTraySummary {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub effective_listen: String,
    pub port: u16,
    pub enabled: bool,
    pub allow_lan: bool,
    pub lan_narrowed: bool,
    pub is_wsl: bool,
    pub has_auth: bool,
    pub target_label: String,
    pub proxy_url: String,
}

/// Normalizes a list of custom inbounds, ensuring unique IDs and names (capped at 16).
pub fn normalize_custom_inbounds(raw: Vec<CustomInbound>) -> Vec<CustomInbound> {
    let mut seen_ids = BTreeSet::new();
    let mut out = Vec::new();
    for (idx, item) in raw.into_iter().take(MAX_CUSTOM_INBOUNDS).enumerate() {
        let mut inbound = item.normalized();
        if inbound.id.is_empty() || !seen_ids.insert(inbound.id.clone()) {
            let mut seq = idx + 1;
            loop {
                let candidate = format!("inbound-{seq}");
                if seen_ids.insert(candidate.clone()) {
                    inbound.id = candidate;
                    break;
                }
                seq += 1;
            }
        }
        if inbound.name.is_empty() {
            inbound.name = format!("入口 {}", idx + 1);
        }
        out.push(inbound);
    }
    out
}

/// Validates custom local inbounds and WSL proxy config against all reserved ports
/// before applying or reloading the kernel so invalid edits never disrupt live
/// inbounds (R4 / R5).
pub fn validate_inbounds(
    custom_inbounds: &[CustomInbound],
    wsl: &WslInboundConfig,
    reserved_ports: &[(&str, u16)],
) -> Result<(), String> {
    if custom_inbounds.len() > MAX_CUSTOM_INBOUNDS {
        return Err(format!(
            "自定义本地入口数量不能超过 {MAX_CUSTOM_INBOUNDS} 个"
        ));
    }

    let mut used_ports: Vec<(String, u16)> = reserved_ports
        .iter()
        .filter(|(_, port)| *port > 0)
        .map(|(label, port)| ((*label).to_string(), *port))
        .collect();
    let mut used_names = BTreeSet::new();

    for inbound in custom_inbounds {
        let name = inbound.name.trim();
        if name.is_empty() {
            return Err("自定义本地入口名称不能为空".to_string());
        }
        if name.eq_ignore_ascii_case(WSL_INBOUND_NAME)
            || name.to_ascii_lowercase().starts_with("billow-probe")
        {
            return Err(format!("自定义本地入口名称「{name}」为系统保留名称"));
        }
        let name_key = name.to_ascii_lowercase();
        if !used_names.insert(name_key) {
            return Err(format!("自定义本地入口名称「{name}」重复"));
        }

        if inbound.port == 0 {
            return Err(format!("自定义本地入口「{name}」的端口必须在 1–65535 之间"));
        }
        if !inbound.listen.trim().is_empty() && inbound.listen.trim().parse::<IpAddr>().is_err() {
            return Err(format!(
                "自定义本地入口「{name}」的监听地址「{}」不是有效的 IP 地址",
                inbound.listen
            ));
        }
        let has_user = inbound.username.as_deref().is_some_and(|u| !u.trim().is_empty());
        let has_pass = inbound.password.as_deref().is_some_and(|p| !p.is_empty());
        if has_user != has_pass {
            return Err(format!(
                "自定义本地入口「{name}」启用认证时必须同时填写用户名和密码"
            ));
        }
        if matches!(
            inbound.target_type,
            CustomInboundTargetType::Group | CustomInboundTargetType::Node
        ) && inbound.target.as_deref().map(str::trim).unwrap_or("").is_empty()
        {
            return Err(format!(
                "自定义本地入口「{name}」绑定策略组或节点时必须指定目标名称"
            ));
        }

        if inbound.enabled {
            if let Some((other, _)) = used_ports.iter().find(|(_, p)| *p == inbound.port) {
                return Err(format!(
                    "自定义本地入口「{name}」的端口 {} 与「{other}」冲突，请更换端口",
                    inbound.port
                ));
            }
            used_ports.push((format!("入口 {name}"), inbound.port));
        }
    }

    if wsl.enabled {
        if wsl.port == 0 {
            return Err("WSL 2 代理通道端口必须在 1–65535 之间".to_string());
        }
        if matches!(
            wsl.parsed_target_type(),
            CustomInboundTargetType::Group | CustomInboundTargetType::Node
        ) && wsl.target.as_deref().map(str::trim).unwrap_or("").is_empty()
        {
            return Err("WSL 2 代理通道绑定策略组或节点时必须指定目标名称".to_string());
        }
        if let Some((other, _)) = used_ports.iter().find(|(_, p)| *p == wsl.port) {
            return Err(format!(
                "WSL 2 代理通道端口 {} 与「{other}」冲突，请更换端口",
                wsl.port
            ));
        }
    }

    Ok(())
}

/// Compilation result for custom local inbounds and WSL 2 proxy channel.
#[derive(Debug, Clone, Default)]
pub struct CompiledInbounds {
    pub listeners: Vec<Value>,
    pub sub_rules: BTreeMap<String, Vec<String>>,
    pub summaries: Vec<CustomInboundTraySummary>,
}

/// Builds a deterministic list of tray/UI summaries for configured custom
/// inbounds and WSL channel (even while disconnected).
pub fn build_inbound_summaries(
    custom_inbounds: &[CustomInbound],
    wsl: &WslInboundConfig,
    wsl_listen_addresses: &[String],
    lan_narrowed: bool,
) -> Vec<CustomInboundTraySummary> {
    let mut summaries = Vec::new();
    for inbound in custom_inbounds {
        let effective_listen = inbound.effective_listen(lan_narrowed);
        let target_label = match inbound.target_type {
            CustomInboundTargetType::Default => "默认分流".to_string(),
            CustomInboundTargetType::Direct => "直连".to_string(),
            CustomInboundTargetType::Group | CustomInboundTargetType::Node => inbound
                .target
                .clone()
                .unwrap_or_else(|| "默认分流".to_string()),
        };
        summaries.push(CustomInboundTraySummary {
            id: inbound.id.clone(),
            name: inbound.name.clone(),
            protocol: inbound.protocol.label().to_string(),
            effective_listen,
            port: inbound.port,
            enabled: inbound.enabled,
            allow_lan: inbound.allow_lan,
            lan_narrowed: lan_narrowed && inbound.allow_lan,
            is_wsl: false,
            has_auth: inbound.has_auth(),
            target_label,
            proxy_url: inbound.copyable_proxy_url(lan_narrowed),
        });
    }

    if wsl.enabled {
        let primary_host = select_primary_wsl_host(wsl_listen_addresses);
        let target_label = match wsl.parsed_target_type() {
            CustomInboundTargetType::Default => "默认分流".to_string(),
            CustomInboundTargetType::Direct => "直连".to_string(),
            CustomInboundTargetType::Group | CustomInboundTargetType::Node => wsl
                .target
                .clone()
                .unwrap_or_else(|| "默认分流".to_string()),
        };
        summaries.push(CustomInboundTraySummary {
            id: "wsl".to_string(),
            name: WSL_INBOUND_NAME.to_string(),
            protocol: "Mixed".to_string(),
            effective_listen: primary_host.clone(),
            port: wsl.port,
            enabled: true,
            allow_lan: primary_host != "127.0.0.1",
            lan_narrowed: false,
            is_wsl: true,
            has_auth: false,
            target_label,
            proxy_url: format!("http://{primary_host}:{}", wsl.port),
        });
    }

    summaries
}

/// Compiles enabled custom local inbounds and WSL 2 proxy channel into Clash /
/// Billow Rust `listeners` and `sub-rules` (R4, R5, R7).
///
/// Design decision (02-technical-solution §1.2):
/// When `bypass_lan == true` AND a fixed outbound target is specified, we emit
/// a dedicated `sub-rule` (DNS 53/853 pinned to target first, then private CIDRs
/// `DIRECT`, then `MATCH,<target>`) and bind `listener.rule` instead of
/// `listener.proxy` (which would skip rule evaluation).
pub fn compile_inbounds_to_yaml(
    custom_inbounds: &[CustomInbound],
    wsl: &WslInboundConfig,
    wsl_listen_addresses: &[String],
    lan_narrowed: bool,
    ipv6_blocked: bool,
    engine: Engine,
    available_targets: Option<&BTreeSet<String>>,
) -> CompiledInbounds {
    let key = |s: &str| Value::String(s.to_string());
    let mut listeners = Vec::new();
    let mut sub_rules = BTreeMap::new();

    for inbound in custom_inbounds {
        if !inbound.enabled || inbound.port == 0 {
            continue;
        }
        let listen = inbound.effective_listen(lan_narrowed);
        let mut entry = serde_yaml::Mapping::new();
        entry.insert(key("name"), Value::String(inbound.name.clone()));
        entry.insert(
            key("type"),
            Value::String(inbound.protocol.as_kernel_type().to_string()),
        );
        entry.insert(key("listen"), Value::String(listen));
        entry.insert(key("port"), Value::Number(u64::from(inbound.port).into()));
        if inbound.protocol.supports_udp() {
            entry.insert(key("udp"), Value::Bool(inbound.udp));
        }
        if let (Some(user), Some(pass)) = (inbound.username.as_deref(), inbound.password.as_deref()) {
            if !user.is_empty() && !pass.is_empty() {
                let mut u = serde_yaml::Mapping::new();
                u.insert(key("username"), Value::String(user.to_string()));
                u.insert(key("password"), Value::String(pass.to_string()));
                entry.insert(key("users"), Value::Sequence(vec![Value::Mapping(u)]));
            }
        }

        let base_sub_rule_name = format!("billow-in-{}", sanitize_token(&inbound.id));
        let mut sub_rule_name = base_sub_rule_name.clone();
        if sub_rules.contains_key(&sub_rule_name) {
            let mut seq = 2usize;
            loop {
                let candidate = format!("{base_sub_rule_name}-{seq}");
                if !sub_rules.contains_key(&candidate) {
                    sub_rule_name = candidate;
                    break;
                }
                seq += 1;
            }
        }
        attach_inbound_routing(
            &mut entry,
            &mut sub_rules,
            &sub_rule_name,
            inbound.target_type,
            inbound.target.as_deref(),
            inbound.bypass_lan,
            inbound.fail_closed,
            ipv6_blocked,
            engine,
            available_targets,
        );
        listeners.push(Value::Mapping(entry));
    }

    if wsl.enabled && wsl.port > 0 {
        let mut addrs: Vec<String> = wsl_listen_addresses
            .iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        if addrs.is_empty() {
            addrs.push("127.0.0.1".to_string());
        }
        // Deduplicate while preserving order, placing the primary WSL host first so it
        // receives the canonical `WSL 代理` inbound name (listener names must be unique).
        let primary = select_primary_wsl_host(&addrs);
        let mut ordered = vec![primary.clone()];
        for addr in addrs {
            if addr != primary && !ordered.contains(&addr) {
                ordered.push(addr);
            }
        }

        let target_type = wsl.parsed_target_type();
        let sub_rule_name = "billow-wsl".to_string();
        for (idx, listen) in ordered.into_iter().enumerate() {
            let listener_name = if idx == 0 {
                WSL_INBOUND_NAME.to_string()
            } else {
                format!("{WSL_INBOUND_NAME} ({listen})")
            };
            let mut entry = serde_yaml::Mapping::new();
            entry.insert(key("name"), Value::String(listener_name));
            entry.insert(key("type"), Value::String("mixed".to_string()));
            entry.insert(key("listen"), Value::String(listen));
            entry.insert(key("port"), Value::Number(u64::from(wsl.port).into()));
            entry.insert(key("udp"), Value::Bool(wsl.udp));

            attach_inbound_routing(
                &mut entry,
                &mut sub_rules,
                &sub_rule_name,
                target_type,
                wsl.target.as_deref(),
                wsl.bypass_lan,
                wsl.fail_closed,
                ipv6_blocked,
                engine,
                available_targets,
            );
            listeners.push(Value::Mapping(entry));
        }
    }

    let summaries = build_inbound_summaries(
        custom_inbounds,
        wsl,
        wsl_listen_addresses,
        lan_narrowed,
    );

    CompiledInbounds {
        listeners,
        sub_rules,
        summaries,
    }
}

#[allow(clippy::too_many_arguments)]
fn attach_inbound_routing(
    listener: &mut serde_yaml::Mapping,
    sub_rules: &mut BTreeMap<String, Vec<String>>,
    sub_rule_name: &str,
    target_type: CustomInboundTargetType,
    target: Option<&str>,
    bypass_lan: bool,
    fail_closed: bool,
    ipv6_blocked: bool,
    engine: Engine,
    available_targets: Option<&BTreeSet<String>>,
) {
    let key = |s: &str| Value::String(s.to_string());
    match target_type {
        CustomInboundTargetType::Default => {
            // Leave `proxy` and `rule` unset so traffic follows the active profile's rules.
        }
        CustomInboundTargetType::Direct => {
            listener.insert(key("proxy"), Value::String("DIRECT".to_string()));
        }
        CustomInboundTargetType::Group | CustomInboundTargetType::Node => {
            let Some(target_name) = target.map(str::trim).filter(|t| !t.is_empty()) else {
                return;
            };
            let target_missing = match available_targets {
                Some(set) => !set.contains(target_name),
                None => false,
            };
            let effective_target = if target_missing && fail_closed {
                "REJECT"
            } else {
                target_name
            };
            if engine == Engine::Rust && fail_closed {
                listener.insert(key("fail-closed"), Value::Bool(true));
            }
            if bypass_lan {
                let mut rules = vec![
                    // Redline (R2 / R3): DNS ports 53 & 853 NEVER bypass directly to LAN.
                    format!("DST-PORT,53,{effective_target}"),
                    format!("DST-PORT,853,{effective_target}"),
                    "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve".to_string(),
                    "IP-CIDR,10.0.0.0/8,DIRECT,no-resolve".to_string(),
                    "IP-CIDR,172.16.0.0/12,DIRECT,no-resolve".to_string(),
                    "IP-CIDR,192.168.0.0/16,DIRECT,no-resolve".to_string(),
                    "IP-CIDR,169.254.0.0/16,DIRECT,no-resolve".to_string(),
                ];
                if !ipv6_blocked {
                    rules.push("IP-CIDR6,::1/128,DIRECT,no-resolve".to_string());
                    rules.push("IP-CIDR6,fc00::/7,DIRECT,no-resolve".to_string());
                    rules.push("IP-CIDR6,fe80::/10,DIRECT,no-resolve".to_string());
                }
                rules.push(format!("MATCH,{effective_target}"));
                sub_rules.insert(sub_rule_name.to_string(), rules);
                listener.insert(key("rule"), Value::String(sub_rule_name.to_string()));
            } else {
                listener.insert(key("proxy"), Value::String(effective_target.to_string()));
            }
        }
    }
}

fn select_primary_wsl_host(addrs: &[String]) -> String {
    addrs
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty() && *s != "127.0.0.1" && *s != "::1")
        .or_else(|| addrs.iter().map(|s| s.trim()).find(|s| !s.is_empty()))
        .unwrap_or("127.0.0.1")
        .to_string()
}

fn sanitize_token(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(36)
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "custom".to_string()
    } else {
        trimmed.to_string()
    }
}

fn clean_field(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(max_chars)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_port_conflicts_auth_pairs_and_cap_16() {
        let mut many = Vec::new();
        for i in 0..17 {
            many.push(CustomInbound {
                id: format!("in-{i}"),
                name: format!("Inbound {i}"),
                port: 10000 + i as u16,
                ..Default::default()
            });
        }
        assert!(validate_inbounds(&many, &WslInboundConfig::default(), &[]).is_err());

        let conflicting = vec![CustomInbound {
            id: "in-1".into(),
            name: "Japan".into(),
            port: 7890,
            ..Default::default()
        }];
        assert!(
            validate_inbounds(&conflicting, &WslInboundConfig::default(), &[("混合端口", 7890)])
                .is_err()
        );

        let wsl_conflict = WslInboundConfig {
            enabled: true,
            port: 7891,
            ..Default::default()
        };
        let ok_in = vec![CustomInbound {
            id: "in-1".into(),
            name: "Japan".into(),
            port: 7891,
            ..Default::default()
        }];
        assert!(validate_inbounds(&ok_in, &wsl_conflict, &[]).is_err());

        let half_auth = vec![CustomInbound {
            id: "in-1".into(),
            name: "Auth".into(),
            port: 7892,
            username: Some("alice".into()),
            password: None,
            ..Default::default()
        }];
        assert!(validate_inbounds(&half_auth, &WslInboundConfig::default(), &[]).is_err());
    }

    #[test]
    fn compiles_custom_inbounds_wsl_sub_rules_fail_closed_and_lan_narrowing() {
        let inbounds = vec![
            CustomInbound {
                id: "jp".into(),
                name: "日本入口".into(),
                enabled: true,
                protocol: CustomInboundProtocol::Mixed,
                port: 7891,
                allow_lan: true,
                username: Some("dev".into()),
                password: Some("s3cr3t".into()),
                udp: true,
                bypass_lan: true,
                target_type: CustomInboundTargetType::Group,
                target: Some("JP-Group".into()),
                fail_closed: true,
                ..Default::default()
            },
            CustomInbound {
                id: "missing".into(),
                name: "失效入口".into(),
                enabled: true,
                protocol: CustomInboundProtocol::Socks5,
                port: 7892,
                allow_lan: false,
                bypass_lan: false,
                target_type: CustomInboundTargetType::Node,
                target: Some("Deleted-Node".into()),
                fail_closed: true,
                ..Default::default()
            },
        ];
        let wsl = WslInboundConfig {
            enabled: true,
            port: 7898,
            target_type: "group".into(),
            target: Some("JP-Group".into()),
            bypass_lan: true,
            udp: true,
            fail_closed: true,
        };
        let mut targets = BTreeSet::new();
        targets.insert("JP-Group".to_string());

        // Narrowed by LAN Exposure Guard: saved allow_lan stays true, compiled listen narrows to 127.0.0.1!
        let compiled = compile_inbounds_to_yaml(
            &inbounds,
            &wsl,
            &["127.0.0.1".into(), "172.24.16.1".into()],
            true,
            true,
            Engine::Rust,
            Some(&targets),
        );
        assert!(inbounds[0].allow_lan, "saved allow_lan must never be mutated");
        // 2 custom inbounds + 2 WSL listen addresses (unique names)
        assert_eq!(compiled.listeners.len(), 4);

        let jp = &compiled.listeners[0];
        assert_eq!(jp.get("name").and_then(Value::as_str), Some("日本入口"));
        assert_eq!(jp.get("listen").and_then(Value::as_str), Some("127.0.0.1"));
        assert_eq!(jp.get("rule").and_then(Value::as_str), Some("billow-in-jp"));
        assert!(jp.get("proxy").is_none(), "bypass_lan must use sub-rule instead of proxy");
        assert_eq!(jp.get("fail-closed").and_then(Value::as_bool), Some(true));

        let sub = compiled.sub_rules.get("billow-in-jp").expect("jp sub-rule");
        assert_eq!(sub[0], "DST-PORT,53,JP-Group");
        assert_eq!(sub[1], "DST-PORT,853,JP-Group");
        assert!(!sub.iter().any(|r| r.starts_with("IP-CIDR6")), "ipv6_blocked suppresses IPv6 direct bypass");
        assert_eq!(sub.last().map(String::as_str), Some("MATCH,JP-Group"));

        // Missing target with fail_closed -> REJECT.
        let missing = &compiled.listeners[1];
        assert_eq!(missing.get("proxy").and_then(Value::as_str), Some("REJECT"));

        // Primary WSL listener gets canonical name `WSL 代理` on 172.24.16.1; loopback gets unique name.
        assert_eq!(compiled.listeners[2].get("name").and_then(Value::as_str), Some(WSL_INBOUND_NAME));
        assert_eq!(compiled.listeners[2].get("listen").and_then(Value::as_str), Some("172.24.16.1"));
        assert_eq!(compiled.listeners[3].get("name").and_then(Value::as_str), Some("WSL 代理 (127.0.0.1)"));

        // Tray summaries never leak passwords.
        assert_eq!(compiled.summaries.len(), 3);
        assert!(compiled.summaries[0].lan_narrowed);
        assert!(!compiled.summaries[0].proxy_url.contains("s3cr3t"));
        assert_eq!(compiled.summaries[2].name, WSL_INBOUND_NAME);
        assert_eq!(compiled.summaries[2].proxy_url, "http://172.24.16.1:7898");

        // Mihomo compilation omits Rust-only `fail-closed` listener key while preserving REJECT & sub-rules.
        let mihomo = compile_inbounds_to_yaml(
            &inbounds,
            &wsl,
            &["127.0.0.1".into()],
            false,
            false,
            Engine::Mihomo,
            Some(&targets),
        );
        assert_eq!(mihomo.listeners[0].get("listen").and_then(Value::as_str), Some("0.0.0.0"));
        assert!(mihomo.listeners[0].get("fail-closed").is_none());
        assert_eq!(mihomo.listeners[1].get("proxy").and_then(Value::as_str), Some("REJECT"));
    }

    #[test]
    fn empty_available_targets_fails_closed_for_custom_and_wsl_inbounds() {
        let inbounds = vec![CustomInbound {
            id: "jp".into(),
            name: "日本入口".into(),
            enabled: true,
            protocol: CustomInboundProtocol::Mixed,
            port: 7891,
            bypass_lan: true,
            target_type: CustomInboundTargetType::Group,
            target: Some("JP-Group".into()),
            fail_closed: true,
            ..Default::default()
        }];
        let wsl = WslInboundConfig {
            enabled: true,
            port: 7898,
            target_type: "group".into(),
            target: Some("US-Group".into()),
            bypass_lan: false,
            udp: true,
            fail_closed: true,
        };
        let empty = BTreeSet::new();
        let compiled = compile_inbounds_to_yaml(
            &inbounds,
            &wsl,
            &["127.0.0.1".into()],
            false,
            false,
            Engine::Rust,
            Some(&empty),
        );

        let jp_sub = compiled.sub_rules.get("billow-in-jp").expect("jp sub-rule");
        assert_eq!(jp_sub[0], "DST-PORT,53,REJECT");
        assert_eq!(jp_sub.last().map(String::as_str), Some("MATCH,REJECT"));
        assert_eq!(
            compiled.listeners[1].get("proxy").and_then(Value::as_str),
            Some("REJECT")
        );

        // None means target catalog unknown -> keeps configured targets.
        let unknown = compile_inbounds_to_yaml(
            &inbounds,
            &wsl,
            &["127.0.0.1".into()],
            false,
            false,
            Engine::Rust,
            None,
        );
        let jp_sub_unknown = unknown.sub_rules.get("billow-in-jp").expect("jp sub-rule");
        assert_eq!(jp_sub_unknown.last().map(String::as_str), Some("MATCH,JP-Group"));
        assert_eq!(
            unknown.listeners[1].get("proxy").and_then(Value::as_str),
            Some("US-Group")
        );
    }

    #[test]
    fn deduplicates_colliding_sub_rule_names_across_custom_inbounds() {
        let inbounds = vec![
            CustomInbound {
                id: "jp.1".into(),
                name: "JP Dot".into(),
                enabled: true,
                protocol: CustomInboundProtocol::Mixed,
                port: 7891,
                bypass_lan: true,
                target_type: CustomInboundTargetType::Group,
                target: Some("JP-Group".into()),
                ..Default::default()
            },
            CustomInbound {
                id: "jp-1".into(),
                name: "JP Dash".into(),
                enabled: true,
                protocol: CustomInboundProtocol::Mixed,
                port: 7892,
                bypass_lan: true,
                target_type: CustomInboundTargetType::Group,
                target: Some("US-Group".into()),
                ..Default::default()
            },
            CustomInbound {
                id: "日本".into(),
                name: "NonAscii1".into(),
                enabled: true,
                protocol: CustomInboundProtocol::Mixed,
                port: 7893,
                bypass_lan: true,
                target_type: CustomInboundTargetType::Group,
                target: Some("JP-Group".into()),
                ..Default::default()
            },
            CustomInbound {
                id: "美国".into(),
                name: "NonAscii2".into(),
                enabled: true,
                protocol: CustomInboundProtocol::Mixed,
                port: 7894,
                bypass_lan: true,
                target_type: CustomInboundTargetType::Group,
                target: Some("US-Group".into()),
                ..Default::default()
            },
        ];
        let mut targets = BTreeSet::new();
        targets.insert("JP-Group".to_string());
        targets.insert("US-Group".to_string());

        let compiled = compile_inbounds_to_yaml(
            &inbounds,
            &WslInboundConfig::default(),
            &[],
            false,
            false,
            Engine::Rust,
            Some(&targets),
        );

        let rule_names: Vec<&str> = compiled
            .listeners
            .iter()
            .map(|l| l.get("rule").and_then(Value::as_str).unwrap())
            .collect();
        assert_eq!(
            rule_names,
            vec![
                "billow-in-jp-1",
                "billow-in-jp-1-2",
                "billow-in-custom",
                "billow-in-custom-2"
            ]
        );
        assert_eq!(
            compiled.sub_rules["billow-in-jp-1"].last().map(String::as_str),
            Some("MATCH,JP-Group")
        );
        assert_eq!(
            compiled.sub_rules["billow-in-jp-1-2"].last().map(String::as_str),
            Some("MATCH,US-Group")
        );
        assert_eq!(
            compiled.sub_rules["billow-in-custom"].last().map(String::as_str),
            Some("MATCH,JP-Group")
        );
        assert_eq!(
            compiled.sub_rules["billow-in-custom-2"].last().map(String::as_str),
            Some("MATCH,US-Group")
        );
    }
}
