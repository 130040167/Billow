//! Compiled per-application routing, shared-runtime filtering, split-lanes,
//! Tailscale/LAN whitelists, CLI/Job session adjudication and system exemptions (R2, R3).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::config::app_rules::{
    is_loopback_or_lan_ip, AppRuleAction, AppRuleConfig, AppRulesConfig, DefaultAppPolicy,
    LanBypassEntry, RuntimeFilterLogic, SplitLaneAction, SplitLaneConfig,
};
use crate::config::ipnet_like::IpNet;
use crate::config::{Action, Config, PortRange};
use crate::process::{CliSession, LineageNode, MatchOrigin, ProcessLineage, ProcessMetadata};

use super::Target;

/// Outcome of evaluating CLI/Job sessions and `x-billow-app-rules` before the
/// standard Clash rule set runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppRuleDecision {
    /// No app-rule override applied; run standard Clash rules normally.
    Continue,
    /// Delegate to standard Clash rules while carrying matched app/session
    /// metadata (e.g., `Proxy` rule with default split routing, or `DefaultRules` split-lane).
    DelegateToRules(AppMatchMeta),
    /// Concrete routing action chosen by an app rule, split-lane, session,
    /// whitelist bypass, or default app policy.
    Decided {
        action: Action,
        meta: AppMatchMeta,
    },
}

/// Attribution & diagnostic metadata produced by app-rule evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppMatchMeta {
    pub rule_id: Option<String>,
    pub split_lane_id: Option<String>,
    pub session_id: Option<String>,
    pub origin: MatchOrigin,
    pub allow_quic: Option<bool>,
    pub target_name: Option<String>,
    pub target_missing: bool,
    pub fail_closed: bool,
    pub kill_switch: bool,
    pub strict_session: bool,
    /// True when `Action::Direct` was explicitly granted by a Tailscale/LAN
    /// whitelist bypass or an explicit `SplitLaneAction::Direct` lane
    /// (never DNS 53/853, never blocked IPv6).
    pub explicit_direct_bypass: bool,
    pub default_proxy_fallback: bool,
    pub unmatched_direct: bool,
    pub ipv6_blocked: bool,
    pub dns_bypass_blocked: bool,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct CompiledAppRules {
    config: AppRulesConfig,
    tailscale_v4: IpNet,
    tailscale_v6: IpNet,
    rules: Vec<CompiledAppRule>,
    extra_exempt_procs: Vec<String>,
    extra_exempt_paths: Vec<String>,
    current_pid: u32,
}

#[derive(Debug, Clone)]
struct CompiledAppRule {
    raw: AppRuleConfig,
    process_names_lower: Vec<String>,
    process_paths_norm: Vec<String>,
    dir_prefixes_norm: Vec<String>,
    msix_families_lower: Vec<String>,
    cmdline_patterns_lower: Vec<String>,
    cwd_prefixes_norm: Vec<String>,
    split_lanes: Vec<CompiledSplitLane>,
}

#[derive(Debug, Clone)]
struct CompiledSplitLane {
    raw: SplitLaneConfig,
    child_processes_lower: Vec<String>,
    domain_patterns: Vec<CompiledDomainPattern>,
}

#[derive(Debug, Clone)]
enum CompiledDomainPattern {
    Exact(String),
    /// `+.example.com` matches `example.com` and any subdomain `*.example.com`.
    SuffixIncludingRoot(String),
    /// `*.example.com` matches any subdomain of `example.com`.
    SubdomainOnly(String),
    /// Generic wildcard pattern containing `*` or `?`.
    Wildcard(String),
}

impl CompiledDomainPattern {
    fn compile(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(rest) = trimmed.strip_prefix("+.") {
            if !rest.is_empty() {
                return Some(Self::SuffixIncludingRoot(rest.to_string()));
            }
        }
        if let Some(rest) = trimmed.strip_prefix("*.") {
            if !rest.is_empty() && !rest.contains('*') && !rest.contains('?') {
                return Some(Self::SubdomainOnly(rest.to_string()));
            }
        }
        if trimmed.contains('*') || trimmed.contains('?') {
            return Some(Self::Wildcard(trimmed));
        }
        Some(Self::Exact(trimmed))
    }

    fn matches(&self, host_lower: &str) -> bool {
        if host_lower.is_empty() {
            return false;
        }
        match self {
            Self::Exact(d) => host_lower == d,
            Self::SuffixIncludingRoot(root) => {
                host_lower == root
                    || (host_lower.len() > root.len()
                        && host_lower.ends_with(root.as_str())
                        && host_lower.as_bytes()[host_lower.len() - root.len() - 1] == b'.')
            }
            Self::SubdomainOnly(root) => {
                host_lower.len() > root.len()
                    && host_lower.ends_with(root.as_str())
                    && host_lower.as_bytes()[host_lower.len() - root.len() - 1] == b'.'
            }
            Self::Wildcard(pat) => wildcard_match(pat, host_lower),
        }
    }
}

impl CompiledAppRules {
    pub fn compile(config: &AppRulesConfig) -> Option<Self> {
        if !config.enabled {
            return None;
        }
        let rules = config.rules.iter().map(CompiledAppRule::compile).collect();
        let extra_exempt_procs = config
            .extra_system_exempt_processes
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let extra_exempt_paths = config
            .extra_system_exempt_paths
            .iter()
            .map(|s| normalize_path(s))
            .collect();
        Some(Self {
            config: config.clone(),
            tailscale_v4: IpNet::new(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 0)), 10)
                .expect("valid Tailscale IPv4 CIDR"),
            tailscale_v6: IpNet::new(
                IpAddr::V6(Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0)),
                48,
            )
            .expect("valid Tailscale IPv6 CIDR"),
            rules,
            extra_exempt_procs,
            extra_exempt_paths,
            current_pid: std::process::id(),
        })
    }

    pub fn drop_quic_by_default(&self) -> bool {
        self.config.drop_quic_by_default()
    }

    pub fn default_gateways(&self) -> &[IpAddr] {
        &self.config.default_gateways
    }

    pub fn lan_whitelist(&self) -> &[LanBypassEntry] {
        &self.config.lan_bypass_whitelist
    }

    /// Query the effective per-rule / session `allow_quic` override for a target
    /// (wired into `Tunnel::set_quic_policy_hook`).
    pub fn quic_override_for_target(&self, target: &Target) -> Option<bool> {
        if let Some(allow) = target.app_allow_quic {
            return Some(allow);
        }
        if let Some(lineage) = &target.process_lineage {
            if let Some(allow) = lineage.allow_quic {
                return Some(allow);
            }
        }
        if let Some((rule, _origin)) = self.find_matching_rule(target) {
            if rule.raw.action == AppRuleAction::Proxy {
                let leaf_name = leaf_process_name(target);
                let host_lower = target.rule_host().trim().trim_end_matches('.').to_ascii_lowercase();
                for lane in &rule.split_lanes {
                    if lane.matches(&leaf_name, &host_lower) {
                        return lane.raw.allow_quic.or(rule.raw.allow_quic);
                    }
                }
                return rule.raw.allow_quic;
            }
        }
        None
    }

    /// Evaluate a registered CLI / Job / Shim session (takes strict priority
    /// over static app rules even when `x-billow-app-rules` is disabled).
    pub fn evaluate_session(
        session: &CliSession,
        lineage: &ProcessLineage,
        target: &Target,
        config: &Config,
        app_rules: Option<&CompiledAppRules>,
        ipv6_blocked: bool,
        never_direct_dns_ports: bool,
    ) -> AppRuleDecision {
        let is_dns_port = is_dns_port(target.port);
        let is_ipv6_dst = target.ip.is_some_and(|ip| ip.to_canonical().is_ipv6());
        let effective_ipv6_blocked = ipv6_blocked || session.strict;

        let base_meta = || AppMatchMeta {
            rule_id: session.rule_id.clone(),
            split_lane_id: None,
            session_id: Some(session.session_id.clone()),
            origin: lineage.origin,
            allow_quic: Some(session.allow_quic),
            target_name: session.target.clone(),
            target_missing: false,
            fail_closed: session.fail_closed || session.strict,
            kill_switch: session.strict,
            strict_session: session.strict,
            explicit_direct_bypass: false,
            default_proxy_fallback: false,
            unmatched_direct: false,
            ipv6_blocked: false,
            dns_bypass_blocked: false,
            label: format!("session:{}", session.session_id),
        };

        // IPv6 blocking (either global `ipv6: false` or `--strict` independent IPv6 block)
        // always takes priority over any direct bypass or target (R2, R6).
        if effective_ipv6_blocked && is_ipv6_dst {
            let mut meta = base_meta();
            meta.ipv6_blocked = true;
            return AppRuleDecision::Decided {
                action: Action::Reject,
                meta,
            };
        }

        // Session Tailscale / LAN direct bypasses (strictly forbidden on DNS ports 53/853
        // and never bypassing IPv6 when IPv6 blocking is active).
        if !is_dns_port {
            if session.bypass_tailscale && matches_tailscale_ip(target.ip, effective_ipv6_blocked) {
                let mut meta = base_meta();
                meta.explicit_direct_bypass = true;
                meta.label = format!("session:{}:tailscale", session.session_id);
                return AppRuleDecision::Decided {
                    action: Action::Direct,
                    meta,
                };
            }
            if session.bypass_lan {
                if let Some(compiled) = app_rules {
                    if compiled.matches_lan_whitelist(
                        target.ip,
                        target.port,
                        effective_ipv6_blocked,
                        &[],
                    ) {
                        let mut meta = base_meta();
                        meta.explicit_direct_bypass = true;
                        meta.label = format!("session:{}:lan-whitelist", session.session_id);
                        return AppRuleDecision::Decided {
                            action: Action::Direct,
                            meta,
                        };
                    }
                } else if target.ip.is_some_and(|ip| {
                    (!effective_ipv6_blocked || ip.to_canonical().is_ipv4())
                        && is_loopback_or_lan_ip(ip)
                }) {
                    let mut meta = base_meta();
                    meta.explicit_direct_bypass = true;
                    meta.label = format!("session:{}:lan", session.session_id);
                    return AppRuleDecision::Decided {
                        action: Action::Direct,
                        meta,
                    };
                }
            }
        }

        if let Some(target_name) = session.target.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if target_name.eq_ignore_ascii_case("DIRECT") {
                if session.strict || (never_direct_dns_ports && is_dns_port) {
                    let mut meta = base_meta();
                    meta.dns_bypass_blocked = is_dns_port;
                    return AppRuleDecision::Decided {
                        action: Action::Reject,
                        meta,
                    };
                }
                return AppRuleDecision::Decided {
                    action: Action::Direct,
                    meta: base_meta(),
                };
            }
            if target_name.eq_ignore_ascii_case("DEFAULT") || target_name.eq_ignore_ascii_case("RULE") {
                return AppRuleDecision::DelegateToRules(base_meta());
            }
            if let Some(action) = config.outbound_name(target_name) {
                if matches!(action, Action::Direct) && (session.strict || (never_direct_dns_ports && is_dns_port)) {
                    let mut meta = base_meta();
                    meta.dns_bypass_blocked = is_dns_port;
                    return AppRuleDecision::Decided {
                        action: Action::Reject,
                        meta,
                    };
                }
                return AppRuleDecision::Decided {
                    action,
                    meta: base_meta(),
                };
            }
            // Target missing in current config.
            let mut meta = base_meta();
            meta.target_missing = true;
            if session.strict || session.fail_closed {
                return AppRuleDecision::Decided {
                    action: Action::Reject,
                    meta,
                };
            }
            return AppRuleDecision::DelegateToRules(meta);
        }

        AppRuleDecision::DelegateToRules(base_meta())
    }

    /// Evaluate `x-billow-app-rules` against `target` (after process & lineage
    /// lookup).
    pub fn evaluate(
        &self,
        target: &Target,
        ipv6_blocked: bool,
        never_direct_dns_ports: bool,
        extra_default_gateways: &[IpAddr],
    ) -> AppRuleDecision {
        let is_dns = is_dns_port(target.port);
        let is_ipv6_dst = target.ip.is_some_and(|ip| ip.to_canonical().is_ipv6());

        // 1. Explicit per-app rule match (leaf direct -> ancestor parent/tombstone).
        if let Some((rule, origin)) = self.find_matching_rule(target) {
            return self.apply_matched_rule(
                rule,
                origin,
                target,
                is_dns,
                is_ipv6_dst,
                ipv6_blocked,
                never_direct_dns_ports,
                extra_default_gateways,
            );
        }

        // 2. Default policy for unmatched apps (with automatic system exemptions).
        let default_meta = |label: &str| AppMatchMeta {
            rule_id: None,
            split_lane_id: None,
            session_id: None,
            origin: MatchOrigin::Default,
            allow_quic: None,
            target_name: self.config.default_target.clone(),
            target_missing: false,
            fail_closed: false,
            kill_switch: false,
            strict_session: false,
            explicit_direct_bypass: false,
            default_proxy_fallback: false,
            unmatched_direct: false,
            ipv6_blocked: false,
            dns_bypass_blocked: false,
            label: label.to_string(),
        };

        // Redline (R2): IPv6 block always takes priority over every default
        // policy (Direct / Proxy / Block) and over any system/LAN exemption.
        if ipv6_blocked && is_ipv6_dst {
            let mut meta = default_meta("app-default:ipv6-blocked");
            meta.ipv6_blocked = true;
            return AppRuleDecision::Decided {
                action: Action::Reject,
                meta,
            };
        }

        let exempt = self.is_system_exempt(target, is_dns, ipv6_blocked);
        match self.config.default_policy {
            DefaultAppPolicy::Direct => {
                if never_direct_dns_ports && is_dns {
                    let mut meta = default_meta("app-default:direct:dns-protected");
                    meta.dns_bypass_blocked = true;
                    return AppRuleDecision::DelegateToRules(meta);
                }
                let mut meta = default_meta("app-default:direct");
                meta.unmatched_direct = !exempt;
                AppRuleDecision::Decided {
                    action: Action::Direct,
                    meta,
                }
            }
            DefaultAppPolicy::Proxy => {
                if exempt {
                    if never_direct_dns_ports && is_dns {
                        let mut meta = default_meta("app-default:exempt:dns");
                        meta.dns_bypass_blocked = true;
                        return AppRuleDecision::DelegateToRules(meta);
                    }
                    return AppRuleDecision::Decided {
                        action: Action::Direct,
                        meta: default_meta("app-default:system-exempt"),
                    };
                }
                if let Some(action) = self.config.default_target_action {
                    if matches!(action, Action::Direct) && never_direct_dns_ports && is_dns {
                        let mut meta = default_meta("app-default:proxy:dns-protected");
                        meta.dns_bypass_blocked = true;
                        return AppRuleDecision::Decided {
                            action: Action::Reject,
                            meta,
                        };
                    }
                    let mut meta = default_meta("app-default:proxy");
                    meta.default_proxy_fallback = true;
                    AppRuleDecision::Decided { action, meta }
                } else {
                    let mut meta = default_meta("app-default:proxy");
                    meta.default_proxy_fallback = true;
                    meta.target_missing = self.config.default_target_missing;
                    AppRuleDecision::DelegateToRules(meta)
                }
            }
            DefaultAppPolicy::Block => {
                if exempt {
                    if never_direct_dns_ports && is_dns {
                        let mut meta = default_meta("app-default:exempt:dns");
                        meta.dns_bypass_blocked = true;
                        return AppRuleDecision::DelegateToRules(meta);
                    }
                    return AppRuleDecision::Decided {
                        action: Action::Direct,
                        meta: default_meta("app-default:system-exempt"),
                    };
                }
                AppRuleDecision::Decided {
                    action: Action::Reject,
                    meta: default_meta("app-default:block"),
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_matched_rule(
        &self,
        rule: &CompiledAppRule,
        origin: MatchOrigin,
        target: &Target,
        is_dns: bool,
        is_ipv6_dst: bool,
        ipv6_blocked: bool,
        never_direct_dns_ports: bool,
        extra_default_gateways: &[IpAddr],
    ) -> AppRuleDecision {
        let base_meta = || AppMatchMeta {
            rule_id: Some(rule.raw.id.clone()),
            split_lane_id: None,
            session_id: None,
            origin,
            allow_quic: rule.raw.allow_quic,
            target_name: rule.raw.target.clone(),
            target_missing: rule.raw.target_missing,
            fail_closed: rule.raw.fail_closed || rule.raw.kill_switch,
            kill_switch: rule.raw.kill_switch,
            strict_session: false,
            explicit_direct_bypass: false,
            default_proxy_fallback: false,
            unmatched_direct: false,
            ipv6_blocked: false,
            dns_bypass_blocked: false,
            label: format!("app-rule:{}", rule.raw.id),
        };

        match rule.raw.action {
            AppRuleAction::Block => AppRuleDecision::Decided {
                action: Action::Reject,
                meta: base_meta(),
            },
            AppRuleAction::Direct => {
                if never_direct_dns_ports && is_dns {
                    let mut meta = base_meta();
                    meta.dns_bypass_blocked = true;
                    return AppRuleDecision::Decided {
                        action: Action::Reject,
                        meta,
                    };
                }
                if ipv6_blocked && is_ipv6_dst {
                    let mut meta = base_meta();
                    meta.ipv6_blocked = true;
                    return AppRuleDecision::Decided {
                        action: Action::Reject,
                        meta,
                    };
                }
                AppRuleDecision::Decided {
                    action: Action::Direct,
                    meta: base_meta(),
                }
            }
            AppRuleAction::Proxy => {
                // IPv6 block redline always beats IPv6 direct whitelists.
                if ipv6_blocked && is_ipv6_dst {
                    let mut meta = base_meta();
                    meta.ipv6_blocked = true;
                    return AppRuleDecision::Decided {
                        action: Action::Reject,
                        meta,
                    };
                }

                // Direct whitelists (strictly forbidden on DNS ports 53/853).
                if !is_dns {
                    if rule.raw.bypass_tailscale && self.matches_tailscale(target.ip, ipv6_blocked) {
                        let mut meta = base_meta();
                        meta.explicit_direct_bypass = true;
                        meta.label = format!("app-rule:{}:tailscale", rule.raw.id);
                        return AppRuleDecision::Decided {
                            action: Action::Direct,
                            meta,
                        };
                    }
                    if rule.raw.bypass_lan_whitelist
                        && self.matches_lan_whitelist(
                            target.ip,
                            target.port,
                            ipv6_blocked,
                            extra_default_gateways,
                        )
                    {
                        let mut meta = base_meta();
                        meta.explicit_direct_bypass = true;
                        meta.label = format!("app-rule:{}:lan-whitelist", rule.raw.id);
                        return AppRuleDecision::Decided {
                            action: Action::Direct,
                            meta,
                        };
                    }
                }

                // Priority-ordered split-lanes (max 16).
                if !rule.split_lanes.is_empty() {
                    let leaf_name = leaf_process_name(target);
                    let host_lower = target
                        .rule_host()
                        .trim()
                        .trim_end_matches('.')
                        .to_ascii_lowercase();
                    for lane in &rule.split_lanes {
                        if !lane.matches(&leaf_name, &host_lower) {
                            continue;
                        }
                        let mut meta = base_meta();
                        meta.split_lane_id = Some(lane.raw.id.clone());
                        meta.allow_quic = lane.raw.allow_quic.or(rule.raw.allow_quic);
                        meta.label = format!("app-rule:{}:lane:{}", rule.raw.id, lane.raw.id);

                        match &lane.raw.action {
                            SplitLaneAction::Direct => {
                                // Redline: DNS ports 53/853 NEVER bypass via direct split-lane.
                                if is_dns {
                                    continue;
                                }
                                meta.explicit_direct_bypass = true;
                                return AppRuleDecision::Decided {
                                    action: Action::Direct,
                                    meta,
                                };
                            }
                            SplitLaneAction::Block => {
                                return AppRuleDecision::Decided {
                                    action: Action::Reject,
                                    meta,
                                };
                            }
                            SplitLaneAction::DefaultRules => {
                                return AppRuleDecision::DelegateToRules(meta);
                            }
                            SplitLaneAction::Target {
                                name,
                                resolved,
                                target_missing,
                            } => {
                                meta.target_name = Some(name.clone());
                                meta.target_missing = *target_missing;
                                if *target_missing && (rule.raw.fail_closed || rule.raw.kill_switch)
                                {
                                    return AppRuleDecision::Decided {
                                        action: Action::Reject,
                                        meta,
                                    };
                                }
                                if let Some(action) = resolved {
                                    if matches!(action, Action::Direct) && is_dns {
                                        continue;
                                    }
                                    return AppRuleDecision::Decided {
                                        action: *action,
                                        meta,
                                    };
                                }
                                return AppRuleDecision::DelegateToRules(meta);
                            }
                        }
                    }
                }

                // Primary proxy target.
                let meta = base_meta();
                if rule.raw.target_missing && (rule.raw.fail_closed || rule.raw.kill_switch) {
                    return AppRuleDecision::Decided {
                        action: Action::Reject,
                        meta,
                    };
                }
                if let Some(action) = rule.raw.resolved_action {
                    if matches!(action, Action::Direct) && (rule.raw.kill_switch || (never_direct_dns_ports && is_dns)) {
                        let mut blocked = meta;
                        blocked.dns_bypass_blocked = is_dns;
                        return AppRuleDecision::Decided {
                            action: Action::Reject,
                            meta: blocked,
                        };
                    }
                    AppRuleDecision::Decided { action, meta }
                } else {
                    AppRuleDecision::DelegateToRules(meta)
                }
            }
        }
    }

    fn find_matching_rule(&self, target: &Target) -> Option<(&CompiledAppRule, MatchOrigin)> {
        if let Some(lineage) = &target.process_lineage {
            let leaf_raw_cmdline = target
                .process_metadata
                .as_deref()
                .and_then(|m| m.cmdline.as_deref());
            let mut saw_tombstone = false;
            for (depth, node) in lineage.chain.iter().enumerate() {
                if node.tombstone {
                    saw_tombstone = true;
                }
                let raw_cmd = if depth == 0 { leaf_raw_cmdline } else { None };
                for rule in &self.rules {
                    if !rule.raw.enabled {
                        continue;
                    }
                    if depth > 0 && !rule.raw.inherit_children {
                        continue;
                    }
                    if rule.matches_node(node, raw_cmd) {
                        let origin = if depth == 0 {
                            MatchOrigin::Direct
                        } else if saw_tombstone {
                            MatchOrigin::Tombstone
                        } else {
                            MatchOrigin::Parent
                        };
                        return Some((rule, origin));
                    }
                }
            }
            // Fallback to inherited rule_id cached on a tombstone ancestor.
            if let Some(rule_id) = lineage.matched_rule_id.as_deref() {
                if let Some(rule) = self
                    .rules
                    .iter()
                    .find(|r| r.raw.enabled && r.raw.inherit_children && r.raw.id == rule_id)
                {
                    let origin = match lineage.origin {
                        MatchOrigin::Default => MatchOrigin::Tombstone,
                        other => other,
                    };
                    return Some((rule, origin));
                }
            }
            return None;
        }

        // Fallback when only process metadata or legacy process_name/process_path is available.
        if let Some(meta) = target.process_metadata.as_deref() {
            let node = meta.to_lineage_node(false);
            for rule in &self.rules {
                if rule.raw.enabled && rule.matches_node(&node, meta.cmdline.as_deref()) {
                    return Some((rule, MatchOrigin::Direct));
                }
            }
            return None;
        }

        if target.process_name.is_some() || target.process_path.is_some() {
            let synth = LineageNode {
                pid: target.process_pid.unwrap_or(0),
                creation_time: 0,
                ppid: None,
                name: target.process_name.clone().unwrap_or_default(),
                image_path: target.process_path.clone(),
                redacted_cmdline: None,
                cwd: None,
                msix_package_family: None,
                tombstone: false,
            };
            for rule in &self.rules {
                if rule.raw.enabled && rule.matches_node(&synth, None) {
                    return Some((rule, MatchOrigin::Direct));
                }
            }
        }
        None
    }

    fn matches_tailscale(&self, ip: Option<IpAddr>, ipv6_blocked: bool) -> bool {
        let Some(ip) = ip.map(|ip| ip.to_canonical()) else {
            return false;
        };
        match ip {
            IpAddr::V4(_) => self.tailscale_v4.contains(ip),
            IpAddr::V6(_) => !ipv6_blocked && self.tailscale_v6.contains(ip),
        }
    }

    pub fn matches_lan_whitelist(
        &self,
        ip: Option<IpAddr>,
        dst_port: u16,
        ipv6_blocked: bool,
        extra_default_gateways: &[IpAddr],
    ) -> bool {
        if is_dns_port(dst_port) {
            return false;
        }
        let Some(ip) = ip.map(|ip| ip.to_canonical()) else {
            return false;
        };
        if ipv6_blocked && ip.is_ipv6() {
            return false;
        }
        if self.config.default_gateways.contains(&ip)
            || extra_default_gateways.iter().any(|gw| gw.to_canonical() == ip)
        {
            return false;
        }
        self.config.lan_bypass_whitelist.iter().any(|entry| {
            entry.net.contains(ip) && matches_port_ranges(&entry.ports, dst_port)
        })
    }

    /// Automatic system exemption for Default Proxy / Default Block policies (R2):
    /// system core directory components, Windows Defender, protected system
    /// processes, Billow/kernel own processes, and loopback/LAN addresses (never 53/853).
    fn is_system_exempt(&self, target: &Target, is_dns: bool, ipv6_blocked: bool) -> bool {
        if !is_dns {
            if let Some(ip) = target.ip.map(|ip| ip.to_canonical()) {
                if (!ipv6_blocked || ip.is_ipv4()) && is_loopback_or_lan_ip(ip) {
                    return true;
                }
            }
        }
        if target.process_pid == Some(self.current_pid) {
            return true;
        }
        let name = leaf_process_name(target);
        let path_norm = leaf_process_path(target).map(|p| normalize_path(&p));
        if is_builtin_exempt_process(&name, path_norm.as_deref()) {
            return true;
        }
        if !name.is_empty()
            && self
                .extra_exempt_procs
                .iter()
                .any(|pat| wildcard_match(pat, &name))
        {
            return true;
        }
        if let Some(path) = path_norm.as_deref() {
            if self
                .extra_exempt_paths
                .iter()
                .any(|prefix| path_matches_dir_prefix(path, prefix))
            {
                return true;
            }
        }
        false
    }
}

impl CompiledAppRule {
    fn compile(raw: &AppRuleConfig) -> Self {
        Self {
            raw: raw.clone(),
            process_names_lower: raw
                .process_names
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            process_paths_norm: raw.process_paths.iter().map(|s| normalize_path(s)).collect(),
            dir_prefixes_norm: raw.dir_prefixes.iter().map(|s| normalize_path(s)).collect(),
            msix_families_lower: raw
                .msix_package_families
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            cmdline_patterns_lower: raw
                .cmdline_patterns
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            cwd_prefixes_norm: raw.cwd_prefixes.iter().map(|s| normalize_path(s)).collect(),
            split_lanes: raw.split_lanes.iter().map(CompiledSplitLane::compile).collect(),
        }
    }

    fn matches_node(&self, node: &LineageNode, raw_cmdline: Option<&str>) -> bool {
        if !self.matches_identity(node) {
            return false;
        }
        let has_cmd = !self.cmdline_patterns_lower.is_empty();
        let has_cwd = !self.cwd_prefixes_norm.is_empty();
        if !has_cmd && !has_cwd {
            return true;
        }
        let cmd_ok = if has_cmd {
            self.matches_cmdline(raw_cmdline, node.redacted_cmdline.as_deref())
        } else {
            false
        };
        let cwd_ok = if has_cwd {
            node.cwd
                .as_deref()
                .map(normalize_path)
                .is_some_and(|cwd| {
                    self.cwd_prefixes_norm
                        .iter()
                        .any(|prefix| path_matches_dir_prefix(&cwd, prefix))
                })
        } else {
            false
        };
        match (has_cmd, has_cwd, self.raw.filter_logic) {
            (true, true, RuntimeFilterLogic::And) => cmd_ok && cwd_ok,
            (true, true, RuntimeFilterLogic::Or) => cmd_ok || cwd_ok,
            (true, false, _) => cmd_ok,
            (false, true, _) => cwd_ok,
            (false, false, _) => true,
        }
    }

    fn matches_identity(&self, node: &LineageNode) -> bool {
        if !self.msix_families_lower.is_empty() {
            if let Some(family) = node.msix_package_family.as_deref() {
                let lower = family.to_ascii_lowercase();
                if self.msix_families_lower.iter().any(|f| f == &lower) {
                    return true;
                }
            }
        }
        if let Some(path) = node.image_path.as_deref() {
            let norm = normalize_path(path);
            if self.process_paths_norm.iter().any(|p| p == &norm) {
                return true;
            }
            if self
                .dir_prefixes_norm
                .iter()
                .any(|prefix| path_matches_dir_prefix(&norm, prefix))
            {
                return true;
            }
        }
        if !self.process_names_lower.is_empty() {
            let mut candidates = Vec::with_capacity(2);
            if !node.name.is_empty() {
                candidates.push(node.name.to_ascii_lowercase());
            }
            if let Some(path) = node.image_path.as_deref() {
                if let Some(file) = file_name_lower(path) {
                    if !candidates.contains(&file) {
                        candidates.push(file);
                    }
                }
            }
            for cand in &candidates {
                if self
                    .process_names_lower
                    .iter()
                    .any(|pat| wildcard_match(pat, cand))
                {
                    return true;
                }
            }
        }
        false
    }

    fn matches_cmdline(&self, raw_cmdline: Option<&str>, redacted_cmdline: Option<&str>) -> bool {
        for candidate in [raw_cmdline, redacted_cmdline].into_iter().flatten() {
            let lower = candidate.to_ascii_lowercase();
            if self.cmdline_patterns_lower.iter().any(|pat| {
                if pat.contains('*') || pat.contains('?') {
                    wildcard_match(pat, &lower)
                } else {
                    lower.contains(pat.as_str())
                }
            }) {
                return true;
            }
        }
        false
    }
}

impl CompiledSplitLane {
    fn compile(raw: &SplitLaneConfig) -> Self {
        let mut domain_patterns = Vec::new();
        for pat in &raw.domains {
            if let Some(compiled) = CompiledDomainPattern::compile(pat) {
                domain_patterns.push(compiled);
            }
        }
        for preset in &raw.presets {
            for pat in preset.domains() {
                if let Some(compiled) = CompiledDomainPattern::compile(pat) {
                    domain_patterns.push(compiled);
                }
            }
        }
        Self {
            raw: raw.clone(),
            child_processes_lower: raw
                .child_processes
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect(),
            domain_patterns,
        }
    }

    fn matches(&self, leaf_process_lower: &str, host_lower: &str) -> bool {
        if !self.raw.enabled {
            return false;
        }
        let has_proc = !self.child_processes_lower.is_empty();
        let has_dom = !self.domain_patterns.is_empty();
        if !has_proc && !has_dom {
            return false;
        }
        let proc_ok = if has_proc {
            !leaf_process_lower.is_empty()
                && self
                    .child_processes_lower
                    .iter()
                    .any(|pat| wildcard_match(pat, leaf_process_lower))
        } else {
            true
        };
        let dom_ok = if has_dom {
            !host_lower.is_empty() && self.domain_patterns.iter().any(|p| p.matches(host_lower))
        } else {
            true
        };
        proc_ok && dom_ok
    }
}

pub fn is_dns_port(port: u16) -> bool {
    port == 53 || port == 853
}

fn matches_tailscale_ip(ip: Option<IpAddr>, ipv6_blocked: bool) -> bool {
    let Some(ip) = ip.map(|ip| ip.to_canonical()) else {
        return false;
    };
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        IpAddr::V6(v6) => {
            if ipv6_blocked {
                return false;
            }
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

fn matches_port_ranges(ranges: &[PortRange], port: u16) -> bool {
    if ranges.is_empty() {
        return true;
    }
    ranges.iter().any(|&(start, end)| (start..=end).contains(&port))
}

fn leaf_process_name(target: &Target) -> String {
    if let Some(meta) = target.process_metadata.as_deref() {
        let name = meta.display_name();
        if !name.is_empty() && !name.starts_with("pid:") {
            return name.to_ascii_lowercase();
        }
    }
    if let Some(name) = target.process_name.as_deref().filter(|s| !s.is_empty()) {
        return name.to_ascii_lowercase();
    }
    if let Some(path) = target.process_path.as_deref() {
        if let Some(file) = file_name_lower(path) {
            return file;
        }
    }
    String::new()
}

fn leaf_process_path(target: &Target) -> Option<String> {
    target
        .process_metadata
        .as_deref()
        .and_then(|m| m.image_path.clone())
        .or_else(|| target.process_path.clone())
}

fn file_name_lower(path: &str) -> Option<String> {
    path.rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .map(|s| s.to_ascii_lowercase())
}

/// Normalize path separators (`\` -> `/`), trim trailing slashes (preserving `/` or `c:/`),
/// and lowercase for case-insensitive matching on Windows / macOS.
fn normalize_path(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') {
        // Keep Windows drive root like "c:/" intact.
        if s.len() == 3 && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }
    // Normalize case consistently across Windows paths (e.g., C:/...) and macOS.
    if cfg!(any(windows, target_os = "macos"))
        || (s.len() >= 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':')
    {
        s.make_ascii_lowercase();
    }
    s
}

/// Directory-boundary prefix check: `/opt/app` matches `/opt/app` and `/opt/app/bin`,
/// but NEVER `/opt/app2`.
fn path_matches_dir_prefix(path: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return false;
    }
    if path == prefix {
        return true;
    }
    if prefix == "/" || (prefix.len() == 3 && prefix.ends_with(":/")) {
        return path.starts_with(prefix);
    }
    path.starts_with(prefix) && path.as_bytes().get(prefix.len()) == Some(&b'/')
}

/// Case-sensitive glob matcher supporting `*` (any sequence) and `?` (single char).
/// Callers pass lowercased strings for case-insensitive matching.
pub fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn is_builtin_exempt_process(name_lower: &str, path_norm: Option<&str>) -> bool {
    const OWN_AND_PROTECTED: &[&str] = &[
        // Billow & kernel own processes (anti-loop)
        "billow",
        "billow.exe",
        "billow-desktop",
        "billow-desktop.exe",
        "billow-kernel",
        "billow-kernel.exe",
        "billow-service",
        "billow-service.exe",
        "billow-cli",
        "billow-cli.exe",
        "billow.com",
        "mihomo",
        "mihomo.exe",
        // Windows protected system & Defender processes
        "system",
        "registry",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "services.exe",
        "lsass.exe",
        "svchost.exe",
        "winlogon.exe",
        "fontdrvhost.exe",
        "dwm.exe",
        "msmpeng.exe",
        "nissrv.exe",
        "mpcmdrun.exe",
        "securityhealthservice.exe",
        "sgrmbroker.exe",
        "spoolsv.exe",
        "wudfhost.exe",
        // macOS / Linux core system daemons
        "launchd",
        "mdnsresponder",
        "configd",
        "trustd",
        "systemd",
        "systemd-resolved",
        "networkmanager",
        "dhclient",
    ];
    if !name_lower.is_empty() && OWN_AND_PROTECTED.contains(&name_lower) {
        return true;
    }
    if let Some(path) = path_norm {
        let lower = path.to_ascii_lowercase();
        const EXEMPT_DIR_MARKERS: &[&str] = &[
            "/windows/system32/",
            "/windows/syswow64/",
            "/program files/windows defender/",
            "/programdata/microsoft/windows defender/",
            "/system/library/",
            "/usr/libexec/",
            "/usr/lib/systemd/",
            "/lib/systemd/",
        ];
        if EXEMPT_DIR_MARKERS.iter().any(|m| lower.contains(m))
            || lower.starts_with("c:/windows/system32")
            || lower.starts_with("c:/windows/syswow64")
            || lower.starts_with("/system/")
        {
            return true;
        }
    }
    false
}

/// Helper to build a synthetic `ProcessMetadata` when only name/path/pid are known.
pub fn fallback_metadata(target: &Target) -> Option<ProcessMetadata> {
    if let Some(meta) = target.process_metadata.as_deref() {
        return Some(meta.clone());
    }
    let pid = target.process_pid?;
    Some(ProcessMetadata {
        pid,
        creation_time: 0,
        ppid: None,
        name: target.process_name.clone(),
        image_path: target.process_path.clone(),
        cmdline: None,
        redacted_cmdline: None,
        cwd: None,
        msix_package_family: None,
        uid: target.uid,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::load_config;
    use crate::process::{CliSession, ProcessLineageTracker};

    fn compile_app_rules(yaml: &str) -> (Config, CompiledAppRules) {
        let loaded = load_config(yaml, "test.yaml").expect("valid config");
        let compiled = CompiledAppRules::compile(&loaded.config.app_rules).expect("active app rules");
        (loaded.config, compiled)
    }

    fn meta(
        pid: u32,
        ppid: Option<u32>,
        name: &str,
        path: &str,
        cmdline: Option<&str>,
        cwd: Option<&str>,
        msix: Option<&str>,
    ) -> ProcessMetadata {
        ProcessMetadata {
            pid,
            creation_time: 100 + u64::from(pid),
            ppid,
            name: Some(name.to_string()),
            image_path: Some(path.to_string()),
            cmdline: cmdline.map(str::to_string),
            redacted_cmdline: cmdline.map(str::to_string),
            cwd: cwd.map(str::to_string),
            msix_package_family: msix.map(str::to_string),
            uid: None,
        }
    }

    #[test]
    fn evaluates_proxy_direct_block_msix_shared_runtime_and_split_lanes_with_dns_redline() {
        let yaml = r#"
mixed-port: 0
proxies:
  - name: jp-node
    type: socks5
    server: 127.0.0.1
    port: 1080
  - name: us-bulk
    type: socks5
    server: 127.0.0.1
    port: 1081
proxy-groups:
  - name: JP-Group
    type: select
    proxies: [jp-node]
x-billow-app-rules:
  enabled: true
  default-policy: direct
  default-gateways: ["192.168.1.1"]
  lan-bypass-whitelist:
    - "192.168.1.0/24"
    - "fd00:1234::/64"
  rules:
    - id: ide
      action: proxy
      target: JP-Group
      process-name: cursor.exe
      bypass-tailscale: true
      bypass-lan-whitelist: true
      allow-quic: false
      split-lanes:
        - id: npm-lane
          priority: 1
          child-process: npm.exe
          presets: ["dev_package_managers"]
          action: target
          target: us-bulk
          allow-quic: true
        - id: gh-direct
          priority: 2
          presets: ["github_releases"]
          action: direct
    - id: wt-msix
      action: proxy
      target: jp-node
      msix-package-family: "Microsoft.WindowsTerminal_8wekyb3d8bbwe"
    - id: node-ai
      action: proxy
      target: JP-Group
      process-name: node.exe
      cmdline-patterns: ["*agent*"]
      cwd-prefixes: ["C:\\work\\proj"]
      filter-logic: and
    - id: blocked-app
      action: block
      process-name: telemetry.exe
"#;
        let (_cfg, compiled) = compile_app_rules(yaml);
        let tracker = ProcessLineageTracker::new();

        // 1. IDE spawns cmd.exe (which exits -> tombstone), cmd.exe spawns npm.exe.
        let cursor = meta(10, None, "cursor.exe", "C:\\Apps\\Cursor\\cursor.exe", None, None, None);
        let cmd = meta(20, Some(10), "cmd.exe", "C:\\Windows\\System32\\cmd.exe", None, None, None);
        let npm = meta(30, Some(20), "npm.exe", "C:\\Program Files\\nodejs\\npm.exe", None, None, None);
        tracker.observe_live(cursor.clone());
        tracker.observe_live(cmd.clone());
        tracker.mark_exited(20);
        let lineage = tracker.resolve_lineage_with(
            npm.clone(),
            |pid| (pid == 10).then(|| cursor.clone()),
            |_, _| false,
        );

        // npm.exe hitting registry.npmjs.org -> inherits IDE rule via tombstone & matches npm-lane -> us-bulk.
        let target = Target::new("registry.npmjs.org", None)
            .with_port(443)
            .with_process_metadata(Arc::new(npm.clone()))
            .with_process_lineage(Arc::new(lineage.clone()));
        match compiled.evaluate(&target, false, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Proxy(1)); // us-bulk
                assert_eq!(meta.rule_id.as_deref(), Some("ide"));
                assert_eq!(meta.split_lane_id.as_deref(), Some("npm-lane"));
                assert_eq!(meta.origin, MatchOrigin::Tombstone);
                assert_eq!(meta.allow_quic, Some(true));
            }
            other => panic!("expected npm-lane match, got {other:?}"),
        }

        // IDE hitting GitHub releases on port 443 -> Direct via gh-direct split-lane.
        let gh_443 = Target::new("objects.githubusercontent.com", None)
            .with_port(443)
            .with_process_metadata(Arc::new(cursor.clone()));
        match compiled.evaluate(&gh_443, false, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Direct);
                assert_eq!(meta.split_lane_id.as_deref(), Some("gh-direct"));
            }
            other => panic!("expected gh-direct, got {other:?}"),
        }

        // REDLINE: GitHub releases domain on port 53/853 MUST NOT take direct split-lane!
        for dns_port in [53u16, 853u16] {
            let gh_dns = Target::new("objects.githubusercontent.com", None)
                .with_port(dns_port)
                .with_process_metadata(Arc::new(cursor.clone()));
            match compiled.evaluate(&gh_dns, false, true, &[]) {
                AppRuleDecision::Decided { action, .. } => {
                    assert_eq!(action, Action::Group(0), "port {dns_port} must not bypass via direct lane");
                }
                other => panic!("expected main proxy target on port {dns_port}, got {other:?}"),
            }
        }

        // Tailscale IPv4 bypassed, IPv6 bypassed when ipv6_blocked=false, BLOCKED when ipv6_blocked=true!
        let ts_v4 = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(100, 64, 1, 2))))
            .with_port(8080)
            .with_process_metadata(Arc::new(cursor.clone()));
        assert!(matches!(
            compiled.evaluate(&ts_v4, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Direct, .. }
        ));
        let ts_v6 = Target::new("", Some("fd7a:115c:a1e0::1".parse().unwrap()))
            .with_port(8080)
            .with_process_metadata(Arc::new(cursor.clone()));
        assert!(matches!(
            compiled.evaluate(&ts_v6, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Direct, .. }
        ));
        match compiled.evaluate(&ts_v6, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
            }
            other => panic!("expected IPv6 block priority over Tailscale IPv6, got {other:?}"),
        }

        // LAN whitelist: 192.168.1.50 bypassed, default gateway 192.168.1.1 EXCLUDED, port 53 EXCLUDED.
        let lan_nas = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))))
            .with_port(445)
            .with_process_metadata(Arc::new(cursor.clone()));
        assert!(matches!(
            compiled.evaluate(&lan_nas, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Direct, .. }
        ));
        let lan_gw = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))))
            .with_port(80)
            .with_process_metadata(Arc::new(cursor.clone()));
        assert!(matches!(
            compiled.evaluate(&lan_gw, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Group(0), .. }
        ));
        let lan_dns = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))))
            .with_port(53)
            .with_process_metadata(Arc::new(cursor.clone()));
        assert!(matches!(
            compiled.evaluate(&lan_dns, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Group(0), .. }
        ));

        // MSIX PackageFamily match regardless of executable directory change.
        let wt = meta(
            40,
            None,
            "WindowsTerminal.exe",
            "C:\\Program Files\\WindowsApps\\Microsoft.WindowsTerminal_1.22.0\\WindowsTerminal.exe",
            None,
            None,
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe"),
        );
        let wt_target = Target::new("api.openai.com", None)
            .with_port(443)
            .with_process_metadata(Arc::new(wt));
        match compiled.evaluate(&wt_target, false, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Proxy(0));
                assert_eq!(meta.rule_id.as_deref(), Some("wt-msix"));
            }
            other => panic!("expected MSIX match, got {other:?}"),
        }

        // Shared runtime AND filter: matching CWD + cmdline hits; sibling dir C:\work\proj2 does NOT hit.
        let node_ok = meta(
            50,
            None,
            "node.exe",
            "C:\\Program Files\\nodejs\\node.exe",
            Some("node run-agent.js"),
            Some("C:\\work\\proj\\sub"),
            None,
        );
        let node_ok_t = Target::new("api.anthropic.com", None)
            .with_port(443)
            .with_process_metadata(Arc::new(node_ok));
        assert!(matches!(
            compiled.evaluate(&node_ok_t, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Group(0), .. }
        ));
        let node_sibling = meta(
            51,
            None,
            "node.exe",
            "C:\\Program Files\\nodejs\\node.exe",
            Some("node run-agent.js"),
            Some("C:\\work\\proj2"),
            None,
        );
        let node_sib_t = Target::new("api.anthropic.com", None)
            .with_port(443)
            .with_process_metadata(Arc::new(node_sibling));
        match compiled.evaluate(&node_sib_t, false, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Direct);
                assert!(meta.unmatched_direct);
            }
            other => panic!("expected sibling CWD not to match, got {other:?}"),
        }

        // Explicit Block rule.
        let blocked = Target::new("metrics.example.com", None)
            .with_port(443)
            .with_process(Some("telemetry.exe"), Some("C:\\Apps\\telemetry.exe"));
        assert!(matches!(
            compiled.evaluate(&blocked, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Reject, .. }
        ));
    }

    #[test]
    fn default_block_exempts_system_defender_billow_and_lan_but_blocks_normal_app() {
        let yaml = r#"
mixed-port: 0
x-billow-app-rules:
  enabled: true
  default-policy: block
"#;
        let (_cfg, compiled) = compile_app_rules(yaml);

        let defender = Target::new("wdcp.microsoft.com", None)
            .with_port(443)
            .with_process(
                Some("MsMpEng.exe"),
                Some("C:\\ProgramData\\Microsoft\\Windows Defender\\Platform\\MsMpEng.exe"),
            );
        assert!(matches!(
            compiled.evaluate(&defender, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Direct, .. }
        ));

        let billow = Target::new("example.com", None)
            .with_port(443)
            .with_process(Some("billow-kernel.exe"), Some("C:\\Program Files\\Billow\\billow-kernel.exe"));
        assert!(matches!(
            compiled.evaluate(&billow, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Direct, .. }
        ));

        let lan = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))))
            .with_port(80)
            .with_process(Some("curl.exe"), Some("C:\\tools\\curl.exe"));
        assert!(matches!(
            compiled.evaluate(&lan, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Direct, .. }
        ));

        let normal_ext = Target::new("example.com", Some(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))))
            .with_port(443)
            .with_process(Some("curl.exe"), Some("C:\\tools\\curl.exe"));
        assert!(matches!(
            compiled.evaluate(&normal_ext, false, true, &[]),
            AppRuleDecision::Decided { action: Action::Reject, .. }
        ));
    }

    #[test]
    fn cli_session_strict_forbids_direct_and_respects_ipv6_block_and_quic_override() {
        let yaml = r#"
mixed-port: 0
proxies:
  - name: jp-node
    type: socks5
    server: 127.0.0.1
    port: 1080
x-billow-app-rules:
  enabled: true
  default-policy: direct
"#;
        let (cfg, compiled) = compile_app_rules(yaml);
        let session = CliSession {
            session_id: "cli-1".into(),
            root_pid: 500,
            root_creation_time: 1000,
            job_id: Some("job-strict".into()),
            origin: MatchOrigin::Job,
            target: Some("jp-node".into()),
            strict: true,
            fail_closed: true,
            allow_quic: true,
            inherit_children: true,
            bypass_tailscale: true,
            bypass_lan: false,
            rule_id: None,
            created_at_ms: 1,
        };
        let lineage = ProcessLineage {
            chain: vec![],
            origin: MatchOrigin::Job,
            matched_rule_id: None,
            session_id: Some("cli-1".into()),
            job_id: Some("job-strict".into()),
            target: Some("jp-node".into()),
            strict: true,
            allow_quic: Some(true),
        };
        let t_v4 = Target::new("api.ip.sb", Some(IpAddr::V4(Ipv4Addr::new(1, 2, 3, 4))))
            .with_port(443)
            .with_process_lineage(Arc::new(lineage.clone()));
        match CompiledAppRules::evaluate_session(
            &session,
            &lineage,
            &t_v4,
            &cfg,
            Some(&compiled),
            true,
            true,
        ) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Proxy(0));
                assert_eq!(meta.allow_quic, Some(true));
                assert_eq!(meta.origin, MatchOrigin::Job);
            }
            other => panic!("expected session proxy target, got {other:?}"),
        }
        assert_eq!(compiled.quic_override_for_target(&t_v4), Some(true));

        let t_v6 = Target::new("", Some("2001:db8::1".parse().unwrap())).with_port(443);
        match CompiledAppRules::evaluate_session(
            &session,
            &lineage,
            &t_v6,
            &cfg,
            Some(&compiled),
            true,
            true,
        ) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
            }
            other => panic!("expected strict IPv6 block, got {other:?}"),
        }
    }

    #[test]
    fn cli_session_strict_independently_blocks_ipv6_and_non_strict_honors_global_ipv6_block() {
        let yaml = r#"
mixed-port: 0
proxies:
  - name: jp-node
    type: socks5
    server: 127.0.0.1
    port: 1080
x-billow-app-rules:
  enabled: true
  default-policy: direct
  lan-bypass-whitelist:
    - "192.168.1.0/24"
    - "fd00:1234::/64"
"#;
        let (cfg, compiled) = compile_app_rules(yaml);
        let strict_session = CliSession {
            session_id: "cli-strict".into(),
            root_pid: 600,
            root_creation_time: 2000,
            job_id: Some("job-strict".into()),
            origin: MatchOrigin::Job,
            target: Some("jp-node".into()),
            strict: true,
            fail_closed: true,
            allow_quic: false,
            inherit_children: true,
            bypass_tailscale: true,
            bypass_lan: true,
            rule_id: None,
            created_at_ms: 1,
        };
        let lineage = ProcessLineage {
            chain: vec![],
            origin: MatchOrigin::Job,
            matched_rule_id: None,
            session_id: Some("cli-strict".into()),
            job_id: Some("job-strict".into()),
            target: Some("jp-node".into()),
            strict: true,
            allow_quic: Some(false),
        };

        // Even with global ipv6_blocked=false (config.ipv6=true), --strict independently
        // blocks regular IPv6, Tailscale IPv6, and LAN IPv6 destinations.
        for ip in ["2001:db8::1", "fd7a:115c:a1e0::1", "fd00:1234::5"] {
            let t_v6 = Target::new("", Some(ip.parse().unwrap())).with_port(443);
            match CompiledAppRules::evaluate_session(
                &strict_session,
                &lineage,
                &t_v6,
                &cfg,
                Some(&compiled),
                false,
                true,
            ) {
                AppRuleDecision::Decided { action, meta } => {
                    assert_eq!(action, Action::Reject, "strict session must block IPv6 {ip}");
                    assert!(meta.ipv6_blocked);
                }
                other => panic!("expected strict independent IPv6 block for {ip}, got {other:?}"),
            }
        }

        // Strict session explicit IPv4 Tailscale bypass marks explicit_direct_bypass=true.
        let ts_v4 = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(100, 64, 1, 9)))).with_port(8080);
        match CompiledAppRules::evaluate_session(
            &strict_session,
            &lineage,
            &ts_v4,
            &cfg,
            Some(&compiled),
            false,
            true,
        ) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Direct);
                assert!(meta.explicit_direct_bypass);
            }
            other => panic!("expected IPv4 Tailscale bypass, got {other:?}"),
        }

        // Non-strict session with target=DIRECT MUST still obey global ipv6_blocked=true.
        let direct_session = CliSession {
            session_id: "cli-direct".into(),
            strict: false,
            fail_closed: false,
            target: Some("DIRECT".into()),
            ..strict_session.clone()
        };
        let t_v6 = Target::new("", Some("2001:db8::2".parse().unwrap())).with_port(443);
        match CompiledAppRules::evaluate_session(
            &direct_session,
            &lineage,
            &t_v6,
            &cfg,
            Some(&compiled),
            true,
            true,
        ) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
            }
            other => panic!("expected global ipv6_blocked to override DIRECT session, got {other:?}"),
        }
    }

    #[test]
    fn default_policy_enforces_ipv6_and_dns_redlines_for_block_and_proxy_exemptions() {
        // 1. DefaultAppPolicy::Block with exempt process (Windows Defender).
        let block_yaml = r#"
mixed-port: 0
x-billow-app-rules:
  enabled: true
  default-policy: block
"#;
        let (_cfg, block_compiled) = compile_app_rules(block_yaml);
        let defender_v6 = Target::new("", Some("2001:db8::10".parse().unwrap()))
            .with_port(443)
            .with_process(
                Some("MsMpEng.exe"),
                Some("C:\\ProgramData\\Microsoft\\Windows Defender\\Platform\\MsMpEng.exe"),
            );
        match block_compiled.evaluate(&defender_v6, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
            }
            other => panic!("expected DefaultAppPolicy::Block exempt IPv6 to reject, got {other:?}"),
        }
        for dns_port in [53u16, 853u16] {
            let defender_dns = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))))
                .with_port(dns_port)
                .with_process(
                    Some("MsMpEng.exe"),
                    Some("C:\\ProgramData\\Microsoft\\Windows Defender\\Platform\\MsMpEng.exe"),
                );
            match block_compiled.evaluate(&defender_dns, false, true, &[]) {
                AppRuleDecision::DelegateToRules(meta) => {
                    assert!(meta.dns_bypass_blocked);
                }
                other => panic!(
                    "DefaultAppPolicy::Block exempt port {dns_port} must not return Direct, got {other:?}"
                ),
            }
        }

        // 2. DefaultAppPolicy::Proxy with default-target: DIRECT.
        let proxy_direct_yaml = r#"
mixed-port: 0
x-billow-app-rules:
  enabled: true
  default-policy: proxy
  default-target: DIRECT
"#;
        let (_cfg, proxy_compiled) = compile_app_rules(proxy_direct_yaml);
        let normal_v6 = Target::new("", Some("2001:db8::20".parse().unwrap()))
            .with_port(443)
            .with_process(Some("curl.exe"), Some("C:\\tools\\curl.exe"));
        match proxy_compiled.evaluate(&normal_v6, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
            }
            other => panic!("expected DefaultAppPolicy::Proxy IPv6 to reject, got {other:?}"),
        }
        let exempt_v6 = Target::new("", Some("2001:db8::21".parse().unwrap()))
            .with_port(443)
            .with_process(Some("billow-kernel.exe"), Some("C:\\Program Files\\Billow\\billow-kernel.exe"));
        match proxy_compiled.evaluate(&exempt_v6, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
            }
            other => panic!("expected DefaultAppPolicy::Proxy exempt IPv6 to reject, got {other:?}"),
        }
        for dns_port in [53u16, 853u16] {
            let normal_dns = Target::new("", Some(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))))
                .with_port(dns_port)
                .with_process(Some("curl.exe"), Some("C:\\tools\\curl.exe"));
            match proxy_compiled.evaluate(&normal_dns, false, true, &[]) {
                AppRuleDecision::Decided { action, meta } => {
                    assert_eq!(action, Action::Reject);
                    assert!(meta.dns_bypass_blocked);
                }
                other => panic!(
                    "DefaultAppPolicy::Proxy default-target=DIRECT on port {dns_port} must reject, got {other:?}"
                ),
            }
        }
    }

    #[test]
    fn kill_switch_direct_split_lane_sets_explicit_direct_bypass_while_keeping_redlines() {
        let yaml = r#"
mixed-port: 0
proxies:
  - name: jp-node
    type: socks5
    server: 127.0.0.1
    port: 1080
proxy-groups:
  - name: BackupGroup
    type: select
    proxies: [DIRECT, jp-node]
x-billow-app-rules:
  enabled: true
  default-policy: direct
  rules:
    - id: ide-ks
      action: proxy
      target: jp-node
      kill-switch: true
      process-name: cursor.exe
      split-lanes:
        - id: gh-direct
          priority: 1
          presets: ["github_releases"]
          action: direct
        - id: group-lane
          priority: 2
          domains: ["group-lane.example"]
          action: proxy
          target: BackupGroup
        - id: default-lane
          priority: 3
          domains: ["default-lane.example"]
          action: default-rules
"#;
        let (_cfg, compiled) = compile_app_rules(yaml);

        // 1) Explicit direct split-lane on kill_switch rule marks explicit_direct_bypass=true.
        let gh_v4 = Target::new(
            "objects.githubusercontent.com",
            Some(IpAddr::V4(Ipv4Addr::new(185, 199, 108, 133))),
        )
        .with_port(443)
        .with_process(Some("cursor.exe"), None);
        match compiled.evaluate(&gh_v4, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Direct);
                assert!(meta.kill_switch);
                assert!(meta.explicit_direct_bypass);
                assert_eq!(meta.split_lane_id.as_deref(), Some("gh-direct"));
            }
            other => panic!("expected explicit direct split-lane decision, got {other:?}"),
        }

        // 2) DNS ports 53/853 skip the direct split-lane and fall through to primary proxy.
        for dns_port in [53u16, 853u16] {
            let gh_dns = Target::new(
                "objects.githubusercontent.com",
                Some(IpAddr::V4(Ipv4Addr::new(185, 199, 108, 133))),
            )
            .with_port(dns_port)
            .with_process(Some("cursor.exe"), None);
            match compiled.evaluate(&gh_dns, true, true, &[]) {
                AppRuleDecision::Decided { action, meta } => {
                    assert_eq!(action, Action::Proxy(0));
                    assert!(!meta.explicit_direct_bypass);
                    assert_eq!(meta.split_lane_id, None);
                }
                other => panic!("port {dns_port} must skip direct split-lane, got {other:?}"),
            }
        }

        // 3) Blocked IPv6 still rejects before split-lane matching.
        let gh_v6 = Target::new(
            "objects.githubusercontent.com",
            Some("2001:db8::42".parse().unwrap()),
        )
        .with_port(443)
        .with_process(Some("cursor.exe"), None);
        match compiled.evaluate(&gh_v6, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert_eq!(action, Action::Reject);
                assert!(meta.ipv6_blocked);
                assert!(!meta.explicit_direct_bypass);
            }
            other => panic!("blocked IPv6 must reject before direct split-lane, got {other:?}"),
        }

        // 4) Strategy-group split-lane and default-rules split-lane keep explicit_direct_bypass=false.
        let group_target = Target::new("group-lane.example", None)
            .with_port(443)
            .with_process(Some("cursor.exe"), None);
        match compiled.evaluate(&group_target, true, true, &[]) {
            AppRuleDecision::Decided { action, meta } => {
                assert!(matches!(action, Action::Group(_)));
                assert!(meta.kill_switch);
                assert!(!meta.explicit_direct_bypass);
            }
            other => panic!("expected group split-lane, got {other:?}"),
        }

        let default_target = Target::new("default-lane.example", None)
            .with_port(443)
            .with_process(Some("cursor.exe"), None);
        match compiled.evaluate(&default_target, true, true, &[]) {
            AppRuleDecision::DelegateToRules(meta) => {
                assert!(meta.kill_switch);
                assert!(!meta.explicit_direct_bypass);
            }
            other => panic!("expected default-rules split-lane delegation, got {other:?}"),
        }
    }
}
