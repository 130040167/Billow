//! Standalone LAN Exposure Guard (R7).
//!
//! Independent from ordinary network-scene automation rules:
//! - Supports `public_only` (narrow on Public networks + startup unconfirmed state)
//!   and `trusted_only` (narrow unless the current network matches a trusted profile);
//! - Defaults to narrowing (`127.0.0.1`) during startup before network trust is confirmed;
//! - Applies a pure runtime override without ever mutating the user's persisted
//!   `allow_lan` or custom-inbound `allow_lan` configuration;
//! - Signals Windows Firewall cleanup / re-sync whenever the narrowed state flips.

#![allow(dead_code)]

use serde::{Deserialize, Serialize};

pub use crate::shell::{LanGuardPolicy, LanGuardSettings};
use crate::shell::{InterfaceMatchMode, WindowsNetworkCategory};
use crate::wifi_scene::{
    NetworkContext, cidr_contained_in, dns_suffix_matches, interface_name_matches, ip_in_cidr,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LanGuardTrustState {
    #[default]
    Unconfirmed,
    Trusted,
    UntrustedPublic,
    UntrustedOther,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LanGuardReason {
    #[default]
    Disabled,
    StartupUnconfirmed,
    PublicNetwork,
    UntrustedNetwork,
    TrustedNetwork,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanGuardStatus {
    pub enabled: bool,
    pub policy: LanGuardPolicy,
    /// When `true`, runtime listeners MUST be narrowed to `127.0.0.1` and LAN
    /// inbound Windows Firewall rules cleared without mutating persisted config.
    pub narrowed: bool,
    pub trust_state: LanGuardTrustState,
    pub reason: LanGuardReason,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanGuardTransition {
    pub prev_narrowed: bool,
    pub now_narrowed: bool,
    pub changed: bool,
    pub status: LanGuardStatus,
}

/// Pure runtime override for the main mixed port `allow_lan` flag.
/// Never alters the user's persisted `saved_allow_lan`.
pub fn effective_main_allow_lan(saved_allow_lan: bool, narrowed: bool) -> bool {
    saved_allow_lan && !narrowed
}

/// Pure runtime override for a custom local inbound listen address.
/// Never alters the user's persisted `saved_allow_lan` or `saved_listen`.
pub fn effective_inbound_listen(
    saved_allow_lan: bool,
    saved_listen: &str,
    narrowed: bool,
) -> String {
    if narrowed || !saved_allow_lan {
        "127.0.0.1".to_string()
    } else if saved_listen.trim().is_empty() {
        "0.0.0.0".to_string()
    } else {
        saved_listen.trim().to_string()
    }
}

/// Returns `true` when Windows Firewall rules for LAN-exposed listeners must be cleared.
pub fn should_clear_lan_firewall(narrowed: bool) -> bool {
    narrowed
}

fn context_matches_trusted_lists(settings: &LanGuardSettings, ctx: &NetworkContext) -> bool {
    if let Some(ssid) = ctx.ssid.as_deref() {
        if settings.trusted_ssids.iter().any(|s| s == ssid) {
            return true;
        }
    }
    if ctx
        .ipv4_gateways
        .iter()
        .any(|gw| settings.trusted_gateways.iter().any(|t| t == gw))
    {
        return true;
    }
    for cidr in &settings.trusted_cidrs {
        for ip_str in &ctx.local_ips {
            if let Ok(ip) = ip_str.parse::<std::net::IpAddr>() {
                if ip_in_cidr(ip, cidr) {
                    return true;
                }
            }
        }
        for local_cidr in &ctx.local_cidrs {
            if cidr_contained_in(local_cidr, cidr) {
                return true;
            }
        }
    }
    for iface in &ctx.interface_names {
        if settings
            .trusted_interfaces
            .iter()
            .any(|pat| interface_name_matches(iface, pat, InterfaceMatchMode::Contains))
        {
            return true;
        }
    }
    for suffix in &ctx.dns_suffixes {
        if settings
            .trusted_dns_suffixes
            .iter()
            .any(|pat| dns_suffix_matches(suffix, pat))
        {
            return true;
        }
    }
    if settings.allow_private_and_domain {
        if matches!(
            ctx.windows_network_category,
            Some(WindowsNetworkCategory::Private | WindowsNetworkCategory::Domain)
        ) {
            return true;
        }
    }
    false
}

/// Evaluates the LAN Exposure Guard decision for the given settings, confirmation
/// state, live network context, and whether a trusted network scene matched.
pub fn evaluate_lan_guard(
    settings: &LanGuardSettings,
    confirmed: bool,
    ctx: Option<&NetworkContext>,
    matched_trusted_scene: bool,
    is_windows: bool,
) -> LanGuardStatus {
    if !settings.enabled {
        return LanGuardStatus {
            enabled: false,
            policy: settings.policy,
            narrowed: false,
            trust_state: if confirmed {
                LanGuardTrustState::Trusted
            } else {
                LanGuardTrustState::Unconfirmed
            },
            reason: LanGuardReason::Disabled,
            detail: "局域网暴露防护未开启".to_string(),
        };
    }

    let Some(ctx) = ctx.filter(|_| confirmed) else {
        return LanGuardStatus {
            enabled: true,
            policy: settings.policy,
            narrowed: true,
            trust_state: LanGuardTrustState::Unconfirmed,
            reason: LanGuardReason::StartupUnconfirmed,
            detail: "启动尚未确认当前网络信任态，已临时收窄局域网监听至 127.0.0.1".to_string(),
        };
    };

    match settings.policy {
        LanGuardPolicy::PublicOnly => {
            if ctx.windows_network_category == Some(WindowsNetworkCategory::Public)
                || ctx
                    .windows_network_categories
                    .contains(&WindowsNetworkCategory::Public)
            {
                return LanGuardStatus {
                    enabled: true,
                    policy: settings.policy,
                    narrowed: true,
                    trust_state: LanGuardTrustState::UntrustedPublic,
                    reason: LanGuardReason::PublicNetwork,
                    detail: "当前处于公用网络，已临时收窄局域网监听至 127.0.0.1 并清理局域网防火墙规则".to_string(),
                };
            }
            if is_windows && ctx.windows_network_category.is_none() {
                return LanGuardStatus {
                    enabled: true,
                    policy: settings.policy,
                    narrowed: true,
                    trust_state: LanGuardTrustState::Unconfirmed,
                    reason: LanGuardReason::StartupUnconfirmed,
                    detail: "尚未确认 Windows 网络类别，已临时收窄局域网监听至 127.0.0.1".to_string(),
                };
            }
            LanGuardStatus {
                enabled: true,
                policy: settings.policy,
                narrowed: false,
                trust_state: LanGuardTrustState::Trusted,
                reason: LanGuardReason::TrustedNetwork,
                detail: "当前网络非公用网络，保持用户局域网监听配置".to_string(),
            }
        }
        LanGuardPolicy::TrustedOnly => {
            let is_public = ctx.windows_network_category == Some(WindowsNetworkCategory::Public)
                || ctx
                    .windows_network_categories
                    .contains(&WindowsNetworkCategory::Public);
            let explicitly_trusted =
                matched_trusted_scene || context_matches_trusted_lists(settings, ctx);
            if explicitly_trusted && !is_public {
                return LanGuardStatus {
                    enabled: true,
                    policy: settings.policy,
                    narrowed: false,
                    trust_state: LanGuardTrustState::Trusted,
                    reason: LanGuardReason::TrustedNetwork,
                    detail: "当前网络命中信任列表，允许按用户配置开放局域网监听".to_string(),
                };
            }
            let (trust_state, reason, detail) = if is_public {
                (
                    LanGuardTrustState::UntrustedPublic,
                    LanGuardReason::PublicNetwork,
                    "当前处于公用网络，已临时收窄局域网监听至 127.0.0.1",
                )
            } else {
                (
                    LanGuardTrustState::UntrustedOther,
                    LanGuardReason::UntrustedNetwork,
                    "当前网络未命中信任列表，已临时收窄局域网监听至 127.0.0.1",
                )
            };
            LanGuardStatus {
                enabled: true,
                policy: settings.policy,
                narrowed: true,
                trust_state,
                reason,
                detail: detail.to_string(),
            }
        }
    }
}

/// Stateful controller tracking startup unconfirmed state and narrowing transitions.
pub struct LanGuardMachine {
    settings: LanGuardSettings,
    confirmed: bool,
    last_context: Option<NetworkContext>,
    last_matched_trusted_scene: bool,
    narrowed: bool,
    is_windows: bool,
}

impl LanGuardMachine {
    pub fn new(settings: LanGuardSettings) -> Self {
        Self::with_platform(settings, cfg!(target_os = "windows"))
    }

    pub fn with_platform(settings: LanGuardSettings, is_windows: bool) -> Self {
        let settings = settings.normalized();
        let initial = evaluate_lan_guard(&settings, false, None, false, is_windows);
        Self {
            settings,
            confirmed: false,
            last_context: None,
            last_matched_trusted_scene: false,
            narrowed: initial.narrowed,
            is_windows,
        }
    }

    pub fn settings(&self) -> &LanGuardSettings {
        &self.settings
    }

    pub fn is_narrowed(&self) -> bool {
        self.narrowed
    }

    pub fn status(&self) -> LanGuardStatus {
        evaluate_lan_guard(
            &self.settings,
            self.confirmed,
            self.last_context.as_ref(),
            self.last_matched_trusted_scene,
            self.is_windows,
        )
    }

    pub fn update_settings(&mut self, settings: LanGuardSettings) -> LanGuardTransition {
        let prev = self.narrowed;
        self.settings = settings.normalized();
        let status = self.status();
        self.narrowed = status.narrowed;
        LanGuardTransition {
            prev_narrowed: prev,
            now_narrowed: status.narrowed,
            changed: prev != status.narrowed,
            status,
        }
    }

    pub fn observe(
        &mut self,
        context: NetworkContext,
        matched_trusted_scene: bool,
    ) -> LanGuardTransition {
        let prev = self.narrowed;
        let normalized = context.normalized();
        if normalized.has_any_signal() {
            self.confirmed = true;
        }
        self.last_context = Some(normalized);
        self.last_matched_trusted_scene = matched_trusted_scene;
        let status = self.status();
        self.narrowed = status.narrowed;
        LanGuardTransition {
            prev_narrowed: prev,
            now_narrowed: status.narrowed,
            changed: prev != status.narrowed,
            status,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::SceneNetworkKind;

    #[test]
    fn startup_unconfirmed_state_defaults_to_narrowed_without_mutating_saved_allow_lan() {
        let saved_allow_lan = true;
        let saved_listen = "0.0.0.0";

        let machine = LanGuardMachine::with_platform(
            LanGuardSettings {
                enabled: true,
                policy: LanGuardPolicy::PublicOnly,
                ..Default::default()
            },
            true,
        );
        let st = machine.status();
        assert!(st.narrowed);
        assert_eq!(st.trust_state, LanGuardTrustState::Unconfirmed);
        assert_eq!(st.reason, LanGuardReason::StartupUnconfirmed);

        // Pure runtime overrides narrow to 127.0.0.1 while saved_allow_lan stays true.
        assert!(!effective_main_allow_lan(saved_allow_lan, st.narrowed));
        assert_eq!(
            effective_inbound_listen(saved_allow_lan, saved_listen, st.narrowed),
            "127.0.0.1"
        );
        assert!(should_clear_lan_firewall(st.narrowed));
        assert!(saved_allow_lan);
    }

    #[test]
    fn public_only_narrows_on_public_and_restores_on_private_or_domain() {
        let mut machine = LanGuardMachine::with_platform(
            LanGuardSettings {
                enabled: true,
                policy: LanGuardPolicy::PublicOnly,
                ..Default::default()
            },
            true,
        );
        assert!(machine.is_narrowed());

        // Enter Private network -> restores user's LAN config.
        let t_priv = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wifi,
                ssid: Some("HomeWiFi".into()),
                windows_network_category: Some(WindowsNetworkCategory::Private),
                windows_network_categories: vec![WindowsNetworkCategory::Private],
                ..Default::default()
            },
            false,
        );
        assert!(t_priv.changed);
        assert!(!t_priv.now_narrowed);
        assert_eq!(t_priv.status.reason, LanGuardReason::TrustedNetwork);
        assert!(effective_main_allow_lan(true, t_priv.now_narrowed));
        assert_eq!(effective_inbound_listen(true, "0.0.0.0", t_priv.now_narrowed), "0.0.0.0");

        // Switch to Public network -> narrows to 127.0.0.1 and clears firewall.
        let t_pub = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wifi,
                ssid: Some("CafeFree".into()),
                windows_network_category: Some(WindowsNetworkCategory::Public),
                windows_network_categories: vec![WindowsNetworkCategory::Public],
                ..Default::default()
            },
            false,
        );
        assert!(t_pub.changed);
        assert!(t_pub.now_narrowed);
        assert_eq!(t_pub.status.trust_state, LanGuardTrustState::UntrustedPublic);
        assert!(should_clear_lan_firewall(t_pub.now_narrowed));

        // Return to Domain network -> restores automatically.
        let t_dom = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wired,
                windows_network_category: Some(WindowsNetworkCategory::Domain),
                windows_network_categories: vec![WindowsNetworkCategory::Domain],
                ..Default::default()
            },
            false,
        );
        assert!(t_dom.changed);
        assert!(!t_dom.now_narrowed);
    }

    #[test]
    fn trusted_only_requires_explicit_trust_and_still_blocks_public_networks() {
        let mut machine = LanGuardMachine::with_platform(
            LanGuardSettings {
                enabled: true,
                policy: LanGuardPolicy::TrustedOnly,
                trusted_ssids: vec!["HomeWiFi".into()],
                trusted_gateways: vec!["10.20.0.1".into()],
                trusted_cidrs: vec!["192.168.88.0/24".into()],
                ..Default::default()
            },
            true,
        );

        // Unknown private network not in trusted lists -> narrowed.
        let t1 = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wifi,
                ssid: Some("FriendWiFi".into()),
                windows_network_category: Some(WindowsNetworkCategory::Private),
                windows_network_categories: vec![WindowsNetworkCategory::Private],
                ..Default::default()
            },
            false,
        );
        assert!(t1.now_narrowed);
        assert_eq!(t1.status.reason, LanGuardReason::UntrustedNetwork);

        // Trusted SSID on Private network -> allowed.
        let t2 = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wifi,
                ssid: Some("HomeWiFi".into()),
                windows_network_category: Some(WindowsNetworkCategory::Private),
                windows_network_categories: vec![WindowsNetworkCategory::Private],
                ..Default::default()
            },
            false,
        );
        assert!(t2.changed);
        assert!(!t2.now_narrowed);

        // Same SSID spoofed on a Windows Public network -> still narrowed!
        let t3 = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wifi,
                ssid: Some("HomeWiFi".into()),
                windows_network_category: Some(WindowsNetworkCategory::Public),
                windows_network_categories: vec![WindowsNetworkCategory::Public],
                ..Default::default()
            },
            false,
        );
        assert!(t3.changed);
        assert!(t3.now_narrowed);
        assert_eq!(t3.status.reason, LanGuardReason::PublicNetwork);

        // Trusted CIDR or trusted scene match -> allowed.
        let t4 = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wired,
                local_ips: vec!["192.168.88.42".into()],
                windows_network_category: Some(WindowsNetworkCategory::Private),
                windows_network_categories: vec![WindowsNetworkCategory::Private],
                ..Default::default()
            },
            false,
        );
        assert!(!t4.now_narrowed);
    }

    #[test]
    fn windows_public_only_stays_narrowed_when_nla_category_missing_despite_adapter_signals() {
        let mut machine = LanGuardMachine::with_platform(
            LanGuardSettings {
                enabled: true,
                policy: LanGuardPolicy::PublicOnly,
                ..Default::default()
            },
            true,
        );
        assert!(machine.is_narrowed());

        // Adapter IP/gateway arrived before NLA reported a Windows network category.
        // Must remain Fail-Closed (narrowed to 127.0.0.1) until category is confirmed.
        let t_missing_nla = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wired,
                interface_names: vec!["Ethernet".into()],
                local_ips: vec!["192.168.1.42".into()],
                ipv4_gateways: vec!["192.168.1.1".into()],
                windows_network_category: None,
                windows_network_categories: Vec::new(),
                ..Default::default()
            },
            false,
        );
        assert!(t_missing_nla.now_narrowed);
        assert_eq!(t_missing_nla.status.trust_state, LanGuardTrustState::Unconfirmed);
        assert_eq!(t_missing_nla.status.reason, LanGuardReason::StartupUnconfirmed);

        // Once NLA reports Private, LAN sharing restores cleanly.
        let t_private = machine.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wired,
                interface_names: vec!["Ethernet".into()],
                local_ips: vec!["192.168.1.42".into()],
                ipv4_gateways: vec!["192.168.1.1".into()],
                windows_network_category: Some(WindowsNetworkCategory::Private),
                windows_network_categories: vec![WindowsNetworkCategory::Private],
                ..Default::default()
            },
            false,
        );
        assert!(t_private.changed);
        assert!(!t_private.now_narrowed);
        assert_eq!(t_private.status.reason, LanGuardReason::TrustedNetwork);

        // Non-Windows platforms do not have Windows NLA categories; adapter signals confirm.
        let mut non_win = LanGuardMachine::with_platform(
            LanGuardSettings {
                enabled: true,
                policy: LanGuardPolicy::PublicOnly,
                ..Default::default()
            },
            false,
        );
        let t_macos = non_win.observe(
            NetworkContext {
                network_kind: SceneNetworkKind::Wifi,
                interface_names: vec!["en0".into()],
                ipv4_gateways: vec!["192.168.1.1".into()],
                ..Default::default()
            },
            false,
        );
        assert!(!t_macos.now_narrowed);
        assert_eq!(t_macos.status.reason, LanGuardReason::TrustedNetwork);
    }
}
