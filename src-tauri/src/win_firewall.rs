//! Windows inbound firewall rule synchronization, drift detection, and full cleanup (R4, R5, R7).
//!
//! Manages edition-isolated inbound allow rules for:
//! - Custom local proxy inbounds with LAN access enabled (`allow_lan = true`);
//! - Main mixed port when LAN sharing is active and not narrowed by LAN Exposure Guard;
//! - WSL 2 NAT proxy channel restricted strictly to detected WSL subnet(s).
//!
//! Primary Windows backend uses native COM `INetFwPolicy2`, falling back to
//! `netsh advfirewall` if COM initialization or invocation fails.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::engine::Engine;

pub const RULE_PREFIX_MIHOMO: &str = "Billow-Inbound-";
pub const RULE_PREFIX_RUST: &str = "Billow-Rust-Inbound-";
pub const RULE_GROUP_MIHOMO: &str = "Billow";
pub const RULE_GROUP_RUST: &str = "Billow Rust";

pub fn edition_rule_prefix(edition: Engine) -> &'static str {
    match edition {
        Engine::Mihomo => RULE_PREFIX_MIHOMO,
        Engine::Rust => RULE_PREFIX_RUST,
    }
}

pub fn edition_rule_group(edition: Engine) -> &'static str {
    match edition {
        Engine::Mihomo => RULE_GROUP_MIHOMO,
        Engine::Rust => RULE_GROUP_RUST,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirewallProtocol {
    Tcp,
    Udp,
}

impl FirewallProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }

    pub fn as_netsh_str(self) -> &'static str {
        match self {
            Self::Tcp => "TCP",
            Self::Udp => "UDP",
        }
    }

    pub fn as_com_protocol(self) -> i32 {
        match self {
            Self::Tcp => 6,  // NET_FW_IP_PROTOCOL_TCP
            Self::Udp => 17, // NET_FW_IP_PROTOCOL_UDP
        }
    }

    pub fn parse_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tcp" | "6" => Some(Self::Tcp),
            "udp" | "17" => Some(Self::Udp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallRuleKind {
    MainLanInbound,
    CustomInbound,
    WslInbound,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesiredFirewallRule {
    pub name: String,
    pub kind: FirewallRuleKind,
    pub inbound_id: String,
    pub protocol: FirewallProtocol,
    pub local_port: u16,
    /// Empty means allow any remote address (e.g. LAN clients); non-empty restricts
    /// inbound access to the listed IP/CIDR entries (e.g. WSL NAT subnet).
    #[serde(default)]
    pub remote_addresses: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<PathBuf>,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallSyncInput {
    pub edition: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<PathBuf>,
    #[serde(default)]
    pub rules: Vec<DesiredFirewallRule>,
}

impl FirewallSyncInput {
    pub fn for_edition(
        edition: Engine,
        program: Option<PathBuf>,
        rules: Vec<DesiredFirewallRule>,
    ) -> Self {
        Self {
            edition: edition.as_str().to_string(),
            program,
            rules,
        }
    }

    pub fn parsed_edition(&self) -> Result<Engine, String> {
        Engine::parse(&self.edition)
    }

    /// Resolves effective desired rules by propagating the top-level `program`
    /// default onto rules that do not specify an explicit per-rule program path.
    pub fn effective_rules(&self) -> Vec<DesiredFirewallRule> {
        self.rules
            .iter()
            .cloned()
            .map(|mut rule| {
                if rule.program.is_none() {
                    rule.program = self.program.clone();
                }
                rule
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedFirewallRule {
    pub name: String,
    pub enabled: bool,
    pub direction_in: bool,
    pub action_allow: bool,
    pub protocol: FirewallProtocol,
    pub local_port: u16,
    #[serde(default)]
    pub remote_addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FirewallDriftReport {
    pub supported: bool,
    pub in_sync: bool,
    pub desired_count: usize,
    pub observed_count: usize,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub stale: Vec<String>,
    #[serde(default)]
    pub mismatched: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FirewallSyncResult {
    pub supported: bool,
    #[serde(default)]
    pub added: Vec<String>,
    #[serde(default)]
    pub updated: Vec<String>,
    #[serde(default)]
    pub removed: Vec<String>,
    pub backend: String,
}

pub fn sanitize_rule_token(raw: &str) -> String {
    let token: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    let trimmed = token.trim_matches('-');
    if trimmed.is_empty() {
        "inbound".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn is_valid_rule_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

/// Validates and normalizes a single remote IP or CIDR entry for Windows Firewall.
/// Rejects arbitrary strings or shell metacharacters.
pub fn normalize_remote_address(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("any")
        || trimmed == "*"
        || trimmed.eq_ignore_ascii_case("localsubnet")
    {
        return None;
    }
    if let Some((ip_part, mask_part)) = trimmed.split_once('/') {
        let ip: IpAddr = ip_part.trim().parse().ok()?;
        let mask_str = mask_part.trim();
        if let Ok(prefix) = mask_str.parse::<u8>() {
            match ip {
                IpAddr::V4(v4) if prefix <= 32 => {
                    if prefix == 32 {
                        return Some(v4.to_string());
                    }
                    let mask = if prefix == 0 {
                        0u32
                    } else {
                        u32::MAX << (32 - u32::from(prefix))
                    };
                    let net = std::net::Ipv4Addr::from(u32::from(v4) & mask);
                    return Some(format!("{net}/{prefix}"));
                }
                IpAddr::V6(v6) if prefix <= 128 => {
                    if prefix == 128 {
                        return Some(v6.to_string());
                    }
                    let mask = if prefix == 0 {
                        0u128
                    } else {
                        u128::MAX << (128 - u32::from(prefix))
                    };
                    let net = std::net::Ipv6Addr::from(u128::from(v6) & mask);
                    return Some(format!("{net}/{prefix}"));
                }
                _ => return None,
            }
        }
        // Windows COM / netsh sometimes returns `ip/255.255.240.0` or
        // `ip/255.255.255.255` dotted netmask format.
        if let (IpAddr::V4(v4), Ok(mask_v4)) = (ip, mask_str.parse::<std::net::Ipv4Addr>()) {
            let mask_u32 = u32::from(mask_v4);
            let ones = mask_u32.leading_ones();
            if ones + mask_u32.trailing_zeros() == 32 {
                if ones == 32 {
                    return Some(v4.to_string());
                }
                let net = std::net::Ipv4Addr::from(u32::from(v4) & mask_u32);
                return Some(format!("{net}/{ones}"));
            }
        }
        return None;
    }
    let ip: IpAddr = trimmed.parse().ok()?;
    Some(ip.to_string())
}

pub fn normalize_remote_address_list(items: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in items {
        for part in item.split(',') {
            if let Some(norm) = normalize_remote_address(part) {
                set.insert(norm);
            }
        }
    }
    set.into_iter().collect()
}

pub fn validate_desired_rule(edition: Engine, rule: &DesiredFirewallRule) -> Result<(), String> {
    let prefix = edition_rule_prefix(edition);
    if !rule.name.starts_with(prefix) || !is_valid_rule_name(&rule.name) {
        return Err(format!("防火墙规则名称非法或不属于当前发行版: {}", rule.name));
    }
    if rule.local_port == 0 {
        return Err(format!("防火墙规则端口无效: {}", rule.name));
    }
    for addr in &rule.remote_addresses {
        if normalize_remote_address(addr).is_none() {
            return Err(format!("防火墙远端地址格式非法: {addr}"));
        }
    }
    Ok(())
}

/// Plans Windows inbound firewall rules for the primary mixed port when LAN
/// sharing is enabled and NOT narrowed by LAN Exposure Guard.
pub fn plan_main_lan_inbound_rules(
    edition: Engine,
    port: u16,
    allow_lan: bool,
    udp: bool,
    allowed_ips: &[String],
    program: Option<PathBuf>,
) -> Vec<DesiredFirewallRule> {
    if !allow_lan || port == 0 {
        return Vec::new();
    }
    let prefix = edition_rule_prefix(edition);
    let remote_addresses = normalize_remote_address_list(allowed_ips);
    let mut rules = vec![DesiredFirewallRule {
        name: format!("{prefix}main-tcp-{port}"),
        kind: FirewallRuleKind::MainLanInbound,
        inbound_id: "main".to_string(),
        protocol: FirewallProtocol::Tcp,
        local_port: port,
        remote_addresses: remote_addresses.clone(),
        program: program.clone(),
        description: format!("Billow LAN proxy inbound (TCP/{port})"),
    }];
    if udp {
        rules.push(DesiredFirewallRule {
            name: format!("{prefix}main-udp-{port}"),
            kind: FirewallRuleKind::MainLanInbound,
            inbound_id: "main".to_string(),
            protocol: FirewallProtocol::Udp,
            local_port: port,
            remote_addresses,
            program,
            description: format!("Billow LAN proxy inbound (UDP/{port})"),
        });
    }
    rules
}

/// Plans Windows inbound firewall rules for one custom local proxy inbound (R4).
/// Returns empty when `allow_lan` is false (127.0.0.1 only) or `port == 0`.
pub fn plan_custom_inbound_rules(
    edition: Engine,
    inbound_id: &str,
    port: u16,
    allow_lan: bool,
    udp: bool,
    allowed_ips: &[String],
    program: Option<PathBuf>,
) -> Vec<DesiredFirewallRule> {
    if !allow_lan || port == 0 {
        return Vec::new();
    }
    let prefix = edition_rule_prefix(edition);
    let token = sanitize_rule_token(inbound_id);
    let remote_addresses = normalize_remote_address_list(allowed_ips);
    let mut rules = vec![DesiredFirewallRule {
        name: format!("{prefix}custom-{token}-tcp-{port}"),
        kind: FirewallRuleKind::CustomInbound,
        inbound_id: inbound_id.to_string(),
        protocol: FirewallProtocol::Tcp,
        local_port: port,
        remote_addresses: remote_addresses.clone(),
        program: program.clone(),
        description: format!("Billow custom inbound '{token}' (TCP/{port})"),
    }];
    if udp {
        rules.push(DesiredFirewallRule {
            name: format!("{prefix}custom-{token}-udp-{port}"),
            kind: FirewallRuleKind::CustomInbound,
            inbound_id: inbound_id.to_string(),
            protocol: FirewallProtocol::Udp,
            local_port: port,
            remote_addresses,
            program,
            description: format!("Billow custom inbound '{token}' (UDP/{port})"),
        });
    }
    rules
}

/// Plans Windows inbound firewall rules strictly scoped to WSL 2 NAT subnets (R5).
/// Returns empty when `wsl_subnets` is empty (e.g. Mirrored mode or WSL disabled).
pub fn plan_wsl_inbound_rules(
    edition: Engine,
    port: u16,
    wsl_subnets: &[String],
    udp: bool,
    program: Option<PathBuf>,
) -> Vec<DesiredFirewallRule> {
    let remote_addresses = normalize_remote_address_list(wsl_subnets);
    if port == 0 || remote_addresses.is_empty() {
        return Vec::new();
    }
    let prefix = edition_rule_prefix(edition);
    let mut rules = vec![DesiredFirewallRule {
        name: format!("{prefix}wsl-tcp-{port}"),
        kind: FirewallRuleKind::WslInbound,
        inbound_id: "wsl".to_string(),
        protocol: FirewallProtocol::Tcp,
        local_port: port,
        remote_addresses: remote_addresses.clone(),
        program: program.clone(),
        description: format!("Billow WSL 2 proxy inbound (TCP/{port})"),
    }];
    if udp {
        rules.push(DesiredFirewallRule {
            name: format!("{prefix}wsl-udp-{port}"),
            kind: FirewallRuleKind::WslInbound,
            inbound_id: "wsl".to_string(),
            protocol: FirewallProtocol::Udp,
            local_port: port,
            remote_addresses,
            program,
            description: format!("Billow WSL 2 proxy inbound (UDP/{port})"),
        });
    }
    rules
}

fn rule_matches_observed(desired: &DesiredFirewallRule, observed: &ObservedFirewallRule) -> bool {
    observed.enabled
        && observed.direction_in
        && observed.action_allow
        && observed.protocol == desired.protocol
        && observed.local_port == desired.local_port
        && normalize_remote_address_list(&observed.remote_addresses)
            == normalize_remote_address_list(&desired.remote_addresses)
}

/// Pure drift detector comparing desired edition-scoped firewall rules against
/// rules currently present in Windows Firewall.
pub fn compute_drift(
    edition: Engine,
    desired: &[DesiredFirewallRule],
    observed: &[ObservedFirewallRule],
) -> FirewallDriftReport {
    let prefix = edition_rule_prefix(edition);
    let mut desired_map: BTreeMap<&str, &DesiredFirewallRule> = BTreeMap::new();
    for rule in desired {
        if rule.name.starts_with(prefix) {
            desired_map.insert(rule.name.as_str(), rule);
        }
    }

    let mut observed_map: BTreeMap<&str, &ObservedFirewallRule> = BTreeMap::new();
    for rule in observed {
        if rule.name.starts_with(prefix) {
            observed_map.insert(rule.name.as_str(), rule);
        }
    }

    let mut missing = Vec::new();
    let mut mismatched = Vec::new();
    for (&name, &want) in &desired_map {
        match observed_map.get(name) {
            None => missing.push(name.to_string()),
            Some(&got) => {
                if !rule_matches_observed(want, got) {
                    mismatched.push(name.to_string());
                }
            }
        }
    }

    let mut stale = Vec::new();
    for &name in observed_map.keys() {
        if !desired_map.contains_key(name) {
            stale.push(name.to_string());
        }
    }

    let in_sync = missing.is_empty() && stale.is_empty() && mismatched.is_empty();
    FirewallDriftReport {
        supported: cfg!(target_os = "windows"),
        in_sync,
        desired_count: desired_map.len(),
        observed_count: observed_map.len(),
        missing,
        stale,
        mismatched,
    }
}

pub fn build_netsh_add_args(rule: &DesiredFirewallRule) -> Vec<String> {
    let remote_ip = if rule.remote_addresses.is_empty() {
        "any".to_string()
    } else {
        normalize_remote_address_list(&rule.remote_addresses).join(",")
    };
    let mut args = vec![
        "advfirewall".to_string(),
        "firewall".to_string(),
        "add".to_string(),
        "rule".to_string(),
        format!("name={}", rule.name),
        "dir=in".to_string(),
        "action=allow".to_string(),
        "enable=yes".to_string(),
        "profile=any".to_string(),
        format!("protocol={}", rule.protocol.as_netsh_str()),
        format!("localport={}", rule.local_port),
        format!("remoteip={remote_ip}"),
    ];
    if let Some(program) = rule.program.as_ref() {
        let p = program.to_string_lossy();
        if !p.is_empty() && !p.contains('\0') {
            args.push(format!("program={p}"));
        }
    }
    args
}

pub fn build_netsh_delete_args(name: &str) -> Vec<String> {
    vec![
        "advfirewall".to_string(),
        "firewall".to_string(),
        "delete".to_string(),
        "rule".to_string(),
        format!("name={name}"),
    ]
}

/// Parses `netsh advfirewall firewall show rule name=all` output (supporting both
/// English and Simplified Chinese Windows locales) and returns only rules whose
/// names start with `edition_prefix`.
pub fn parse_netsh_rules_output(stdout: &str, edition_prefix: &str) -> Vec<ObservedFirewallRule> {
    let mut out = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut enabled = false;
    let mut direction_in = false;
    let mut action_allow = false;
    let mut protocol: Option<FirewallProtocol> = None;
    let mut local_port: Option<u16> = None;
    let mut remote_addresses: Vec<String> = Vec::new();

    let flush = |out: &mut Vec<ObservedFirewallRule>,
                 cur_name: &mut Option<String>,
                 enabled: &mut bool,
                 direction_in: &mut bool,
                 action_allow: &mut bool,
                 protocol: &mut Option<FirewallProtocol>,
                 local_port: &mut Option<u16>,
                 remote_addresses: &mut Vec<String>| {
        if let Some(name) = cur_name.take() {
            if name.starts_with(edition_prefix) {
                if let (Some(proto), Some(port)) = (*protocol, *local_port) {
                    out.push(ObservedFirewallRule {
                        name,
                        enabled: *enabled,
                        direction_in: *direction_in,
                        action_allow: *action_allow,
                        protocol: proto,
                        local_port: port,
                        remote_addresses: normalize_remote_address_list(remote_addresses),
                    });
                }
            }
        }
        *enabled = false;
        *direction_in = false;
        *action_allow = false;
        *protocol = None;
        *local_port = None;
        remote_addresses.clear();
    };

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            flush(
                &mut out,
                &mut cur_name,
                &mut enabled,
                &mut direction_in,
                &mut action_allow,
                &mut protocol,
                &mut local_port,
                &mut remote_addresses,
            );
            continue;
        }
        let Some((key, value)) = line.split_once(':').or_else(|| line.split_once('：')) else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = value.trim();
        match key.as_str() {
            "rule name" | "规则名称" => {
                flush(
                    &mut out,
                    &mut cur_name,
                    &mut enabled,
                    &mut direction_in,
                    &mut action_allow,
                    &mut protocol,
                    &mut local_port,
                    &mut remote_addresses,
                );
                cur_name = Some(val.to_string());
            }
            "enabled" | "已启用" => {
                let lower = val.to_ascii_lowercase();
                enabled = matches!(lower.as_str(), "yes" | "true" | "是");
            }
            "direction" | "方向" => {
                let lower = val.to_ascii_lowercase();
                direction_in = matches!(lower.as_str(), "in" | "入站");
            }
            "protocol" | "协议" => {
                protocol = FirewallProtocol::parse_lossy(val);
            }
            "localport" | "本地端口" => {
                local_port = val.parse::<u16>().ok();
            }
            "remoteip" | "远程 ip" | "远程ip" => {
                remote_addresses = normalize_remote_address_list(&[val.to_string()]);
            }
            "action" | "操作" => {
                let lower = val.to_ascii_lowercase();
                action_allow = matches!(lower.as_str(), "allow" | "允许");
            }
            _ => {}
        }
    }
    flush(
        &mut out,
        &mut cur_name,
        &mut enabled,
        &mut direction_in,
        &mut action_allow,
        &mut protocol,
        &mut local_port,
        &mut remote_addresses,
    );
    out
}

pub fn sync_rules(input: &FirewallSyncInput) -> Result<FirewallSyncResult, String> {
    let edition = input.parsed_edition()?;
    let rules = input.effective_rules();
    for rule in &rules {
        validate_desired_rule(edition, rule)?;
    }
    #[cfg(target_os = "windows")]
    {
        platform::sync_rules(edition, &rules)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(FirewallSyncResult {
            supported: false,
            added: Vec::new(),
            updated: Vec::new(),
            removed: Vec::new(),
            backend: "unsupported".to_string(),
        })
    }
}

pub fn detect_drift(
    edition: Engine,
    desired: &[DesiredFirewallRule],
) -> Result<FirewallDriftReport, String> {
    for rule in desired {
        validate_desired_rule(edition, rule)?;
    }
    #[cfg(target_os = "windows")]
    {
        let observed = platform::list_observed_rules(edition)?;
        Ok(compute_drift(edition, desired, &observed))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (edition, desired);
        Ok(FirewallDriftReport {
            supported: false,
            in_sync: true,
            desired_count: desired.len(),
            observed_count: 0,
            missing: Vec::new(),
            stale: Vec::new(),
            mismatched: Vec::new(),
        })
    }
}

pub fn cleanup_all(edition: Engine) -> Result<FirewallSyncResult, String> {
    let input = FirewallSyncInput::for_edition(edition, None, Vec::new());
    sync_rules(&input)
}

#[cfg(target_os = "windows")]
mod platform {
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    use crate::engine::Engine;

    use super::{
        DesiredFirewallRule, FirewallProtocol, FirewallSyncResult, ObservedFirewallRule,
        build_netsh_add_args, build_netsh_delete_args, compute_drift, edition_rule_group,
        edition_rule_prefix, normalize_remote_address_list, parse_netsh_rules_output,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const COINIT_MULTITHREADED: u32 = 0x0;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;
    const VARIANT_TRUE: i16 = -1;
    const NET_FW_RULE_DIR_IN: i32 = 1;
    const NET_FW_ACTION_ALLOW: i32 = 1;
    const NET_FW_PROFILE2_ALL: i32 = 0x7FFF_FFFF;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const fn guid(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Guid {
        Guid {
            data1,
            data2,
            data3,
            data4,
        }
    }

    const CLSID_NET_FW_POLICY2: Guid =
        guid(0xE2B3C97F, 0x6AE1, 0x41AC, [0x81, 0x7A, 0xF6, 0xF9, 0x21, 0x66, 0xD7, 0xDD]);
    const IID_INET_FW_POLICY2: Guid =
        guid(0x98325047, 0xC671, 0x4174, [0x8D, 0x81, 0xDE, 0xFC, 0xD3, 0xF0, 0x31, 0x86]);
    const CLSID_NET_FW_RULE: Guid =
        guid(0x2C5BC43E, 0x3369, 0x4C33, [0xAB, 0x0C, 0xBE, 0x94, 0x69, 0x67, 0x7A, 0xF4]);
    const IID_INET_FW_RULE: Guid =
        guid(0xAF230D27, 0xBABA, 0x4E42, [0xAC, 0xED, 0xF5, 0x24, 0xF2, 0x2C, 0xFC, 0xE2]);
    const IID_IENUM_VARIANT: Guid =
        guid(0x00020404, 0x0000, 0x0000, [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            outer: *mut c_void,
            cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "oleaut32")]
    unsafe extern "system" {
        fn SysAllocStringLen(str_in: *const u16, ui: u32) -> *mut u16;
        fn SysFreeString(bstr: *mut u16);
        fn SysStringLen(bstr: *mut u16) -> u32;
        fn VariantClear(pvarg: *mut Variant) -> i32;
    }

    struct ComInit(bool);
    impl ComInit {
        fn enter() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) };
            if hr >= 0 {
                Ok(Self(true))
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self(false))
            } else {
                Err(format!("CoInitializeEx failed: 0x{:08x}", hr as u32))
            }
        }
    }
    impl Drop for ComInit {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComPtr(*mut c_void);
    impl ComPtr {
        unsafe fn release_raw(ptr: *mut c_void) {
            if !ptr.is_null() {
                unsafe {
                    let vtbl = *(ptr as *const *const *const c_void);
                    let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                        std::mem::transmute(*vtbl.add(2));
                    release(ptr);
                }
            }
        }

        fn as_ptr(&self) -> *mut c_void {
            self.0
        }

        unsafe fn vtable_slot(&self, index: usize) -> *const c_void {
            unsafe {
                let vtbl = *(self.0 as *const *const *const c_void);
                *vtbl.add(index)
            }
        }
    }
    impl Drop for ComPtr {
        fn drop(&mut self) {
            unsafe { Self::release_raw(self.0) };
        }
    }

    struct BStr(*mut u16);
    impl BStr {
        fn from_str(text: &str) -> Result<Self, String> {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let raw = unsafe { SysAllocStringLen(wide.as_ptr(), wide.len() as u32) };
            if raw.is_null() {
                return Err("SysAllocStringLen failed".to_string());
            }
            Ok(Self(raw))
        }

        fn as_ptr(&self) -> *mut u16 {
            self.0
        }

        unsafe fn read_owned(raw: *mut u16) -> String {
            if raw.is_null() {
                return String::new();
            }
            unsafe {
                let len = SysStringLen(raw) as usize;
                let slice = std::slice::from_raw_parts(raw, len);
                let text = String::from_utf16_lossy(slice);
                SysFreeString(raw);
                text
            }
        }
    }
    impl Drop for BStr {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { SysFreeString(self.0) };
            }
        }
    }

    #[repr(C)]
    struct Variant {
        vt: u16,
        r1: u16,
        r2: u16,
        r3: u16,
        ptr: *mut c_void,
        pad: usize,
    }

    impl Default for Variant {
        fn default() -> Self {
            Self {
                vt: 0,
                r1: 0,
                r2: 0,
                r3: 0,
                ptr: std::ptr::null_mut(),
                pad: 0,
            }
        }
    }

    fn com_open_rules() -> Result<(ComInit, ComPtr, ComPtr), String> {
        let com = ComInit::enter()?;
        let mut policy_raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_NET_FW_POLICY2,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_INET_FW_POLICY2,
                &mut policy_raw,
            )
        };
        if hr < 0 || policy_raw.is_null() {
            return Err(format!("CoCreateInstance(NetFwPolicy2) failed: 0x{:08x}", hr as u32));
        }
        let policy = ComPtr(policy_raw);
        // INetFwPolicy2::get_Rules is vtable slot 18 (IUnknown 0..2, IDispatch 3..6,
        // get_CurrentProfileTypes 7, get/put FirewallEnabled 8..9, ExcludedInterfaces 10..11,
        // BlockAllInboundTraffic 12..13, NotificationsDisabled 14..15,
        // UnicastResponsesToMulticastBroadcastDisabled 16..17, get_Rules 18).
        let mut rules_raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            let get_rules: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(policy.vtable_slot(18));
            get_rules(policy.as_ptr(), &mut rules_raw)
        };
        if hr < 0 || rules_raw.is_null() {
            return Err(format!("INetFwPolicy2::get_Rules failed: 0x{:08x}", hr as u32));
        }
        Ok((com, policy, ComPtr(rules_raw)))
    }

    fn com_list_observed_rules(edition: Engine) -> Result<Vec<ObservedFirewallRule>, String> {
        let prefix = edition_rule_prefix(edition);
        let (_com, _policy, rules) = com_open_rules()?;
        // INetFwRules: IUnknown 0..2, IDispatch 3..6, get_Count 7, Add 8, Remove 9, Item 10, get__NewEnum 11.
        let mut enum_unk_raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            let get_enum: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(rules.vtable_slot(11));
            get_enum(rules.as_ptr(), &mut enum_unk_raw)
        };
        if hr < 0 || enum_unk_raw.is_null() {
            return Err(format!("INetFwRules::get__NewEnum failed: 0x{:08x}", hr as u32));
        }
        let enum_unk = ComPtr(enum_unk_raw);
        let mut enum_var_raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
                std::mem::transmute(enum_unk.vtable_slot(0));
            qi(enum_unk.as_ptr(), &IID_IENUM_VARIANT, &mut enum_var_raw)
        };
        if hr < 0 || enum_var_raw.is_null() {
            return Err(format!("QueryInterface(IEnumVARIANT) failed: 0x{:08x}", hr as u32));
        }
        let enum_var = ComPtr(enum_var_raw);
        let mut observed = Vec::new();
        loop {
            let mut item = Variant::default();
            let mut fetched: u32 = 0;
            // IEnumVARIANT::Next is slot 3.
            let hr = unsafe {
                let next: unsafe extern "system" fn(*mut c_void, u32, *mut Variant, *mut u32) -> i32 =
                    std::mem::transmute(enum_var.vtable_slot(3));
                next(enum_var.as_ptr(), 1, &mut item, &mut fetched)
            };
            if hr != 0 || fetched == 0 {
                unsafe { VariantClear(&mut item) };
                break;
            }
            if matches!(item.vt, 9 | 13) && !item.ptr.is_null() {
                let mut rule_raw: *mut c_void = std::ptr::null_mut();
                let qi_hr = unsafe {
                    let vtbl = *(item.ptr as *const *const *const c_void);
                    let qi: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
                        std::mem::transmute(*vtbl);
                    qi(item.ptr, &IID_INET_FW_RULE, &mut rule_raw)
                };
                if qi_hr >= 0 && !rule_raw.is_null() {
                    let rule_ptr = ComPtr(rule_raw);
                    if let Some(parsed) = com_read_rule(&rule_ptr, prefix) {
                        observed.push(parsed);
                    }
                }
            }
            unsafe { VariantClear(&mut item) };
        }
        Ok(observed)
    }

    fn com_read_rule(rule: &ComPtr, edition_prefix: &str) -> Option<ObservedFirewallRule> {
        // INetFwRule slots:
        // 7 get_Name, 8 put_Name, 9 get_Description, 10 put_Description,
        // 11 get_ApplicationName, 12 put_ApplicationName, 13 get_ServiceName, 14 put_ServiceName,
        // 15 get_Protocol, 16 put_Protocol, 17 get_LocalPorts, 18 put_LocalPorts,
        // 19 get_RemotePorts, 20 put_RemotePorts, 21 get_LocalAddresses, 22 put_LocalAddresses,
        // 23 get_RemoteAddresses, 24 put_RemoteAddresses, 25 get_IcmpTypesAndCodes, 26 put_IcmpTypesAndCodes,
        // 27 get_Direction, 28 put_Direction, 29 get_Interfaces, 30 put_Interfaces,
        // 31 get_InterfaceTypes, 32 put_InterfaceTypes, 33 get_Enabled, 34 put_Enabled,
        // 35 get_Grouping, 36 put_Grouping, 37 get_Profiles, 38 put_Profiles,
        // 39 get_EdgeTraversal, 40 put_EdgeTraversal, 41 get_Action, 42 put_Action.
        let get_bstr = |slot: usize| -> Option<String> {
            let mut raw: *mut u16 = std::ptr::null_mut();
            let hr = unsafe {
                let f: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32 =
                    std::mem::transmute(rule.vtable_slot(slot));
                f(rule.as_ptr(), &mut raw)
            };
            if hr < 0 {
                return None;
            }
            Some(unsafe { BStr::read_owned(raw) })
        };
        let name = get_bstr(7)?;
        if !name.starts_with(edition_prefix) {
            return None;
        }
        let mut proto_i32: i32 = 0;
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
                std::mem::transmute(rule.vtable_slot(15));
            let _ = f(rule.as_ptr(), &mut proto_i32);
        }
        let protocol = match proto_i32 {
            6 => FirewallProtocol::Tcp,
            17 => FirewallProtocol::Udp,
            _ => return None,
        };
        let local_port = get_bstr(17)?.trim().parse::<u16>().ok()?;
        let remote_raw = get_bstr(23).unwrap_or_default();
        let remote_addresses = normalize_remote_address_list(&[remote_raw]);

        let mut dir: i32 = 0;
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
                std::mem::transmute(rule.vtable_slot(27));
            let _ = f(rule.as_ptr(), &mut dir);
        }
        let mut enabled_vb: i16 = 0;
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut i16) -> i32 =
                std::mem::transmute(rule.vtable_slot(33));
            let _ = f(rule.as_ptr(), &mut enabled_vb);
        }
        let mut action: i32 = 0;
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
                std::mem::transmute(rule.vtable_slot(41));
            let _ = f(rule.as_ptr(), &mut action);
        }

        Some(ObservedFirewallRule {
            name,
            enabled: enabled_vb != 0,
            direction_in: dir == NET_FW_RULE_DIR_IN,
            action_allow: action == NET_FW_ACTION_ALLOW,
            protocol,
            local_port,
            remote_addresses,
        })
    }

    fn com_remove_rule(rules: &ComPtr, name: &str) -> Result<(), String> {
        let bname = BStr::from_str(name)?;
        let hr = unsafe {
            let remove: unsafe extern "system" fn(*mut c_void, *mut u16) -> i32 =
                std::mem::transmute(rules.vtable_slot(9));
            remove(rules.as_ptr(), bname.as_ptr())
        };
        if hr < 0 {
            Err(format!("INetFwRules::Remove({name}) failed: 0x{:08x}", hr as u32))
        } else {
            Ok(())
        }
    }

    fn com_add_rule(rules: &ComPtr, edition: Engine, desired: &DesiredFirewallRule) -> Result<(), String> {
        let mut rule_raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_NET_FW_RULE,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_INET_FW_RULE,
                &mut rule_raw,
            )
        };
        if hr < 0 || rule_raw.is_null() {
            return Err(format!("CoCreateInstance(NetFwRule) failed: 0x{:08x}", hr as u32));
        }
        let rule = ComPtr(rule_raw);
        let put_bstr = |slot: usize, text: &str| -> Result<(), String> {
            let b = BStr::from_str(text)?;
            let hr = unsafe {
                let f: unsafe extern "system" fn(*mut c_void, *mut u16) -> i32 =
                    std::mem::transmute(rule.vtable_slot(slot));
                f(rule.as_ptr(), b.as_ptr())
            };
            if hr < 0 {
                Err(format!("INetFwRule slot {slot} failed: 0x{:08x}", hr as u32))
            } else {
                Ok(())
            }
        };
        let put_i32 = |slot: usize, val: i32| -> Result<(), String> {
            let hr = unsafe {
                let f: unsafe extern "system" fn(*mut c_void, i32) -> i32 =
                    std::mem::transmute(rule.vtable_slot(slot));
                f(rule.as_ptr(), val)
            };
            if hr < 0 {
                Err(format!("INetFwRule slot {slot} failed: 0x{:08x}", hr as u32))
            } else {
                Ok(())
            }
        };
        let put_bool = |slot: usize, val: i16| -> Result<(), String> {
            let hr = unsafe {
                let f: unsafe extern "system" fn(*mut c_void, i16) -> i32 =
                    std::mem::transmute(rule.vtable_slot(slot));
                f(rule.as_ptr(), val)
            };
            if hr < 0 {
                Err(format!("INetFwRule slot {slot} failed: 0x{:08x}", hr as u32))
            } else {
                Ok(())
            }
        };

        put_bstr(8, &desired.name)?;
        if !desired.description.is_empty() {
            put_bstr(10, &desired.description)?;
        }
        if let Some(program) = desired.program.as_ref() {
            let path = program.to_string_lossy();
            if !path.is_empty() {
                put_bstr(12, &path)?;
            }
        }
        put_i32(16, desired.protocol.as_com_protocol())?;
        put_bstr(18, &desired.local_port.to_string())?;
        let remote = if desired.remote_addresses.is_empty() {
            "*".to_string()
        } else {
            normalize_remote_address_list(&desired.remote_addresses).join(",")
        };
        put_bstr(24, &remote)?;
        put_i32(28, NET_FW_RULE_DIR_IN)?;
        put_bstr(36, edition_rule_group(edition))?;
        put_i32(38, NET_FW_PROFILE2_ALL)?;
        put_i32(42, NET_FW_ACTION_ALLOW)?;
        put_bool(34, VARIANT_TRUE)?;

        let hr = unsafe {
            let add: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32 =
                std::mem::transmute(rules.vtable_slot(8));
            add(rules.as_ptr(), rule.as_ptr())
        };
        if hr < 0 {
            return Err(format!(
                "INetFwRules::Add({}) failed: 0x{:08x}",
                desired.name, hr as u32
            ));
        }
        Ok(())
    }

    fn com_sync_rules(
        edition: Engine,
        desired: &[DesiredFirewallRule],
    ) -> Result<FirewallSyncResult, String> {
        let observed = com_list_observed_rules(edition)?;
        let drift = compute_drift(edition, desired, &observed);
        if drift.in_sync {
            return Ok(FirewallSyncResult {
                supported: true,
                added: Vec::new(),
                updated: Vec::new(),
                removed: Vec::new(),
                backend: "com".to_string(),
            });
        }
        let (_com, _policy, rules) = com_open_rules()?;
        let desired_map: BTreeMap<&str, &DesiredFirewallRule> =
            desired.iter().map(|r| (r.name.as_str(), r)).collect();

        let mut removed = Vec::new();
        for stale in &drift.stale {
            com_remove_rule(&rules, stale)?;
            removed.push(stale.clone());
        }

        let mut updated = Vec::new();
        for mismatch in &drift.mismatched {
            let _ = com_remove_rule(&rules, mismatch);
            if let Some(rule) = desired_map.get(mismatch.as_str()) {
                com_add_rule(&rules, edition, rule)?;
                updated.push(mismatch.clone());
            }
        }

        let mut added = Vec::new();
        for missing in &drift.missing {
            if let Some(rule) = desired_map.get(missing.as_str()) {
                com_add_rule(&rules, edition, rule)?;
                added.push(missing.clone());
            }
        }

        Ok(FirewallSyncResult {
            supported: true,
            added,
            updated,
            removed,
            backend: "com".to_string(),
        })
    }

    fn run_netsh(args: &[String]) -> Result<String, String> {
        let output = Command::new("netsh")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|err| format!("执行 netsh 失败: {err}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "netsh 执行失败（{}）: {}",
                output.status,
                if stderr.trim().is_empty() {
                    stdout.trim()
                } else {
                    stderr.trim()
                }
            ));
        }
        Ok(stdout)
    }

    fn netsh_list_observed_rules(edition: Engine) -> Result<Vec<ObservedFirewallRule>, String> {
        let args = vec![
            "advfirewall".to_string(),
            "firewall".to_string(),
            "show".to_string(),
            "rule".to_string(),
            "name=all".to_string(),
        ];
        let stdout = run_netsh(&args)?;
        Ok(parse_netsh_rules_output(&stdout, edition_rule_prefix(edition)))
    }

    fn netsh_sync_rules(
        edition: Engine,
        desired: &[DesiredFirewallRule],
    ) -> Result<FirewallSyncResult, String> {
        let observed = netsh_list_observed_rules(edition)?;
        let drift = compute_drift(edition, desired, &observed);
        if drift.in_sync {
            return Ok(FirewallSyncResult {
                supported: true,
                added: Vec::new(),
                updated: Vec::new(),
                removed: Vec::new(),
                backend: "netsh".to_string(),
            });
        }
        let desired_map: BTreeMap<&str, &DesiredFirewallRule> =
            desired.iter().map(|r| (r.name.as_str(), r)).collect();

        let mut removed = Vec::new();
        for stale in &drift.stale {
            run_netsh(&build_netsh_delete_args(stale))?;
            removed.push(stale.clone());
        }

        let mut updated = Vec::new();
        for mismatch in &drift.mismatched {
            let _ = run_netsh(&build_netsh_delete_args(mismatch));
            if let Some(rule) = desired_map.get(mismatch.as_str()) {
                run_netsh(&build_netsh_add_args(rule))?;
                updated.push(mismatch.clone());
            }
        }

        let mut added = Vec::new();
        for missing in &drift.missing {
            if let Some(rule) = desired_map.get(missing.as_str()) {
                run_netsh(&build_netsh_add_args(rule))?;
                added.push(missing.clone());
            }
        }

        Ok(FirewallSyncResult {
            supported: true,
            added,
            updated,
            removed,
            backend: "netsh".to_string(),
        })
    }

    pub fn list_observed_rules(edition: Engine) -> Result<Vec<ObservedFirewallRule>, String> {
        com_list_observed_rules(edition).or_else(|_| netsh_list_observed_rules(edition))
    }

    pub fn sync_rules(
        edition: Engine,
        desired: &[DesiredFirewallRule],
    ) -> Result<FirewallSyncResult, String> {
        com_sync_rules(edition, desired).or_else(|_| netsh_sync_rules(edition, desired))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_and_wsl_inbound_planners_isolate_editions_and_respect_allow_lan() {
        assert_ne!(
            edition_rule_prefix(Engine::Mihomo),
            edition_rule_prefix(Engine::Rust)
        );

        // Localhost-only custom inbound produces no firewall rules.
        assert!(
            plan_custom_inbound_rules(Engine::Rust, "dev-jp", 10808, false, true, &[], None)
                .is_empty()
        );

        // LAN-enabled custom inbound produces TCP + UDP rules when udp=true.
        let custom = plan_custom_inbound_rules(
            Engine::Rust,
            "dev jp!",
            10808,
            true,
            true,
            &["192.168.1.99/24".into(), "10.0.0.5".into()],
            None,
        );
        assert_eq!(custom.len(), 2);
        assert_eq!(custom[0].name, "Billow-Rust-Inbound-custom-dev-jp-tcp-10808");
        assert_eq!(custom[1].name, "Billow-Rust-Inbound-custom-dev-jp-udp-10808");
        assert_eq!(
            custom[0].remote_addresses,
            vec!["10.0.0.5", "192.168.1.0/24"]
        );

        // WSL inbound rules are restricted strictly to WSL subnets; empty subnets -> no rules.
        assert!(plan_wsl_inbound_rules(Engine::Rust, 7898, &[], true, None).is_empty());
        let wsl = plan_wsl_inbound_rules(
            Engine::Rust,
            7898,
            &["172.24.21.1/20".into()],
            true,
            None,
        );
        assert_eq!(wsl.len(), 2);
        assert_eq!(wsl[0].name, "Billow-Rust-Inbound-wsl-tcp-7898");
        assert_eq!(wsl[0].remote_addresses, vec!["172.24.16.0/20"]);
        assert_eq!(wsl[1].protocol, FirewallProtocol::Udp);
    }

    #[test]
    fn drift_detection_identifies_missing_stale_and_mismatched_rules_per_edition() {
        let mut desired = plan_custom_inbound_rules(
            Engine::Rust,
            "jp",
            10801,
            true,
            false,
            &[],
            None,
        );
        desired.extend(plan_wsl_inbound_rules(
            Engine::Rust,
            7898,
            &["172.24.16.0/20".into()],
            false,
            None,
        ));

        let observed = vec![
            // Matches desired custom TCP rule (but with dotted mask normalized to Any)
            ObservedFirewallRule {
                name: "Billow-Rust-Inbound-custom-jp-tcp-10801".into(),
                enabled: true,
                direction_in: true,
                action_allow: true,
                protocol: FirewallProtocol::Tcp,
                local_port: 10801,
                remote_addresses: vec![],
            },
            // Mismatched WSL rule (wrong remote subnet!)
            ObservedFirewallRule {
                name: "Billow-Rust-Inbound-wsl-tcp-7898".into(),
                enabled: true,
                direction_in: true,
                action_allow: true,
                protocol: FirewallProtocol::Tcp,
                local_port: 7898,
                remote_addresses: vec!["172.20.0.0/20".into()],
            },
            // Stale Rust rule that should be deleted
            ObservedFirewallRule {
                name: "Billow-Rust-Inbound-custom-old-tcp-9999".into(),
                enabled: true,
                direction_in: true,
                action_allow: true,
                protocol: FirewallProtocol::Tcp,
                local_port: 9999,
                remote_addresses: vec![],
            },
            // Mihomo edition rule must be ignored during Rust drift checks
            ObservedFirewallRule {
                name: "Billow-Inbound-custom-mihomo-tcp-8888".into(),
                enabled: true,
                direction_in: true,
                action_allow: true,
                protocol: FirewallProtocol::Tcp,
                local_port: 8888,
                remote_addresses: vec![],
            },
        ];

        let report = compute_drift(Engine::Rust, &desired, &observed);
        assert!(!report.in_sync);
        assert_eq!(report.missing, Vec::<String>::new());
        assert_eq!(report.mismatched, vec!["Billow-Rust-Inbound-wsl-tcp-7898"]);
        assert_eq!(report.stale, vec!["Billow-Rust-Inbound-custom-old-tcp-9999"]);

        // Full cleanup check: empty desired marks all Rust rules stale, ignores Mihomo rule.
        let cleanup_report = compute_drift(Engine::Rust, &[], &observed);
        assert_eq!(cleanup_report.stale.len(), 3);
        assert!(!cleanup_report
            .stale
            .iter()
            .any(|n| n.starts_with(RULE_PREFIX_MIHOMO)));
    }

    #[test]
    fn netsh_parser_handles_english_and_chinese_output_and_dotted_netmasks() {
        let sample = r#"
Rule Name:                            Billow-Rust-Inbound-wsl-tcp-7898
----------------------------------------------------------------------
Enabled:                              Yes
Direction:                            In
Profiles:                             Domain,Private,Public
Grouping:                             Billow Rust
LocalIP:                              Any
RemoteIP:                             172.24.16.0/255.255.240.0
Protocol:                             TCP
LocalPort:                            7898
Action:                               Allow

规则名称:                             Billow-Rust-Inbound-custom-us-udp-10802
----------------------------------------------------------------------
已启用:                               是
方向:                                 入站
协议:                                 UDP
本地端口:                             10802
远程 IP:                              Any
操作:                                 允许

Rule Name:                            Unrelated Windows Rule
Enabled:                              Yes
Direction:                            In
Protocol:                             TCP
LocalPort:                            445
Action:                               Allow
"#;
        let parsed = parse_netsh_rules_output(sample, RULE_PREFIX_RUST);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "Billow-Rust-Inbound-wsl-tcp-7898");
        assert_eq!(parsed[0].remote_addresses, vec!["172.24.16.0/20"]);
        assert_eq!(parsed[0].protocol, FirewallProtocol::Tcp);
        assert_eq!(parsed[0].local_port, 7898);
        assert!(parsed[0].enabled && parsed[0].direction_in && parsed[0].action_allow);

        assert_eq!(parsed[1].name, "Billow-Rust-Inbound-custom-us-udp-10802");
        assert_eq!(parsed[1].protocol, FirewallProtocol::Udp);
        assert_eq!(parsed[1].local_port, 10802);
        assert!(parsed[1].remote_addresses.is_empty());
    }

    #[test]
    fn validation_rejects_injection_and_invalid_addresses() {
        let bad_rule = DesiredFirewallRule {
            name: "Billow-Rust-Inbound-bad;whoami".into(),
            kind: FirewallRuleKind::CustomInbound,
            inbound_id: "bad".into(),
            protocol: FirewallProtocol::Tcp,
            local_port: 8080,
            remote_addresses: vec![],
            program: None,
            description: String::new(),
        };
        assert!(validate_desired_rule(Engine::Rust, &bad_rule).is_err());
        assert!(normalize_remote_address("192.168.1.0/24; calc.exe").is_none());
        assert_eq!(
            normalize_remote_address("172.24.16.1/255.255.240.0").as_deref(),
            Some("172.24.16.0/20")
        );
        // Single-IP COM netmask format (`255.255.255.255`) must not overflow or drop.
        assert_eq!(
            normalize_remote_address("10.0.0.5/255.255.255.255").as_deref(),
            Some("10.0.0.5")
        );
        assert_eq!(
            normalize_remote_address("10.0.0.5/0.0.0.0").as_deref(),
            Some("0.0.0.0/0")
        );
        // Non-contiguous dotted netmasks must be rejected.
        assert!(normalize_remote_address("10.0.0.5/0.0.0.1").is_none());
        assert!(normalize_remote_address("10.0.0.5/255.0.255.0").is_none());
        assert!(normalize_remote_address("10.0.0.5/128.0.0.1").is_none());

        // Drift detection treats desired `10.0.0.5` and COM-returned `10.0.0.5/255.255.255.255` as in sync.
        let desired = plan_custom_inbound_rules(
            Engine::Rust,
            "singleip",
            10805,
            true,
            false,
            &["10.0.0.5".into()],
            None,
        );
        let observed = vec![ObservedFirewallRule {
            name: desired[0].name.clone(),
            enabled: true,
            direction_in: true,
            action_allow: true,
            protocol: FirewallProtocol::Tcp,
            local_port: 10805,
            remote_addresses: normalize_remote_address_list(&[
                "10.0.0.5/255.255.255.255".to_string(),
            ]),
        }];
        let drift = compute_drift(Engine::Rust, &desired, &observed);
        assert!(drift.in_sync, "single IP COM mask must match desired rule: {drift:?}");
    }

    #[test]
    fn firewall_sync_input_propagates_default_program_to_rules_without_override() {
        let default_prog = PathBuf::from(r"C:\ProgramData\Billow-Rust\service\runtime\billow-kernel.exe");
        let explicit_prog = PathBuf::from(r"C:\Custom\proxy.exe");
        let mut rules = plan_main_lan_inbound_rules(Engine::Rust, 7890, true, true, &[], None);
        rules[1].program = Some(explicit_prog.clone());
        let input = FirewallSyncInput::for_edition(Engine::Rust, Some(default_prog.clone()), rules);
        let effective = input.effective_rules();
        assert_eq!(effective[0].program.as_ref(), Some(&default_prog));
        assert_eq!(effective[1].program.as_ref(), Some(&explicit_prog));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_live_firewall_drift_read_runs_safely() {
        let report = detect_drift(Engine::Rust, &[]).expect("read-only firewall query must succeed");
        assert!(report.supported);
        assert_eq!(report.desired_count, 0);
    }
}
