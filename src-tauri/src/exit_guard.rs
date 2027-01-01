//! Default-OFF AI & Exit Risk Guard (Exit Guard) state machine (R1, R9, R10).
//!
//! Safety & privacy contract:
//! - Globally disabled by default (`ExitGuardConfig::default().enabled == false`).
//! - While disabled, ZERO background exit-IP or AI service probes are initiated,
//!   ZERO kernel circuit breakers are installed, and ZERO notifications fire.
//! - When explicitly enabled, reuses Billow's hidden `BILLOW-PROBE*` slots
//!   (`probe::probe_node_exit_and_services_with_pool`) so user-facing proxy
//!   groups are never disturbed during checks or failover candidate screening.
//! - Works on both Billow Rust (full kernel circuit breaker via
//!   `POST/DELETE /billow/circuit-break`) and Mihomo (graceful degradation to
//!   alerting / zero-restart failover when `/billow/circuit-break` returns 404).

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::diagnostics::{self, ExitIp};
use crate::nodes::{
    self, CircuitBreakRequest, CircuitBreakStatus, ControllerEndpoint,
};
use crate::probe::{
    self, ExitAndServicesProbe, ProbeSlot, ProbeSlotPool, ProbeStatus, ProbeTimeouts, ProbeVerdict,
};

/// Default pause duration for the one-click "暂停 30 分钟" action (R9, R10).
pub const DEFAULT_PAUSE_SECS: u64 = 30 * 60;
/// Default periodic check interval (5 minutes).
pub const DEFAULT_INTERVAL_SECS: u64 = 300;
pub const MIN_INTERVAL_SECS: u64 = 30;
pub const MAX_INTERVAL_SECS: u64 = 3600;
/// Default probe cache TTL (60 seconds).
pub const DEFAULT_CACHE_TTL_SECS: u64 = 60;
pub const MIN_CACHE_TTL_SECS: u64 = 10;
pub const MAX_CACHE_TTL_SECS: u64 = 600;
/// Default exponential backoff parameters for transport/rate-limit probe failures.
pub const DEFAULT_BACKOFF_BASE_SECS: u64 = 30;
pub const DEFAULT_BACKOFF_MAX_SECS: u64 = 900;
/// Maximum failover candidates probed per violation cycle to avoid probe storms.
pub const MAX_FAILOVER_CANDIDATES: usize = 5;
/// Bounded recent event history retained in memory.
pub const MAX_RECENT_EVENTS: usize = 128;
/// Bounded probe cache entries.
const MAX_CACHE_ENTRIES: usize = 128;
/// Default exit-IP query timeout during guard checks.
const GUARD_EXIT_TIMEOUT: Duration = Duration::from_secs(6);

fn default_true() -> bool {
    true
}

fn default_interval_secs() -> u64 {
    DEFAULT_INTERVAL_SECS
}

fn default_cache_ttl_secs() -> u64 {
    DEFAULT_CACHE_TTL_SECS
}

fn default_backoff_base_secs() -> u64 {
    DEFAULT_BACKOFF_BASE_SECS
}

fn default_backoff_max_secs() -> u64 {
    DEFAULT_BACKOFF_MAX_SECS
}

// ---------------------------------------------------------------------------
// Configuration & Policy Schema (R9, R12)
// ---------------------------------------------------------------------------

/// Supported AI availability checks reused from `probe::SERVICES` (R9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiServiceId {
    Chatgpt,
    Claude,
    Gemini,
}

impl AiServiceId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chatgpt => "chatgpt",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chatgpt" | "openai" => Some(Self::Chatgpt),
            "claude" | "anthropic" => Some(Self::Claude),
            "gemini" | "google_gemini" => Some(Self::Gemini),
            _ => None,
        }
    }
}

/// Ordered IP risk severity matching `diagnostics::ExitIp::risk` (`low` / `medium` / `high`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpRiskLevel {
    Low = 1,
    Medium = 2,
    High = 3,
}

impl IpRiskLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" | "very_low" | "very low" => Some(Self::Low),
            "medium" | "moderate" | "elevated" => Some(Self::Medium),
            "high" | "very_high" | "very high" => Some(Self::High),
            _ => None,
        }
    }
}

/// Exit drift lock mode (R9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftLockMode {
    #[default]
    Off,
    Country,
    ExactIp,
}

/// Enforcement action triggered when a guarded rule violates policy (R9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitGuardAction {
    #[default]
    AlertOnly,
    CircuitBreak,
    AutoFailover,
}

/// Target scope protected by one Exit Guard rule (strategy group, app rule, or inbound).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitGuardScope {
    Group {
        group: String,
    },
    AppRule {
        rule_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inbound_name: Option<String>,
    },
    Inbound {
        inbound_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
    },
}

impl ExitGuardScope {
    pub fn normalized(self) -> Self {
        match self {
            Self::Group { group } => Self::Group {
                group: group.trim().to_string(),
            },
            Self::AppRule {
                rule_id,
                group,
                inbound_name,
            } => Self::AppRule {
                rule_id: rule_id.trim().to_string(),
                group: group
                    .map(|g| g.trim().to_string())
                    .filter(|g| !g.is_empty()),
                inbound_name: inbound_name
                    .map(|i| i.trim().to_string())
                    .filter(|i| !i.is_empty()),
            },
            Self::Inbound {
                inbound_name,
                group,
            } => Self::Inbound {
                inbound_name: inbound_name.trim().to_string(),
                group: group
                    .map(|g| g.trim().to_string())
                    .filter(|g| !g.is_empty()),
            },
        }
    }

    pub fn group_name(&self) -> Option<&str> {
        match self {
            Self::Group { group } => non_empty(Some(group.as_str())),
            Self::AppRule { group, .. } | Self::Inbound { group, .. } => {
                non_empty(group.as_deref())
            }
        }
    }

    pub fn rule_id(&self) -> Option<&str> {
        match self {
            Self::AppRule { rule_id, .. } => non_empty(Some(rule_id.as_str())),
            _ => None,
        }
    }

    pub fn inbound_name(&self) -> Option<&str> {
        match self {
            Self::Inbound { inbound_name, .. } => non_empty(Some(inbound_name.as_str())),
            Self::AppRule { inbound_name, .. } => non_empty(inbound_name.as_deref()),
            Self::Group { .. } => None,
        }
    }

    /// Stable kernel circuit-breaker identifier aligned with `native-kernel`.
    pub fn breaker_id(&self, guard_rule_id: &str) -> String {
        let mut parts = Vec::with_capacity(3);
        if let Some(g) = self.group_name() {
            parts.push(format!("group:{g}"));
        }
        if let Some(r) = self.rule_id() {
            parts.push(format!("rule:{r}"));
        }
        if let Some(i) = self.inbound_name() {
            parts.push(format!("inbound:{i}"));
        }
        if parts.is_empty() {
            format!("exit-guard:{guard_rule_id}")
        } else {
            parts.join("|")
        }
    }

    /// Builds a `POST /billow/circuit-break` payload scoped to this guard target.
    pub fn circuit_break_request(
        &self,
        guard_rule_id: &str,
        reason: impl Into<String>,
    ) -> CircuitBreakRequest {
        CircuitBreakRequest {
            id: Some(self.breaker_id(guard_rule_id)),
            group: self.group_name().map(str::to_string),
            rule_id: self.rule_id().map(str::to_string),
            inbound_name: self.inbound_name().map(str::to_string),
            reason: Some(reason.into()),
            close_existing: true,
        }
    }
}

/// Adopted clean exit baseline used for drift detection (`country` / `exact_ip`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitBaseline {
    pub ip: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default)]
    pub adopted_at_ms: u64,
}

/// One Exit Guard policy rule (R9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardRule {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub scope: ExitGuardScope,
    /// Allowed ISO-3166 alpha-2 uppercase country codes (empty = allow any).
    #[serde(default)]
    pub allowed_countries: Vec<String>,
    /// Required AI services that must return `ProbeStatus::Available`.
    #[serde(default)]
    pub required_ai_services: Vec<AiServiceId>,
    /// Maximum allowed IP risk level (`low` / `medium` / `high`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_risk: Option<IpRiskLevel>,
    /// Reject exits classified as `datacenter`.
    #[serde(default)]
    pub reject_datacenter: bool,
    /// Exit drift lock (`off` / `country` / `exact_ip`).
    #[serde(default)]
    pub drift_lock: DriftLockMode,
    /// Adopted baseline for drift detection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<ExitBaseline>,
    /// Block traffic for this rule on startup or node change until pre-check passes.
    #[serde(default)]
    pub pre_check_gate: bool,
    /// Enforcement action on policy violation (`alert_only` / `circuit_break` / `auto_failover`).
    #[serde(default)]
    pub action: ExitGuardAction,
    /// Optional fallback strategy group used by `auto_failover`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_group: Option<String>,
    /// Explicit ordered fallback nodes used by `auto_failover`.
    #[serde(default)]
    pub fallback_nodes: Vec<String>,
    /// When `auto_failover` finds no compliant candidate, trip kernel circuit breaker.
    #[serde(default = "default_true")]
    pub circuit_break_on_failover_exhausted: bool,
    /// Optional per-rule periodic check interval in seconds (clamped 30..=3600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_secs: Option<u64>,
    /// Automatically re-verify when the guarded group's node changes.
    #[serde(default = "default_true")]
    pub check_on_node_change: bool,
}

impl ExitGuardRule {
    pub fn effective_interval_secs(&self, config: &ExitGuardConfig) -> u64 {
        self.interval_secs
            .unwrap_or(config.default_interval_secs)
            .clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS)
    }

    pub fn needs_ip_details(&self) -> bool {
        self.max_risk.is_some()
            || self.reject_datacenter
            || !self.allowed_countries.is_empty()
            || self.drift_lock != DriftLockMode::Off
    }

    pub fn needs_exit_ip(&self) -> bool {
        !self.allowed_countries.is_empty()
            || self.max_risk.is_some()
            || self.reject_datacenter
            || self.drift_lock != DriftLockMode::Off
    }

    pub fn display_name(&self) -> &str {
        if !self.name.trim().is_empty() {
            self.name.trim()
        } else {
            self.id.trim()
        }
    }

    pub fn normalized(mut self) -> Self {
        self.id = self.id.trim().to_string();
        self.name = self.name.trim().to_string();
        self.scope = self.scope.normalized();
        self.allowed_countries = normalize_country_list(&self.allowed_countries);
        let mut seen_ai = BTreeSet::new();
        self.required_ai_services.retain(|s| seen_ai.insert(*s));
        let mut seen_fb = BTreeSet::new();
        self.fallback_nodes = self
            .fallback_nodes
            .into_iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty() && seen_fb.insert(n.clone()))
            .collect();
        self.fallback_group = self
            .fallback_group
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty());
        self.interval_secs = self
            .interval_secs
            .map(|s| s.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS));
        if let Some(baseline) = &mut self.baseline {
            baseline.ip = baseline.ip.trim().to_string();
            baseline.country_code = baseline
                .country_code
                .as_deref()
                .and_then(normalize_country_code);
        }
        self
    }
}

/// Top-level persistent Exit Guard configuration (R1, R9, R12).
/// Defaults to `enabled: false` so zero background probing occurs until opted in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardConfig {
    /// Master switch — MUST default to `false` (R1, R9, R13).
    #[serde(default)]
    pub enabled: bool,
    /// Native desktop notifications on alert / failover / circuit break / recovery (R9).
    #[serde(default = "default_true")]
    pub desktop_notifications: bool,
    #[serde(default = "default_interval_secs")]
    pub default_interval_secs: u64,
    #[serde(default = "default_cache_ttl_secs")]
    pub cache_ttl_secs: u64,
    #[serde(default = "default_backoff_base_secs")]
    pub backoff_base_secs: u64,
    #[serde(default = "default_backoff_max_secs")]
    pub backoff_max_secs: u64,
    #[serde(default)]
    pub rules: Vec<ExitGuardRule>,
}

impl Default for ExitGuardConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            desktop_notifications: true,
            default_interval_secs: DEFAULT_INTERVAL_SECS,
            cache_ttl_secs: DEFAULT_CACHE_TTL_SECS,
            backoff_base_secs: DEFAULT_BACKOFF_BASE_SECS,
            backoff_max_secs: DEFAULT_BACKOFF_MAX_SECS,
            rules: Vec::new(),
        }
    }
}

impl ExitGuardConfig {
    pub fn normalized(mut self) -> Self {
        self.default_interval_secs = self
            .default_interval_secs
            .clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS);
        self.cache_ttl_secs = self
            .cache_ttl_secs
            .clamp(MIN_CACHE_TTL_SECS, MAX_CACHE_TTL_SECS);
        self.backoff_base_secs = self.backoff_base_secs.clamp(5, 300);
        self.backoff_max_secs = self
            .backoff_max_secs
            .clamp(self.backoff_base_secs.max(30), 7200);
        let mut seen_ids = BTreeSet::new();
        self.rules = self
            .rules
            .into_iter()
            .map(ExitGuardRule::normalized)
            .filter(|rule| !rule.id.is_empty() && seen_ids.insert(rule.id.clone()))
            .collect();
        self
    }

    pub fn to_backup_value(&self) -> Option<serde_json::Value> {
        if !self.enabled && self.rules.is_empty() && self.desktop_notifications {
            return None;
        }
        serde_json::to_value(self).ok()
    }

    pub fn from_backup_value(value: Option<&serde_json::Value>) -> Self {
        value
            .and_then(|v| serde_json::from_value::<Self>(v.clone()).ok())
            .map(Self::normalized)
            .unwrap_or_default()
    }
}

/// Loads persisted Exit Guard config from `path`, defaulting to `enabled: false`
/// if absent or unreadable.
pub fn load_config(path: &Path) -> ExitGuardConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return ExitGuardConfig::default();
    };
    if text.trim().is_empty() {
        return ExitGuardConfig::default();
    }
    serde_json::from_str::<ExitGuardConfig>(&text)
        .map(ExitGuardConfig::normalized)
        .unwrap_or_default()
}

/// Atomically persists Exit Guard config to `path`.
pub fn save_config(path: &Path, config: &ExitGuardConfig) -> Result<(), String> {
    let normalized = config.clone().normalized();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建配置目录：{e}"))?;
    }
    let text = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("无法序列化 Exit Guard 配置：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| format!("无法写入临时配置：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("无法保存 Exit Guard 配置：{e}")
    })
}

// ---------------------------------------------------------------------------
// Observation & Pure Policy Evaluation
// ---------------------------------------------------------------------------

/// Normalized exit-IP & AI availability observation produced by a single probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExitObservation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country_code: Option<String>,
    /// `datacenter` | `residential` | `mobile` | `vpn`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<IpRiskLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_ip_error: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ai_verdicts: BTreeMap<AiServiceId, ProbeVerdictView>,
    #[serde(default)]
    pub observed_at_ms: u64,
    #[serde(default)]
    pub from_cache: bool,
}

/// Serializable mirror of `probe::ProbeVerdict` for state snapshots and events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeVerdictView {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ProbeVerdictView {
    pub fn from_verdict(v: &ProbeVerdict) -> Self {
        let status = match v.status {
            ProbeStatus::Available => "available",
            ProbeStatus::Restricted => "restricted",
            ProbeStatus::Unavailable => "unavailable",
            ProbeStatus::Failed => "failed",
        };
        Self {
            status: status.to_string(),
            region: v.region.clone(),
            reason: v.reason.clone(),
        }
    }

    pub fn is_available(&self) -> bool {
        self.status == "available"
    }

    pub fn is_failed(&self) -> bool {
        self.status == "failed"
    }
}

impl ExitObservation {
    /// Converts a raw `probe::ExitAndServicesProbe` into a normalized observation.
    pub fn from_probe(
        node: Option<String>,
        probe: ExitAndServicesProbe,
        observed_at_ms: u64,
    ) -> Self {
        let mut ai_verdicts = BTreeMap::new();
        let mut ai_region_hint: Option<String> = None;
        for item in probe.services {
            if let Some(svc) = AiServiceId::parse(&item.id) {
                if ai_region_hint.is_none() {
                    ai_region_hint = item
                        .verdict
                        .region
                        .as_deref()
                        .and_then(normalize_country_code);
                }
                ai_verdicts.insert(svc, ProbeVerdictView::from_verdict(&item.verdict));
            }
        }
        let (ip, region, isp, country_code, ip_type, risk) = match probe.exit_ip {
            Some(exit) => {
                let cc = exit
                    .country_code
                    .as_deref()
                    .and_then(normalize_country_code)
                    .or_else(|| normalize_country_code(&exit.region))
                    .or(ai_region_hint);
                let risk = exit.risk.as_deref().and_then(IpRiskLevel::parse);
                (
                    non_empty(Some(exit.ip.as_str())).map(str::to_string),
                    non_empty(Some(exit.region.as_str())).map(str::to_string),
                    non_empty(Some(exit.isp.as_str())).map(str::to_string),
                    cc,
                    exit.ip_type
                        .map(|t| t.trim().to_ascii_lowercase())
                        .filter(|t| !t.is_empty()),
                    risk,
                )
            }
            None => (None, None, None, ai_region_hint, None, None),
        };
        Self {
            node,
            ip,
            region,
            isp,
            country_code,
            ip_type,
            risk,
            exit_ip_error: probe.exit_ip_error,
            ai_verdicts,
            observed_at_ms,
            from_cache: false,
        }
    }

    pub fn from_exit_ip(node: Option<String>, exit: ExitIp, observed_at_ms: u64) -> Self {
        Self::from_probe(
            node,
            ExitAndServicesProbe {
                exit_ip: Some(exit),
                exit_ip_error: None,
                services: Vec::new(),
            },
            observed_at_ms,
        )
    }
}

/// Structured policy violation reason (R9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExitViolation {
    ProbeFailed {
        detail: String,
    },
    CountryNotAllowed {
        actual: Option<String>,
        allowed: Vec<String>,
    },
    AiServiceUnavailable {
        service: AiServiceId,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    RiskExceeded {
        actual: IpRiskLevel,
        max_allowed: IpRiskLevel,
    },
    DatacenterRejected {
        ip_type: String,
    },
    DriftCountryChanged {
        expected: String,
        actual: Option<String>,
    },
    DriftIpChanged {
        expected: String,
        actual: Option<String>,
    },
}

/// Result of evaluating an [`ExitObservation`] against an [`ExitGuardRule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub passed: bool,
    pub probe_transport_failed: bool,
    pub violations: Vec<ExitViolation>,
}

/// Pure policy evaluator. Set `ignore_exact_ip_drift = true` when screening
/// failover candidates so a healthy fallback node is not rejected just because
/// its IP differs from the old node's exact baseline IP.
pub fn evaluate_policy(
    rule: &ExitGuardRule,
    obs: &ExitObservation,
    ignore_exact_ip_drift: bool,
) -> PolicyEvaluation {
    let mut violations = Vec::new();
    let mut probe_transport_failed = false;

    // 1. Exit IP availability when required by country/risk/datacenter/drift constraints.
    if rule.needs_exit_ip() && obs.ip.is_none() {
        probe_transport_failed = true;
        violations.push(ExitViolation::ProbeFailed {
            detail: obs
                .exit_ip_error
                .clone()
                .unwrap_or_else(|| "exit_ip_unavailable".to_string()),
        });
    }

    // 2. Country whitelist.
    let allowed = normalize_country_list(&rule.allowed_countries);
    if !allowed.is_empty() {
        let actual_cc = obs.country_code.as_deref().and_then(normalize_country_code);
        let ok = actual_cc
            .as_deref()
            .is_some_and(|cc| allowed.iter().any(|item| item == cc));
        if !ok {
            violations.push(ExitViolation::CountryNotAllowed {
                actual: actual_cc,
                allowed,
            });
        }
    }

    // 3. Required AI services (ChatGPT / Claude / Gemini).
    for svc in &rule.required_ai_services {
        match obs.ai_verdicts.get(svc) {
            Some(verdict) if verdict.is_available() => {}
            Some(verdict) => {
                if verdict.is_failed() {
                    probe_transport_failed = true;
                }
                violations.push(ExitViolation::AiServiceUnavailable {
                    service: *svc,
                    status: verdict.status.clone(),
                    reason: verdict.reason.clone(),
                });
            }
            None => {
                probe_transport_failed = true;
                violations.push(ExitViolation::AiServiceUnavailable {
                    service: *svc,
                    status: "failed".to_string(),
                    reason: Some("no_response".to_string()),
                });
            }
        }
    }

    // 4. Maximum risk level threshold.
    if let Some(max_allowed) = rule.max_risk {
        if let Some(actual) = obs.risk {
            if actual > max_allowed {
                violations.push(ExitViolation::RiskExceeded {
                    actual,
                    max_allowed,
                });
            }
        }
    }

    // 5. Reject datacenter IPs.
    if rule.reject_datacenter {
        if let Some(ip_type) = obs.ip_type.as_deref() {
            if ip_type.eq_ignore_ascii_case("datacenter") {
                violations.push(ExitViolation::DatacenterRejected {
                    ip_type: ip_type.to_ascii_lowercase(),
                });
            }
        }
    }

    // 6. Exit drift lock (country / exact_ip).
    if let Some(baseline) = &rule.baseline {
        match rule.drift_lock {
            DriftLockMode::Off => {}
            DriftLockMode::Country => {
                if let Some(expected_cc) =
                    baseline.country_code.as_deref().and_then(normalize_country_code)
                {
                    let actual_cc = obs.country_code.as_deref().and_then(normalize_country_code);
                    if actual_cc.as_deref() != Some(expected_cc.as_str()) {
                        violations.push(ExitViolation::DriftCountryChanged {
                            expected: expected_cc,
                            actual: actual_cc,
                        });
                    }
                }
            }
            DriftLockMode::ExactIp => {
                if !ignore_exact_ip_drift && !baseline.ip.trim().is_empty() {
                    let actual_ip = obs.ip.as_deref().map(str::trim).filter(|s| !s.is_empty());
                    if actual_ip != Some(baseline.ip.trim()) {
                        violations.push(ExitViolation::DriftIpChanged {
                            expected: baseline.ip.trim().to_string(),
                            actual: actual_ip.map(str::to_string),
                        });
                    }
                }
            }
        }
    }

    PolicyEvaluation {
        passed: violations.is_empty(),
        probe_transport_failed,
        violations,
    }
}

// ---------------------------------------------------------------------------
// State Machine, Alerts, Notifications & Backend Abstraction
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleGuardPhase {
    #[default]
    Disabled,
    Idle,
    PreCheckBlocking,
    Healthy,
    Alerting,
    CircuitBroken,
    FailoverSwitched,
    Paused,
}

/// Runtime state of one Exit Guard rule exposed to UI/MCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RuleRuntimeState {
    pub rule_id: String,
    pub phase: RuleGuardPhase,
    pub circuit_broken: bool,
    /// True when kernel circuit break was requested on Mihomo and gracefully degraded.
    #[serde(default)]
    pub circuit_break_degraded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_observation: Option<ExitObservation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last_violations: Vec<ExitViolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at_ms: Option<u64>,
    #[serde(default)]
    pub next_due_at_ms: u64,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff_until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitGuardEventKind {
    PreCheckBlocked,
    ViolationDetected,
    CircuitBroken,
    FailoverSwitched,
    Recovered,
    BaselineAdopted,
    Paused,
    Resumed,
    TestNotification,
}

/// Structured desktop notification payload ready for `tauri-plugin-notification` (R9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardNotification {
    pub kind: ExitGuardEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    pub title: String,
    pub body: String,
    pub timestamp_ms: u64,
}

/// One emitted Exit Guard transition event (for HomeView banner, audit & desktop notifications).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardEvent {
    pub kind: ExitGuardEventKind,
    pub rule_id: String,
    pub rule_name: String,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<ExitViolation>,
    #[serde(default)]
    pub circuit_broken: bool,
    #[serde(default)]
    pub circuit_break_degraded: bool,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<ExitGuardNotification>,
}

/// Active HomeView `.home-notices` alert item for Exit Guard (R9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardBannerAlert {
    pub rule_id: String,
    pub rule_name: String,
    pub phase: RuleGuardPhase,
    /// `warning` | `error` | `info`
    pub severity: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<ExitViolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_country: Option<String>,
    pub can_adopt_baseline: bool,
    #[serde(default)]
    pub circuit_broken: bool,
    #[serde(default)]
    pub circuit_break_degraded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_until_ms: Option<u64>,
    pub timestamp_ms: u64,
}

/// Complete UI/MCP snapshot of Exit Guard configuration, runtime states and banners.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardStatusSnapshot {
    pub enabled: bool,
    pub desktop_notifications: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_paused_until_ms: Option<u64>,
    pub rules: Vec<RuleRuntimeState>,
    pub banner_alerts: Vec<ExitGuardBannerAlert>,
    pub recent_events: Vec<ExitGuardEvent>,
}

/// Result of an explicit single-rule check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExitGuardCheckOutcome {
    pub rule_id: String,
    pub passed: bool,
    pub phase: RuleGuardPhase,
    pub from_cache: bool,
    pub circuit_broken: bool,
    pub circuit_break_degraded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_to: Option<String>,
    pub violations: Vec<ExitViolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<ExitGuardEvent>,
}

/// Abstraction over probing & kernel controller operations so the Exit Guard
/// state machine is 100% deterministic under unit tests and reuses hidden
/// `BILLOW-PROBE*` slots + `/billow/circuit-break` in production.
pub trait ExitGuardBackend: Send + Sync {
    fn probe_target(
        &self,
        node: Option<&str>,
        ai_services: &[AiServiceId],
        need_ip_details: bool,
        now_ms: u64,
        cancel: &AtomicBool,
    ) -> Result<ExitObservation, String>;

    fn select_group_node(&self, group: &str, node: &str) -> Result<(), String>;

    fn close_stale_group_connections(&self, group: &str, selected: &str) -> Result<usize, String>;

    fn trip_circuit_breaker(&self, req: &CircuitBreakRequest) -> Result<CircuitBreakStatus, String>;

    fn clear_circuit_breaker(&self, id: &str) -> Result<CircuitBreakStatus, String>;

    fn resolve_group_now(&self, group: &str) -> Option<String>;

    fn resolve_group_members(&self, group: &str) -> Vec<String>;
}

/// Production backend bridging `ExitGuardEngine` to Billow's controller,
/// hidden `BILLOW-PROBE*` slot pool, and `diagnostics::query_exit_ip`.
pub struct ControllerExitGuardBackend<'a> {
    pub endpoint: ControllerEndpoint,
    pub probe_pool: &'a ProbeSlotPool,
    pub probe_slots: Vec<ProbeSlot>,
    pub fallback_mixed_port: Option<u16>,
    pub exit_timeout: Duration,
    pub service_timeouts: ProbeTimeouts,
}

impl<'a> ControllerExitGuardBackend<'a> {
    pub fn new(
        endpoint: ControllerEndpoint,
        probe_pool: &'a ProbeSlotPool,
        probe_slots: Vec<ProbeSlot>,
        fallback_mixed_port: Option<u16>,
    ) -> Self {
        Self {
            endpoint,
            probe_pool,
            probe_slots,
            fallback_mixed_port,
            exit_timeout: GUARD_EXIT_TIMEOUT,
            service_timeouts: ProbeTimeouts::default(),
        }
    }
}

impl ExitGuardBackend for ControllerExitGuardBackend<'_> {
    fn probe_target(
        &self,
        node: Option<&str>,
        ai_services: &[AiServiceId],
        need_ip_details: bool,
        now_ms: u64,
        cancel: &AtomicBool,
    ) -> Result<ExitObservation, String> {
        let service_ids: Vec<String> = ai_services.iter().map(|s| s.as_str().to_string()).collect();
        let target_node = node.map(str::trim).filter(|n| !n.is_empty());
        let probe_res = match target_node {
            Some(target_node) => {
                // Never fall back to `fallback_mixed_port` when a concrete node was
                // requested: probing the default mixed port would attribute an
                // unrelated exit to `target_node` and poison the cache/failover.
                if self.probe_slots.is_empty() {
                    return Err("no_probe_slots".to_string());
                }
                probe::probe_node_exit_and_services_with_pool(
                    self.probe_pool,
                    &self.endpoint,
                    &self.probe_slots,
                    target_node,
                    &service_ids,
                    need_ip_details,
                    cancel,
                    self.exit_timeout,
                    self.service_timeouts,
                )?
            }
            None => {
                let port = self
                    .fallback_mixed_port
                    .filter(|p| *p > 0)
                    .ok_or_else(|| "no_fallback_mixed_port".to_string())?;
                probe::probe_exit_and_services_via_proxy(
                    &format!("http://127.0.0.1:{port}"),
                    &service_ids,
                    need_ip_details,
                    cancel,
                    self.exit_timeout,
                    self.service_timeouts,
                )?
            }
        };
        Ok(ExitObservation::from_probe(
            target_node.map(str::to_string),
            probe_res,
            now_ms,
        ))
    }

    fn select_group_node(&self, group: &str, node: &str) -> Result<(), String> {
        nodes::put_selection(&self.endpoint, group, node)
    }

    fn close_stale_group_connections(&self, group: &str, selected: &str) -> Result<usize, String> {
        let ids = diagnostics::close_previous_group_connections(&self.endpoint, group, selected)?;
        Ok(ids.len())
    }

    fn trip_circuit_breaker(&self, req: &CircuitBreakRequest) -> Result<CircuitBreakStatus, String> {
        nodes::trip_circuit_breaker(&self.endpoint, req)
    }

    fn clear_circuit_breaker(&self, id: &str) -> Result<CircuitBreakStatus, String> {
        nodes::clear_circuit_breaker(&self.endpoint, Some(id), None, None, None)
    }

    fn resolve_group_now(&self, group: &str) -> Option<String> {
        nodes::fetch_catalog(&self.endpoint)
            .ok()
            .and_then(|cat| cat.now.get(group).cloned())
    }

    fn resolve_group_members(&self, group: &str) -> Vec<String> {
        nodes::fetch_catalog(&self.endpoint)
            .ok()
            .and_then(|cat| cat.members.get(group).cloned())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FailoverCandidate {
    /// Candidate is directly selectable on the guarded strategy group.
    DirectMember { node: String },
    /// Candidate belongs to a nested `fallback_group` that is itself a direct
    /// selectable member of the guarded strategy group.
    NestedGroupMember { via_group: String, node: String },
}

impl FailoverCandidate {
    fn probe_node(&self) -> &str {
        match self {
            Self::DirectMember { node } | Self::NestedGroupMember { node, .. } => node.as_str(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProbeCacheKey {
    node: String,
    services: Vec<AiServiceId>,
    need_ip_details: bool,
}

/// Core Exit Guard state machine managing scheduling, caching, exponential
/// backoff, pre-check gates, kernel circuit-breaking, zero-restart failover,
/// baseline adoption, 30-minute pause, HomeView banners, and notifications.
pub struct ExitGuardEngine {
    config: ExitGuardConfig,
    global_paused_until_ms: Option<u64>,
    states: BTreeMap<String, RuleRuntimeState>,
    cache: HashMap<ProbeCacheKey, ExitObservation>,
    recent_events: VecDeque<ExitGuardEvent>,
}

impl Default for ExitGuardEngine {
    fn default() -> Self {
        Self::new(ExitGuardConfig::default())
    }
}

impl ExitGuardEngine {
    pub fn new(config: ExitGuardConfig) -> Self {
        let config = config.normalized();
        let mut engine = Self {
            config,
            global_paused_until_ms: None,
            states: BTreeMap::new(),
            cache: HashMap::new(),
            recent_events: VecDeque::with_capacity(MAX_RECENT_EVENTS),
        };
        engine.sync_rule_states(None);
        engine
    }

    pub fn config(&self) -> &ExitGuardConfig {
        &self.config
    }

    /// Replaces the active configuration. Any circuit breakers owned by rules
    /// that were removed, disabled, had their scope changed, or when global
    /// `enabled` becomes `false` are automatically cleared on `backend`.
    pub fn update_config(
        &mut self,
        next: ExitGuardConfig,
        backend: Option<&dyn ExitGuardBackend>,
    ) {
        let next = next.normalized();
        let old_rules: HashMap<String, ExitGuardRule> = self
            .config
            .rules
            .iter()
            .cloned()
            .map(|r| (r.id.clone(), r))
            .collect();

        let mut scope_changed_ids: BTreeSet<String> = BTreeSet::new();
        for (rule_id, old_rule) in &old_rules {
            let next_rule = next.rules.iter().find(|r| r.id == *rule_id);
            let old_breaker_id = old_rule.scope.breaker_id(rule_id);
            let scope_changed = next_rule.is_some_and(|r| {
                r.scope != old_rule.scope || r.scope.breaker_id(rule_id) != old_breaker_id
            });
            if scope_changed {
                scope_changed_ids.insert(rule_id.clone());
            }

            let keep_same_breaker = next.enabled
                && next_rule.is_some_and(|r| {
                    r.enabled
                        && r.scope == old_rule.scope
                        && r.scope.breaker_id(rule_id) == old_breaker_id
                });
            if !keep_same_breaker
                && self
                    .states
                    .get(rule_id)
                    .is_some_and(|st| st.circuit_broken)
            {
                if let Some(backend) = backend {
                    let still_broken_by_other = next.enabled
                        && next.rules.iter().any(|other| {
                            other.id != *rule_id
                                && other.enabled
                                && old_rules
                                    .get(&other.id)
                                    .is_some_and(|prev| prev.scope == other.scope)
                                && other.scope.breaker_id(&other.id) == old_breaker_id
                                && self
                                    .states
                                    .get(&other.id)
                                    .is_some_and(|st| st.circuit_broken)
                        });
                    if !still_broken_by_other {
                        let _ = backend.clear_circuit_breaker(&old_breaker_id);
                    }
                }
            }
        }

        // Reset runtime state for rules whose target scope changed so stale
        // circuit_broken / node / violations / backoff do not carry over.
        for rule_id in &scope_changed_ids {
            self.states.remove(rule_id);
        }

        self.config = next;
        self.sync_rule_states(backend);
    }

    fn sync_rule_states(&mut self, _backend: Option<&dyn ExitGuardBackend>) {
        let valid_ids: BTreeSet<String> = self.config.rules.iter().map(|r| r.id.clone()).collect();
        self.states.retain(|id, _| valid_ids.contains(id));

        for rule in &self.config.rules {
            let entry = self.states.entry(rule.id.clone()).or_insert_with(|| {
                RuleRuntimeState {
                    rule_id: rule.id.clone(),
                    phase: if self.config.enabled && rule.enabled {
                        RuleGuardPhase::Idle
                    } else {
                        RuleGuardPhase::Disabled
                    },
                    ..Default::default()
                }
            });
            if !self.config.enabled || !rule.enabled {
                entry.phase = RuleGuardPhase::Disabled;
                entry.circuit_broken = false;
                entry.circuit_break_degraded = false;
                entry.last_violations.clear();
            } else if entry.phase == RuleGuardPhase::Disabled {
                entry.phase = RuleGuardPhase::Idle;
            }
        }
    }

    pub fn is_globally_paused(&self, now_ms: u64) -> bool {
        self.global_paused_until_ms
            .is_some_and(|until| now_ms < until)
    }

    pub fn is_rule_paused(&self, rule_id: &str, now_ms: u64) -> bool {
        if self.is_globally_paused(now_ms) {
            return true;
        }
        self.states
            .get(rule_id)
            .and_then(|st| st.paused_until_ms)
            .is_some_and(|until| now_ms < until)
    }

    /// Returns rule IDs due for periodic checking at `now_ms`.
    /// ALWAYS returns empty when `config.enabled == false` (R1, R9).
    pub fn due_rules(&self, now_ms: u64) -> Vec<String> {
        if !self.config.enabled || self.is_globally_paused(now_ms) {
            return Vec::new();
        }
        let mut due = Vec::new();
        for rule in &self.config.rules {
            if !rule.enabled {
                continue;
            }
            let Some(st) = self.states.get(&rule.id) else {
                continue;
            };
            if st.paused_until_ms.is_some_and(|until| now_ms < until) {
                continue;
            }
            if st.backoff_until_ms.is_some_and(|until| now_ms < until) {
                continue;
            }
            if now_ms >= st.next_due_at_ms {
                due.push(rule.id.clone());
            }
        }
        due
    }

    /// Startup hook: when `enabled == true`, enforces `pre_check_gate` on rules
    /// that opted in (blocking traffic until verification passes). When disabled,
    /// performs ZERO probes and installs ZERO circuit breakers (R1, R9).
    pub fn on_startup(
        &mut self,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        cancel: &AtomicBool,
    ) -> Vec<ExitGuardEvent> {
        if !self.config.enabled || self.is_globally_paused(now_ms) {
            return Vec::new();
        }
        let rule_ids: Vec<String> = self
            .config
            .rules
            .iter()
            .filter(|r| r.enabled && r.pre_check_gate && !self.is_rule_paused(&r.id, now_ms))
            .map(|r| r.id.clone())
            .collect();
        let mut events = Vec::new();
        for rule_id in rule_ids {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            if let Some(ev) = self.engage_pre_check_gate(&rule_id, backend, now_ms) {
                events.push(ev);
            }
            if let Ok(outcome) = self.check_rule(&rule_id, backend, now_ms, true, cancel) {
                if let Some(ev) = outcome.event {
                    events.push(ev);
                }
            }
        }
        events
    }

    /// Node-change hook: re-checks enabled rules guarding `group`. If a rule has
    /// `pre_check_gate == true`, immediately trips the kernel circuit breaker
    /// before probing so unverified traffic cannot leak during verification (R9).
    pub fn on_node_changed(
        &mut self,
        group: &str,
        new_node: &str,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        cancel: &AtomicBool,
    ) -> Vec<ExitGuardEvent> {
        if !self.config.enabled || self.is_globally_paused(now_ms) {
            return Vec::new();
        }
        let matching_ids: Vec<String> = self
            .config
            .rules
            .iter()
            .filter(|r| {
                r.enabled
                    && (r.check_on_node_change || r.pre_check_gate)
                    && r.scope.group_name() == Some(group)
                    && !self.is_rule_paused(&r.id, now_ms)
            })
            .map(|r| r.id.clone())
            .collect();

        let mut events = Vec::new();
        for rule_id in matching_ids {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            if let Some(st) = self.states.get_mut(&rule_id) {
                st.active_node = Some(new_node.to_string());
            }
            let has_pre_check = self
                .config
                .rules
                .iter()
                .find(|r| r.id == rule_id)
                .is_some_and(|r| r.pre_check_gate);
            if has_pre_check {
                if let Some(ev) = self.engage_pre_check_gate(&rule_id, backend, now_ms) {
                    events.push(ev);
                }
            }
            if let Ok(outcome) =
                self.check_rule_with_node(&rule_id, Some(new_node), backend, now_ms, true, cancel)
            {
                if let Some(ev) = outcome.event {
                    events.push(ev);
                }
            }
        }
        events
    }

    /// Runs all currently due periodic checks at `now_ms`.
    /// Guaranteed no-op while `config.enabled == false`.
    pub fn run_due_checks(
        &mut self,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        cancel: &AtomicBool,
    ) -> Vec<ExitGuardEvent> {
        let due = self.due_rules(now_ms);
        if due.is_empty() {
            return Vec::new();
        }
        let mut events = Vec::new();
        for rule_id in due {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            if let Ok(outcome) = self.check_rule(&rule_id, backend, now_ms, false, cancel) {
                if let Some(ev) = outcome.event {
                    events.push(ev);
                }
            }
        }
        events
    }

    fn engage_pre_check_gate(
        &mut self,
        rule_id: &str,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
    ) -> Option<ExitGuardEvent> {
        let rule = self.config.rules.iter().find(|r| r.id == rule_id)?.clone();
        let req = rule
            .scope
            .circuit_break_request(&rule.id, "exit_guard_pre_check");
        let (broken, degraded) = match backend.trip_circuit_breaker(&req) {
            Ok(status) => (status.supported, !status.supported),
            Err(_) => (false, true),
        };
        if let Some(st) = self.states.get_mut(rule_id) {
            st.phase = RuleGuardPhase::PreCheckBlocking;
            st.circuit_broken = broken;
            st.circuit_break_degraded = degraded;
        }
        let ev = ExitGuardEvent {
            kind: ExitGuardEventKind::PreCheckBlocked,
            rule_id: rule.id.clone(),
            rule_name: rule.display_name().to_string(),
            timestamp_ms: now_ms,
            node: self
                .states
                .get(rule_id)
                .and_then(|s| s.active_node.clone()),
            switched_from: None,
            switched_to: None,
            violations: Vec::new(),
            circuit_broken: broken,
            circuit_break_degraded: degraded,
            summary: format!("{} 正在进行出口前验放行校验", rule.display_name()),
            notification: None,
        };
        self.push_event(ev.clone());
        Some(ev)
    }

    /// Evaluates one rule now. Refuses if global Exit Guard is disabled.
    pub fn check_rule(
        &mut self,
        rule_id: &str,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        bypass_cache: bool,
        cancel: &AtomicBool,
    ) -> Result<ExitGuardCheckOutcome, String> {
        self.check_rule_with_node(rule_id, None, backend, now_ms, bypass_cache, cancel)
    }

    fn check_rule_with_node(
        &mut self,
        rule_id: &str,
        explicit_node: Option<&str>,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        bypass_cache: bool,
        cancel: &AtomicBool,
    ) -> Result<ExitGuardCheckOutcome, String> {
        if !self.config.enabled {
            return Err("exit_guard_disabled".to_string());
        }
        let rule_index = self
            .config
            .rules
            .iter()
            .position(|r| r.id == rule_id)
            .ok_or_else(|| format!("exit_guard_rule_not_found:{rule_id}"))?;
        let rule = self.config.rules[rule_index].clone();
        if !rule.enabled {
            return Err("exit_guard_rule_disabled".to_string());
        }

        // Auto-expire pause if window elapsed.
        if let Some(st) = self.states.get_mut(rule_id) {
            if st.paused_until_ms.is_some_and(|until| now_ms >= until) {
                st.paused_until_ms = None;
                if st.phase == RuleGuardPhase::Paused {
                    st.phase = RuleGuardPhase::Idle;
                }
            }
        }
        if self.is_rule_paused(rule_id, now_ms) {
            return Err("exit_guard_paused".to_string());
        }

        let target_node: Option<String> = explicit_node
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                rule.scope
                    .group_name()
                    .and_then(|g| backend.resolve_group_now(g))
            });

        let (observation, probe_error) =
            if rule.scope.group_name().is_some() && target_node.is_none() {
                let err = format!(
                    "group_node_unresolved:{}",
                    rule.scope.group_name().unwrap_or_default()
                );
                (
                    ExitObservation {
                        exit_ip_error: Some(err.clone()),
                        observed_at_ms: now_ms,
                        ..Default::default()
                    },
                    Some(err),
                )
            } else {
                match self.probe_with_cache(
                    target_node.as_deref(),
                    &rule.required_ai_services,
                    rule.needs_ip_details(),
                    backend,
                    now_ms,
                    bypass_cache,
                    cancel,
                ) {
                    Ok(obs) => (obs, None),
                    Err(err) if err == probe::REASON_CANCELLED => return Err(err),
                    Err(err) => (
                        ExitObservation {
                            node: target_node.clone(),
                            exit_ip_error: Some(err.clone()),
                            observed_at_ms: now_ms,
                            ..Default::default()
                        },
                        Some(err),
                    ),
                }
            };
        let from_cache = observation.from_cache;
        let eval = if let Some(err) = probe_error.as_ref() {
            PolicyEvaluation {
                passed: false,
                probe_transport_failed: true,
                violations: vec![ExitViolation::ProbeFailed {
                    detail: err.clone(),
                }],
            }
        } else {
            evaluate_policy(&rule, &observation, false)
        };

        let interval_ms = rule.effective_interval_secs(&self.config).saturating_mul(1000);
        let prev_phase = self
            .states
            .get(rule_id)
            .map(|s| s.phase)
            .unwrap_or(RuleGuardPhase::Idle);
        let prev_broken = self
            .states
            .get(rule_id)
            .is_some_and(|s| s.circuit_broken);

        // Update exponential backoff on transport failure; reset on healthy probe response.
        let (consecutive_failures, backoff_until_ms) = {
            let prev_failures = self
                .states
                .get(rule_id)
                .map(|s| s.consecutive_failures)
                .unwrap_or(0);
            if eval.probe_transport_failed {
                let next_failures = prev_failures.saturating_add(1);
                let shift = next_failures.saturating_sub(1).min(10);
                let delay_secs = self
                    .config
                    .backoff_base_secs
                    .saturating_mul(1u64 << shift)
                    .min(self.config.backoff_max_secs);
                (next_failures, Some(now_ms.saturating_add(delay_secs * 1000)))
            } else {
                (0, None)
            }
        };

        if eval.passed {
            // Auto-establish baseline on first clean pass when drift_lock is enabled.
            if rule.drift_lock != DriftLockMode::Off && rule.baseline.is_none() {
                if let Some(ip) = observation.ip.clone() {
                    self.config.rules[rule_index].baseline = Some(ExitBaseline {
                        ip,
                        country_code: observation.country_code.clone(),
                        node: target_node.clone(),
                        adopted_at_ms: now_ms,
                    });
                }
            }
            if prev_broken {
                let _ = backend.clear_circuit_breaker(&rule.scope.breaker_id(&rule.id));
            }
            let st = self.states.entry(rule.id.clone()).or_default();
            st.rule_id = rule.id.clone();
            st.phase = RuleGuardPhase::Healthy;
            st.circuit_broken = false;
            st.circuit_break_degraded = false;
            st.active_node = target_node.clone();
            st.last_observation = Some(observation);
            st.last_violations.clear();
            st.last_checked_at_ms = Some(now_ms);
            st.next_due_at_ms = now_ms.saturating_add(interval_ms);
            st.consecutive_failures = consecutive_failures;
            st.backoff_until_ms = backoff_until_ms;
            st.last_error = None;

            let recovered = matches!(
                prev_phase,
                RuleGuardPhase::Alerting
                    | RuleGuardPhase::CircuitBroken
                    | RuleGuardPhase::PreCheckBlocking
            );
            let event = if recovered {
                let summary = format!("{} 出口已恢复合规", rule.display_name());
                let ev = self.make_event(
                    ExitGuardEventKind::Recovered,
                    &rule,
                    now_ms,
                    target_node,
                    None,
                    None,
                    Vec::new(),
                    false,
                    false,
                    summary,
                    true,
                );
                self.push_event(ev.clone());
                Some(ev)
            } else {
                None
            };

            return Ok(ExitGuardCheckOutcome {
                rule_id: rule.id,
                passed: true,
                phase: RuleGuardPhase::Healthy,
                from_cache,
                circuit_broken: false,
                circuit_break_degraded: false,
                switched_to: None,
                violations: Vec::new(),
                event,
            });
        }

        // Policy violation path: apply AlertOnly / CircuitBreak / AutoFailover.
        let final_phase;
        let mut circuit_broken = prev_broken;
        let mut circuit_break_degraded = false;
        let mut switched_from: Option<String> = None;
        let mut switched_to: Option<String> = None;
        let mut final_observation = observation;
        let mut final_violations = eval.violations.clone();
        let event_kind;
        let mut last_error: Option<String> = probe_error
            .clone()
            .or_else(|| final_observation.exit_ip_error.clone());
        let mut final_consecutive_failures = consecutive_failures;
        let mut final_backoff_until_ms = backoff_until_ms;

        match rule.action {
            ExitGuardAction::AlertOnly => {
                if prev_broken {
                    let _ = backend.clear_circuit_breaker(&rule.scope.breaker_id(&rule.id));
                    circuit_broken = false;
                }
                final_phase = RuleGuardPhase::Alerting;
                event_kind = ExitGuardEventKind::ViolationDetected;
            }
            ExitGuardAction::CircuitBreak => {
                let reason = summarize_violations(&final_violations);
                let req = rule.scope.circuit_break_request(&rule.id, reason);
                match backend.trip_circuit_breaker(&req) {
                    Ok(status) => {
                        circuit_broken = status.supported;
                        circuit_break_degraded = !status.supported;
                    }
                    Err(err) => {
                        circuit_broken = false;
                        circuit_break_degraded = true;
                        last_error = Some(match last_error {
                            Some(prev) if prev != err => format!("{prev}; {err}"),
                            _ => err,
                        });
                    }
                }
                final_phase = if circuit_broken {
                    RuleGuardPhase::CircuitBroken
                } else {
                    RuleGuardPhase::Alerting
                };
                event_kind = ExitGuardEventKind::CircuitBroken;
            }
            ExitGuardAction::AutoFailover => {
                let failover = if probe_error.as_deref() == Some("no_probe_slots") {
                    Ok(None)
                } else {
                    self.attempt_failover(
                        &rule,
                        target_node.as_deref(),
                        backend,
                        now_ms,
                        cancel,
                    )
                };
                match failover {
                    Err(err) if err == probe::REASON_CANCELLED => return Err(err),
                    Ok(Some((candidate, candidate_obs))) => {
                        if prev_broken {
                            let _ = backend.clear_circuit_breaker(&rule.scope.breaker_id(&rule.id));
                        }
                        circuit_broken = false;
                        circuit_break_degraded = false;
                        switched_from = target_node.clone();
                        switched_to = Some(candidate.clone());
                        // Update baseline to the verified compliant failover node when drift lock is active
                        // so subsequent ticks track drift from the newly active compliant exit.
                        if rule.drift_lock != DriftLockMode::Off {
                            if let Some(ip) = candidate_obs.ip.clone() {
                                self.config.rules[rule_index].baseline = Some(ExitBaseline {
                                    ip,
                                    country_code: candidate_obs.country_code.clone(),
                                    node: Some(candidate.clone()),
                                    adopted_at_ms: now_ms,
                                });
                            }
                        }
                        final_observation = candidate_obs;
                        final_violations.clear();
                        last_error = None;
                        final_consecutive_failures = 0;
                        final_backoff_until_ms = None;
                        final_phase = RuleGuardPhase::FailoverSwitched;
                        event_kind = ExitGuardEventKind::FailoverSwitched;
                    }
                    Ok(None) | Err(_) => {
                        if let Err(err) = failover {
                            last_error = Some(match last_error {
                                Some(prev) if prev != err => format!("{prev}; {err}"),
                                _ => err,
                            });
                        }
                        if rule.circuit_break_on_failover_exhausted {
                            let reason = format!(
                                "auto_failover_exhausted: {}",
                                summarize_violations(&final_violations)
                            );
                            let req = rule.scope.circuit_break_request(&rule.id, reason);
                            match backend.trip_circuit_breaker(&req) {
                                Ok(status) => {
                                    circuit_broken = status.supported;
                                    circuit_break_degraded = !status.supported;
                                }
                                Err(err) => {
                                    circuit_broken = false;
                                    circuit_break_degraded = true;
                                    last_error = Some(match last_error {
                                        Some(prev) if prev != err => format!("{prev}; {err}"),
                                        _ => err,
                                    });
                                }
                            }
                            final_phase = if circuit_broken {
                                RuleGuardPhase::CircuitBroken
                            } else {
                                RuleGuardPhase::Alerting
                            };
                            event_kind = ExitGuardEventKind::CircuitBroken;
                        } else {
                            if prev_broken {
                                let _ = backend
                                    .clear_circuit_breaker(&rule.scope.breaker_id(&rule.id));
                                circuit_broken = false;
                            }
                            final_phase = RuleGuardPhase::Alerting;
                            event_kind = ExitGuardEventKind::ViolationDetected;
                        }
                    }
                }
            }
        }

        let summary = match event_kind {
            ExitGuardEventKind::FailoverSwitched => format!(
                "{} 已自动切备：{} → {}",
                rule.display_name(),
                switched_from.as_deref().unwrap_or("当前节点"),
                switched_to.as_deref().unwrap_or("备用节点")
            ),
            ExitGuardEventKind::CircuitBroken if circuit_broken => format!(
                "{} 已熔断阻断：{}",
                rule.display_name(),
                summarize_violations(&final_violations)
            ),
            ExitGuardEventKind::CircuitBroken => format!(
                "{} 出口违规（当前内核不支持熔断，已降级告警）：{}",
                rule.display_name(),
                summarize_violations(&final_violations)
            ),
            _ => format!(
                "{} 出口违规：{}",
                rule.display_name(),
                summarize_violations(&final_violations)
            ),
        };

        let should_notify = prev_phase != final_phase || event_kind == ExitGuardEventKind::FailoverSwitched;
        let active_node_after = switched_to.clone().or(target_node);
        let st = self.states.entry(rule.id.clone()).or_default();
        st.rule_id = rule.id.clone();
        st.phase = final_phase;
        st.circuit_broken = circuit_broken;
        st.circuit_break_degraded = circuit_break_degraded;
        st.active_node = active_node_after.clone();
        st.switched_from = switched_from.clone();
        st.switched_to = switched_to.clone();
        st.last_observation = Some(final_observation);
        st.last_violations = final_violations.clone();
        st.last_checked_at_ms = Some(now_ms);
        st.next_due_at_ms = now_ms.saturating_add(interval_ms);
        st.consecutive_failures = final_consecutive_failures;
        st.backoff_until_ms = final_backoff_until_ms;
        st.last_error = last_error;

        let ev = self.make_event(
            event_kind,
            &rule,
            now_ms,
            active_node_after,
            switched_from,
            switched_to.clone(),
            final_violations.clone(),
            circuit_broken,
            circuit_break_degraded,
            summary,
            should_notify,
        );
        self.push_event(ev.clone());

        Ok(ExitGuardCheckOutcome {
            rule_id: rule.id,
            passed: final_phase == RuleGuardPhase::FailoverSwitched,
            phase: final_phase,
            from_cache,
            circuit_broken,
            circuit_break_degraded,
            switched_to,
            violations: final_violations,
            event: Some(ev),
        })
    }

    fn attempt_failover(
        &mut self,
        rule: &ExitGuardRule,
        current_node: Option<&str>,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        cancel: &AtomicBool,
    ) -> Result<Option<(String, ExitObservation)>, String> {
        let Some(group) = rule.scope.group_name() else {
            return Ok(None);
        };
        let group_members = backend.resolve_group_members(group);
        let group_member_set: BTreeSet<&str> = group_members.iter().map(String::as_str).collect();
        let has_member_catalog = !group_member_set.is_empty();

        let fb_group = rule.fallback_group.as_deref();
        let fb_is_direct_member = fb_group
            .is_some_and(|fb| has_member_catalog && group_member_set.contains(fb));
        let fb_members: Vec<String> = fb_group
            .map(|fb| backend.resolve_group_members(fb))
            .unwrap_or_default();
        let fb_member_set: BTreeSet<&str> = fb_members.iter().map(String::as_str).collect();
        let fb_current = fb_group
            .filter(|fb| current_node == Some(*fb))
            .and_then(|fb| backend.resolve_group_now(fb));

        let mut candidates: Vec<FailoverCandidate> = Vec::new();
        let mut seen_probe_targets: BTreeSet<String> = BTreeSet::new();
        if let Some(cur) = current_node {
            seen_probe_targets.insert(cur.to_string());
        }
        if let Some(cur_fb) = fb_current.as_deref() {
            seen_probe_targets.insert(cur_fb.to_string());
        }

        for node in &rule.fallback_nodes {
            if node.is_empty()
                || node.eq_ignore_ascii_case("DIRECT")
                || node.eq_ignore_ascii_case("REJECT")
            {
                continue;
            }
            if !has_member_catalog || group_member_set.contains(node.as_str()) {
                if seen_probe_targets.insert(node.clone()) {
                    candidates.push(FailoverCandidate::DirectMember { node: node.clone() });
                }
            } else if fb_is_direct_member && fb_member_set.contains(node.as_str()) {
                if let Some(via_group) = fb_group {
                    if seen_probe_targets.insert(node.clone()) {
                        candidates.push(FailoverCandidate::NestedGroupMember {
                            via_group: via_group.to_string(),
                            node: node.clone(),
                        });
                    }
                }
            }
        }

        if let Some(via_group) = fb_group {
            for member in fb_members {
                if member.is_empty()
                    || member.eq_ignore_ascii_case("DIRECT")
                    || member.eq_ignore_ascii_case("REJECT")
                {
                    continue;
                }
                if !has_member_catalog || group_member_set.contains(member.as_str()) {
                    if seen_probe_targets.insert(member.clone()) {
                        candidates.push(FailoverCandidate::DirectMember { node: member });
                    }
                } else if fb_is_direct_member {
                    if seen_probe_targets.insert(member.clone()) {
                        candidates.push(FailoverCandidate::NestedGroupMember {
                            via_group: via_group.to_string(),
                            node: member,
                        });
                    }
                }
            }
        }

        let mut last_select_err: Option<String> = None;
        for candidate in candidates.into_iter().take(MAX_FAILOVER_CANDIDATES) {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(probe::REASON_CANCELLED.to_string());
            }
            let probe_node = candidate.probe_node();
            let obs = match self.probe_with_cache(
                Some(probe_node),
                &rule.required_ai_services,
                rule.needs_ip_details(),
                backend,
                now_ms,
                false,
                cancel,
            ) {
                Ok(obs) => obs,
                Err(err) if err == probe::REASON_CANCELLED => return Err(err),
                Err(_) => continue,
            };
            let eval = evaluate_policy(rule, &obs, true);
            if !eval.passed {
                continue;
            }
            match &candidate {
                FailoverCandidate::DirectMember { node } => {
                    if let Err(err) = backend.select_group_node(group, node) {
                        last_select_err = Some(err);
                        continue;
                    }
                    let _ = backend.close_stale_group_connections(group, node);
                    return Ok(Some((node.clone(), obs)));
                }
                FailoverCandidate::NestedGroupMember { via_group, node } => {
                    let prev_sub = backend.resolve_group_now(via_group);
                    let mut changed_sub = false;
                    if prev_sub.as_deref() != Some(node.as_str()) {
                        match backend.select_group_node(via_group, node) {
                            Ok(()) => changed_sub = true,
                            Err(err) => {
                                last_select_err = Some(err);
                                continue;
                            }
                        }
                    }
                    if let Err(err) = backend.select_group_node(group, via_group) {
                        if changed_sub {
                            if let Some(prev) = prev_sub.as_deref() {
                                let _ = backend.select_group_node(via_group, prev);
                            }
                        }
                        last_select_err = Some(err);
                        continue;
                    }
                    let _ = backend.close_stale_group_connections(via_group, node);
                    let _ = backend.close_stale_group_connections(group, via_group);
                    return Ok(Some((node.clone(), obs)));
                }
            }
        }
        if let Some(err) = last_select_err {
            return Err(err);
        }
        Ok(None)
    }

    #[allow(clippy::too_many_arguments)]
    fn probe_with_cache(
        &mut self,
        node: Option<&str>,
        ai_services: &[AiServiceId],
        need_ip_details: bool,
        backend: &dyn ExitGuardBackend,
        now_ms: u64,
        bypass_cache: bool,
        cancel: &AtomicBool,
    ) -> Result<ExitObservation, String> {
        let mut sorted_services = ai_services.to_vec();
        sorted_services.sort();
        sorted_services.dedup();
        let key = ProbeCacheKey {
            node: node.unwrap_or("__default_exit__").to_string(),
            services: sorted_services.clone(),
            need_ip_details,
        };
        let ttl_ms = self.config.cache_ttl_secs.saturating_mul(1000);
        if !bypass_cache {
            if let Some(cached) = self.cache.get(&key) {
                if now_ms.saturating_sub(cached.observed_at_ms) < ttl_ms {
                    let mut hit = cached.clone();
                    hit.from_cache = true;
                    return Ok(hit);
                }
            }
        }
        let obs = backend.probe_target(node, &sorted_services, need_ip_details, now_ms, cancel)?;
        if obs.ip.is_some() || !obs.ai_verdicts.is_empty() {
            if self.cache.len() >= MAX_CACHE_ENTRIES {
                self.cache
                    .retain(|_, v| now_ms.saturating_sub(v.observed_at_ms) < ttl_ms);
                if self.cache.len() >= MAX_CACHE_ENTRIES {
                    self.cache.clear();
                }
            }
            let mut stored = obs.clone();
            stored.from_cache = false;
            self.cache.insert(key, stored);
        }
        Ok(obs)
    }

    /// One-click "采纳当前出口为新基线" (R9, R10). Updates `rule.baseline` from
    /// the latest observation, re-evaluates, and clears active circuit breaker if
    /// all remaining constraints now pass.
    pub fn adopt_current_baseline(
        &mut self,
        rule_id: &str,
        backend: Option<&dyn ExitGuardBackend>,
        now_ms: u64,
    ) -> Result<ExitGuardEvent, String> {
        let idx = self
            .config
            .rules
            .iter()
            .position(|r| r.id == rule_id)
            .ok_or_else(|| format!("exit_guard_rule_not_found:{rule_id}"))?;
        let obs = self
            .states
            .get(rule_id)
            .and_then(|s| s.last_observation.clone())
            .ok_or_else(|| "exit_guard_no_observation".to_string())?;
        let ip = obs
            .ip
            .clone()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "exit_guard_no_exit_ip".to_string())?;

        self.config.rules[idx].baseline = Some(ExitBaseline {
            ip,
            country_code: obs.country_code.clone(),
            node: obs
                .node
                .clone()
                .or_else(|| self.states.get(rule_id).and_then(|s| s.active_node.clone())),
            adopted_at_ms: now_ms,
        });
        let updated_rule = self.config.rules[idx].clone();
        let eval = evaluate_policy(&updated_rule, &obs, false);

        let (active_node, circuit_broken, circuit_break_degraded) = {
            let st = self.states.entry(rule_id.to_string()).or_default();
            st.last_violations = eval.violations.clone();
            if eval.passed {
                if st.circuit_broken {
                    if let Some(backend) = backend {
                        let _ = backend
                            .clear_circuit_breaker(&updated_rule.scope.breaker_id(&updated_rule.id));
                    }
                }
                st.circuit_broken = false;
                st.circuit_break_degraded = false;
                st.phase = RuleGuardPhase::Healthy;
            }
            (
                st.active_node.clone(),
                st.circuit_broken,
                st.circuit_break_degraded,
            )
        };
        let summary = if eval.passed {
            format!("{} 已采纳当前出口为新基线并恢复放行", updated_rule.display_name())
        } else {
            format!(
                "{} 已采纳当前出口基线，但仍存在其他违规：{}",
                updated_rule.display_name(),
                summarize_violations(&eval.violations)
            )
        };
        let ev = self.make_event(
            ExitGuardEventKind::BaselineAdopted,
            &updated_rule,
            now_ms,
            active_node,
            None,
            None,
            eval.violations,
            circuit_broken,
            circuit_break_degraded,
            summary,
            false,
        );
        self.push_event(ev.clone());
        Ok(ev)
    }

    /// One-click "暂停守卫 30 分钟" for a specific rule (R9, R10).
    /// Immediately clears any active circuit breaker so traffic resumes.
    pub fn pause_rule(
        &mut self,
        rule_id: &str,
        duration_secs: u64,
        backend: Option<&dyn ExitGuardBackend>,
        now_ms: u64,
    ) -> Result<ExitGuardEvent, String> {
        let rule = self
            .config
            .rules
            .iter()
            .find(|r| r.id == rule_id)
            .cloned()
            .ok_or_else(|| format!("exit_guard_rule_not_found:{rule_id}"))?;
        let duration_secs = duration_secs.clamp(60, 24 * 3600);
        let until_ms = now_ms.saturating_add(duration_secs.saturating_mul(1000));

        let active_node = {
            let st = self.states.entry(rule_id.to_string()).or_default();
            if st.circuit_broken {
                if let Some(backend) = backend {
                    let _ = backend.clear_circuit_breaker(&rule.scope.breaker_id(&rule.id));
                }
            }
            st.circuit_broken = false;
            st.circuit_break_degraded = false;
            st.paused_until_ms = Some(until_ms);
            st.phase = RuleGuardPhase::Paused;
            st.last_violations.clear();
            st.active_node.clone()
        };

        let minutes = duration_secs / 60;
        let summary = format!("{} 已暂停守卫 {} 分钟", rule.display_name(), minutes);
        let ev = self.make_event(
            ExitGuardEventKind::Paused,
            &rule,
            now_ms,
            active_node,
            None,
            None,
            Vec::new(),
            false,
            false,
            summary,
            false,
        );
        self.push_event(ev.clone());
        Ok(ev)
    }

    /// Convenience helper for R9/R10 "暂停 30 分钟".
    pub fn pause_rule_30m(
        &mut self,
        rule_id: &str,
        backend: Option<&dyn ExitGuardBackend>,
        now_ms: u64,
    ) -> Result<ExitGuardEvent, String> {
        self.pause_rule(rule_id, DEFAULT_PAUSE_SECS, backend, now_ms)
    }

    /// Resumes a paused rule immediately and marks it due on the next tick.
    pub fn resume_rule(&mut self, rule_id: &str, now_ms: u64) -> Result<ExitGuardEvent, String> {
        let rule = self
            .config
            .rules
            .iter()
            .find(|r| r.id == rule_id)
            .cloned()
            .ok_or_else(|| format!("exit_guard_rule_not_found:{rule_id}"))?;
        let (active_node, circuit_broken, circuit_break_degraded) = {
            let st = self.states.entry(rule_id.to_string()).or_default();
            st.paused_until_ms = None;
            st.next_due_at_ms = now_ms;
            st.backoff_until_ms = None;
            if self.config.enabled && rule.enabled {
                st.phase = RuleGuardPhase::Idle;
            }
            (
                st.active_node.clone(),
                st.circuit_broken,
                st.circuit_break_degraded,
            )
        };
        let ev = self.make_event(
            ExitGuardEventKind::Resumed,
            &rule,
            now_ms,
            active_node,
            None,
            None,
            Vec::new(),
            circuit_broken,
            circuit_break_degraded,
            format!("{} 已恢复出口风控守护", rule.display_name()),
            false,
        );
        self.push_event(ev.clone());
        Ok(ev)
    }

    /// Globally pauses all Exit Guard rules for `duration_secs` and releases
    /// every active circuit breaker immediately.
    pub fn pause_all(
        &mut self,
        duration_secs: u64,
        backend: Option<&dyn ExitGuardBackend>,
        now_ms: u64,
    ) -> u64 {
        let duration_secs = duration_secs.clamp(60, 24 * 3600);
        let until_ms = now_ms.saturating_add(duration_secs.saturating_mul(1000));
        self.global_paused_until_ms = Some(until_ms);
        for rule in &self.config.rules {
            if let Some(st) = self.states.get_mut(&rule.id) {
                if st.circuit_broken {
                    if let Some(backend) = backend {
                        let _ = backend.clear_circuit_breaker(&rule.scope.breaker_id(&rule.id));
                    }
                }
                st.circuit_broken = false;
                st.circuit_break_degraded = false;
                st.paused_until_ms = Some(until_ms);
                if self.config.enabled && rule.enabled {
                    st.phase = RuleGuardPhase::Paused;
                }
            }
        }
        until_ms
    }

    pub fn resume_all(&mut self, now_ms: u64) {
        self.global_paused_until_ms = None;
        for rule in &self.config.rules {
            if let Some(st) = self.states.get_mut(&rule.id) {
                st.paused_until_ms = None;
                st.next_due_at_ms = now_ms;
                st.backoff_until_ms = None;
                if self.config.enabled && rule.enabled && st.phase == RuleGuardPhase::Paused {
                    st.phase = RuleGuardPhase::Idle;
                }
            }
        }
    }

    /// Produces active HomeView `.home-notices` alert banners (R9).
    pub fn banner_alerts(&self, now_ms: u64) -> Vec<ExitGuardBannerAlert> {
        if !self.config.enabled {
            return Vec::new();
        }
        let mut alerts = Vec::new();
        for rule in &self.config.rules {
            if !rule.enabled {
                continue;
            }
            let Some(st) = self.states.get(&rule.id) else {
                continue;
            };
            if st.paused_until_ms.is_some_and(|until| now_ms < until) {
                continue;
            }
            let (show, severity) = match st.phase {
                RuleGuardPhase::CircuitBroken => (true, "error"),
                RuleGuardPhase::Alerting | RuleGuardPhase::PreCheckBlocking => (true, "warning"),
                RuleGuardPhase::FailoverSwitched => (true, "info"),
                _ => (false, "info"),
            };
            if !show {
                continue;
            }
            let current_ip = st.last_observation.as_ref().and_then(|o| o.ip.clone());
            let current_country = st
                .last_observation
                .as_ref()
                .and_then(|o| o.country_code.clone());
            let summary = match st.phase {
                RuleGuardPhase::FailoverSwitched => format!(
                    "{} 已自动切备至 {}",
                    rule.display_name(),
                    st.switched_to.as_deref().unwrap_or("备用节点")
                ),
                RuleGuardPhase::PreCheckBlocking => {
                    format!("{} 正在进行出口前验放行校验", rule.display_name())
                }
                RuleGuardPhase::CircuitBroken => format!(
                    "{} 已熔断阻断：{}",
                    rule.display_name(),
                    summarize_violations(&st.last_violations)
                ),
                _ => format!(
                    "{} 出口异常：{}",
                    rule.display_name(),
                    summarize_violations(&st.last_violations)
                ),
            };
            alerts.push(ExitGuardBannerAlert {
                rule_id: rule.id.clone(),
                rule_name: rule.display_name().to_string(),
                phase: st.phase,
                severity: severity.to_string(),
                summary,
                violations: st.last_violations.clone(),
                current_node: st.active_node.clone(),
                switched_to: st.switched_to.clone(),
                can_adopt_baseline: current_ip.is_some() && rule.drift_lock != DriftLockMode::Off,
                current_ip,
                current_country,
                circuit_broken: st.circuit_broken,
                circuit_break_degraded: st.circuit_break_degraded,
                paused_until_ms: st.paused_until_ms,
                timestamp_ms: st.last_checked_at_ms.unwrap_or(now_ms),
            });
        }
        alerts
    }

    pub fn status_snapshot(&self, now_ms: u64) -> ExitGuardStatusSnapshot {
        ExitGuardStatusSnapshot {
            enabled: self.config.enabled,
            desktop_notifications: self.config.desktop_notifications,
            global_paused_until_ms: self.global_paused_until_ms.filter(|u| now_ms < *u),
            rules: self.states.values().cloned().collect(),
            banner_alerts: self.banner_alerts(now_ms),
            recent_events: self.recent_events.iter().cloned().collect(),
        }
    }

    /// Builds a desktop notification payload for the settings "测试通知" button (R9).
    pub fn build_test_notification(now_ms: u64) -> ExitGuardNotification {
        ExitGuardNotification {
            kind: ExitGuardEventKind::TestNotification,
            rule_id: None,
            title: "Billow 出口风控守护".to_string(),
            body: "桌面通知通道测试成功，驻留托盘时也可接收出口告警与切备提醒。".to_string(),
            timestamp_ms: now_ms,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_event(
        &self,
        kind: ExitGuardEventKind,
        rule: &ExitGuardRule,
        timestamp_ms: u64,
        node: Option<String>,
        switched_from: Option<String>,
        switched_to: Option<String>,
        violations: Vec<ExitViolation>,
        circuit_broken: bool,
        circuit_break_degraded: bool,
        summary: String,
        emit_notification: bool,
    ) -> ExitGuardEvent {
        let notification = if emit_notification && self.config.desktop_notifications {
            let title = match kind {
                ExitGuardEventKind::CircuitBroken => "Billow 出口风控已熔断",
                ExitGuardEventKind::FailoverSwitched => "Billow 出口风控已自动切备",
                ExitGuardEventKind::Recovered => "Billow 出口风控已恢复",
                _ => "Billow 出口风控告警",
            };
            Some(ExitGuardNotification {
                kind,
                rule_id: Some(rule.id.clone()),
                title: title.to_string(),
                body: summary.clone(),
                timestamp_ms,
            })
        } else {
            None
        };
        ExitGuardEvent {
            kind,
            rule_id: rule.id.clone(),
            rule_name: rule.display_name().to_string(),
            timestamp_ms,
            node,
            switched_from,
            switched_to,
            violations,
            circuit_broken,
            circuit_break_degraded,
            summary,
            notification,
        }
    }

    fn push_event(&mut self, event: ExitGuardEvent) {
        if self.recent_events.len() >= MAX_RECENT_EVENTS {
            self.recent_events.pop_front();
        }
        self.recent_events.push_back(event);
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

pub fn normalize_country_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_uppercase();
    if trimmed.len() == 2 && trimmed.bytes().all(|b| b.is_ascii_uppercase()) {
        return Some(trimmed);
    }
    None
}

fn normalize_country_list(list: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    list.iter()
        .filter_map(|c| normalize_country_code(c))
        .filter(|c| seen.insert(c.clone()))
        .collect()
}

fn summarize_violations(violations: &[ExitViolation]) -> String {
    if violations.is_empty() {
        return "策略未通过".to_string();
    }
    let parts: Vec<String> = violations
        .iter()
        .map(|v| match v {
            ExitViolation::ProbeFailed { detail } => format!("探测失败({detail})"),
            ExitViolation::CountryNotAllowed { actual, allowed } => format!(
                "国家不在白名单(当前={}, 允许={})",
                actual.as_deref().unwrap_or("未知"),
                allowed.join("/")
            ),
            ExitViolation::AiServiceUnavailable {
                service,
                status,
                reason,
            } => match reason {
                Some(r) => format!("{}不可用({status}:{r})", service.as_str()),
                None => format!("{}不可用({status})", service.as_str()),
            },
            ExitViolation::RiskExceeded {
                actual,
                max_allowed,
            } => format!(
                "IP风险超限(当前={}, 上限={})",
                actual.as_str(),
                max_allowed.as_str()
            ),
            ExitViolation::DatacenterRejected { .. } => "拒绝机房IP".to_string(),
            ExitViolation::DriftCountryChanged { expected, actual } => format!(
                "出口国家漂移(基线={expected}, 当前={})",
                actual.as_deref().unwrap_or("未知")
            ),
            ExitViolation::DriftIpChanged { expected, actual } => format!(
                "出口IP漂移(基线={expected}, 当前={})",
                actual.as_deref().unwrap_or("未知")
            ),
        })
        .collect();
    parts.join("；")
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct MockBackend {
        probes: Mutex<HashMap<String, VecDeque<Result<ExitObservation, String>>>>,
        probe_calls: Mutex<Vec<String>>,
        selected: Mutex<BTreeMap<String, String>>,
        members: Mutex<BTreeMap<String, Vec<String>>>,
        fail_select_for: Mutex<BTreeSet<(String, String)>>,
        tripped_breakers: Mutex<Vec<CircuitBreakRequest>>,
        cleared_breakers: Mutex<Vec<String>>,
        closed_groups: Mutex<Vec<(String, String)>>,
        circuit_break_supported: bool,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                probes: Mutex::new(HashMap::new()),
                probe_calls: Mutex::new(Vec::new()),
                selected: Mutex::new(BTreeMap::new()),
                members: Mutex::new(BTreeMap::new()),
                fail_select_for: Mutex::new(BTreeSet::new()),
                tripped_breakers: Mutex::new(Vec::new()),
                cleared_breakers: Mutex::new(Vec::new()),
                closed_groups: Mutex::new(Vec::new()),
                circuit_break_supported: true,
            }
        }

        fn fail_select(&self, group: &str, node: &str) {
            self.fail_select_for
                .lock()
                .unwrap()
                .insert((group.to_string(), node.to_string()));
        }

        fn push_probe(&self, node: &str, res: Result<ExitObservation, String>) {
            self.probes
                .lock()
                .unwrap()
                .entry(node.to_string())
                .or_default()
                .push_back(res);
        }

        fn set_group(&self, group: &str, now: &str, members: &[&str]) {
            self.selected
                .lock()
                .unwrap()
                .insert(group.to_string(), now.to_string());
            self.members.lock().unwrap().insert(
                group.to_string(),
                members.iter().map(|s| (*s).to_string()).collect(),
            );
        }

        fn probe_count(&self) -> usize {
            self.probe_calls.lock().unwrap().len()
        }
    }

    impl ExitGuardBackend for MockBackend {
        fn probe_target(
            &self,
            node: Option<&str>,
            _ai_services: &[AiServiceId],
            _need_ip_details: bool,
            now_ms: u64,
            _cancel: &AtomicBool,
        ) -> Result<ExitObservation, String> {
            let key = node.unwrap_or("__default_exit__").to_string();
            self.probe_calls.lock().unwrap().push(key.clone());
            let mut map = self.probes.lock().unwrap();
            let mut res = map
                .get_mut(&key)
                .and_then(VecDeque::pop_front)
                .unwrap_or_else(|| Err(format!("no_mock_probe_for:{key}")))?;
            if res.observed_at_ms == 0 {
                res.observed_at_ms = now_ms;
            }
            if res.node.is_none() {
                res.node = node.map(str::to_string);
            }
            Ok(res)
        }

        fn select_group_node(&self, group: &str, node: &str) -> Result<(), String> {
            if self
                .fail_select_for
                .lock()
                .unwrap()
                .contains(&(group.to_string(), node.to_string()))
            {
                return Err(format!("Selector update error: rejected {node} on {group}"));
            }
            let members = self.members.lock().unwrap();
            let Some(list) = members.get(group) else {
                return Err(format!("unknown_group:{group}"));
            };
            if !list.iter().any(|m| m == node) {
                return Err(format!(
                    "Selector update error: proxy not exist ({node} not in {group})"
                ));
            }
            drop(members);
            self.selected
                .lock()
                .unwrap()
                .insert(group.to_string(), node.to_string());
            Ok(())
        }

        fn close_stale_group_connections(&self, group: &str, selected: &str) -> Result<usize, String> {
            self.closed_groups
                .lock()
                .unwrap()
                .push((group.to_string(), selected.to_string()));
            Ok(1)
        }

        fn trip_circuit_breaker(&self, req: &CircuitBreakRequest) -> Result<CircuitBreakStatus, String> {
            self.tripped_breakers.lock().unwrap().push(req.clone());
            if !self.circuit_break_supported {
                return Ok(CircuitBreakStatus::unsupported());
            }
            Ok(CircuitBreakStatus {
                supported: true,
                unsupported_reason: None,
                circuit_breaker: Some(crate::nodes::KernelCircuitBreaker {
                    id: req.id.clone().unwrap_or_else(|| "cb".into()),
                    group: req.group.clone(),
                    rule_id: req.rule_id.clone(),
                    inbound_name: req.inbound_name.clone(),
                    reason: req.reason.clone(),
                    created_at_ms: 1,
                }),
                closed_connections: 1,
                removed: 0,
                circuit_breakers: Vec::new(),
            })
        }

        fn clear_circuit_breaker(&self, id: &str) -> Result<CircuitBreakStatus, String> {
            self.cleared_breakers.lock().unwrap().push(id.to_string());
            if !self.circuit_break_supported {
                return Ok(CircuitBreakStatus::unsupported());
            }
            Ok(CircuitBreakStatus {
                supported: true,
                unsupported_reason: None,
                circuit_breaker: None,
                closed_connections: 0,
                removed: 1,
                circuit_breakers: Vec::new(),
            })
        }

        fn resolve_group_now(&self, group: &str) -> Option<String> {
            self.selected.lock().unwrap().get(group).cloned()
        }

        fn resolve_group_members(&self, group: &str) -> Vec<String> {
            self.members
                .lock()
                .unwrap()
                .get(group)
                .cloned()
                .unwrap_or_default()
        }
    }

    fn obs(
        ip: &str,
        cc: &str,
        ip_type: &str,
        risk: IpRiskLevel,
        ai: &[(AiServiceId, &str)],
    ) -> ExitObservation {
        let mut ai_verdicts = BTreeMap::new();
        for (svc, status) in ai {
            ai_verdicts.insert(
                *svc,
                ProbeVerdictView {
                    status: (*status).to_string(),
                    region: Some(cc.to_string()),
                    reason: (*status != "available").then(|| "unsupported_region".into()),
                },
            );
        }
        ExitObservation {
            node: None,
            ip: Some(ip.into()),
            region: Some(cc.into()),
            isp: Some("ISP".into()),
            country_code: Some(cc.into()),
            ip_type: Some(ip_type.into()),
            risk: Some(risk),
            exit_ip_error: None,
            ai_verdicts,
            observed_at_ms: 0,
            from_cache: false,
        }
    }

    fn sample_rule(id: &str, action: ExitGuardAction) -> ExitGuardRule {
        ExitGuardRule {
            id: id.into(),
            name: "AI Guard".into(),
            enabled: true,
            scope: ExitGuardScope::Group { group: "AI".into() },
            allowed_countries: vec!["jp".into()],
            required_ai_services: vec![AiServiceId::Chatgpt, AiServiceId::Claude, AiServiceId::Gemini],
            max_risk: Some(IpRiskLevel::Low),
            reject_datacenter: true,
            drift_lock: DriftLockMode::ExactIp,
            baseline: None,
            pre_check_gate: false,
            action,
            fallback_group: Some("AI-Backup".into()),
            fallback_nodes: vec!["JP-Backup".into()],
            circuit_break_on_failover_exhausted: true,
            interval_secs: Some(60),
            check_on_node_change: true,
        }
    }

    #[test]
    fn default_config_is_disabled_and_never_probes_or_breaks() {
        let cfg = ExitGuardConfig::default();
        assert!(!cfg.enabled, "Exit Guard MUST default to OFF (R1, R9)");
        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: false,
            rules: vec![sample_rule("r1", ExitGuardAction::CircuitBreak)],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "HK-01", &["HK-01", "JP-Backup"]);
        let cancel = AtomicBool::new(false);

        assert!(engine.due_rules(1_000_000).is_empty());
        assert!(engine.on_startup(&backend, 1_000_000, &cancel).is_empty());
        assert!(engine
            .on_node_changed("AI", "HK-01", &backend, 1_000_000, &cancel)
            .is_empty());
        assert!(engine.run_due_checks(&backend, 1_000_000, &cancel).is_empty());
        assert_eq!(
            engine
                .check_rule("r1", &backend, 1_000_000, true, &cancel)
                .unwrap_err(),
            "exit_guard_disabled"
        );
        assert_eq!(backend.probe_count(), 0);
        assert!(backend.tripped_breakers.lock().unwrap().is_empty());
        assert!(engine.banner_alerts(1_000_000).is_empty());
    }

    #[test]
    fn policy_evaluator_checks_country_ai_risk_datacenter_and_drift() {
        let mut rule = sample_rule("r1", ExitGuardAction::AlertOnly);
        rule.baseline = Some(ExitBaseline {
            ip: "1.2.3.4".into(),
            country_code: Some("JP".into()),
            node: Some("JP-01".into()),
            adopted_at_ms: 1000,
        });

        let clean = obs(
            "1.2.3.4",
            "JP",
            "residential",
            IpRiskLevel::Low,
            &[
                (AiServiceId::Chatgpt, "available"),
                (AiServiceId::Claude, "available"),
                (AiServiceId::Gemini, "available"),
            ],
        );
        assert!(evaluate_policy(&rule, &clean, false).passed);

        let bad = obs(
            "9.9.9.9",
            "HK",
            "datacenter",
            IpRiskLevel::High,
            &[
                (AiServiceId::Chatgpt, "unavailable"),
                (AiServiceId::Claude, "available"),
                (AiServiceId::Gemini, "restricted"),
            ],
        );
        let eval = evaluate_policy(&rule, &bad, false);
        assert!(!eval.passed);
        assert!(eval
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::CountryNotAllowed { .. })));
        assert!(eval
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::AiServiceUnavailable { service: AiServiceId::Chatgpt, .. })));
        assert!(eval
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::AiServiceUnavailable { service: AiServiceId::Gemini, .. })));
        assert!(eval
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::RiskExceeded { .. })));
        assert!(eval
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::DatacenterRejected { .. })));
        assert!(eval
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::DriftIpChanged { .. })));

        // Country drift mode detects country change even if IP whitelist is empty.
        rule.allowed_countries.clear();
        rule.drift_lock = DriftLockMode::Country;
        let eval_country = evaluate_policy(&rule, &bad, false);
        assert!(eval_country
            .violations
            .iter()
            .any(|v| matches!(v, ExitViolation::DriftCountryChanged { .. })));
    }

    #[test]
    fn circuit_break_adopt_baseline_and_pause_30m_flow() {
        let mut rule = sample_rule("r1", ExitGuardAction::CircuitBreak);
        rule.allowed_countries = vec!["JP".into(), "US".into()];
        rule.required_ai_services = vec![AiServiceId::Chatgpt];
        rule.drift_lock = DriftLockMode::ExactIp;

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            desktop_notifications: true,
            rules: vec![rule],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "JP-01", &["JP-01"]);
        let cancel = AtomicBool::new(false);

        // 1. First clean pass auto-establishes baseline 1.1.1.1 (JP).
        backend.push_probe(
            "JP-01",
            Ok(obs(
                "1.1.1.1",
                "JP",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Chatgpt, "available")],
            )),
        );
        let first = engine
            .check_rule("r1", &backend, 10_000, true, &cancel)
            .unwrap();
        assert!(first.passed);
        assert_eq!(
            engine.config().rules[0].baseline.as_ref().unwrap().ip,
            "1.1.1.1"
        );

        // 2. IP drifts to 2.2.2.2 (still JP & compliant otherwise) -> trips circuit breaker + alert + notification.
        backend.push_probe(
            "JP-01",
            Ok(obs(
                "2.2.2.2",
                "JP",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Chatgpt, "available")],
            )),
        );
        let drifted = engine
            .check_rule("r1", &backend, 100_000, true, &cancel)
            .unwrap();
        assert!(!drifted.passed);
        assert!(drifted.circuit_broken);
        assert_eq!(drifted.phase, RuleGuardPhase::CircuitBroken);
        assert!(drifted.event.as_ref().unwrap().notification.is_some());
        assert_eq!(backend.tripped_breakers.lock().unwrap().len(), 1);
        let banners = engine.banner_alerts(100_000);
        assert_eq!(banners.len(), 1);
        assert!(banners[0].can_adopt_baseline);

        // 3. One-click adopt current baseline -> updates baseline to 2.2.2.2 & clears circuit breaker.
        let adopted = engine
            .adopt_current_baseline("r1", Some(&backend), 105_000)
            .unwrap();
        assert_eq!(adopted.kind, ExitGuardEventKind::BaselineAdopted);
        assert!(!adopted.circuit_broken);
        assert_eq!(
            engine.config().rules[0].baseline.as_ref().unwrap().ip,
            "2.2.2.2"
        );
        assert_eq!(backend.cleared_breakers.lock().unwrap().len(), 1);
        assert!(engine.banner_alerts(105_000).is_empty());

        // 4. Trip again on bad country, then pause 30 minutes -> breaker cleared & suppressed for 30m.
        backend.push_probe(
            "JP-01",
            Ok(obs(
                "3.3.3.3",
                "HK",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Chatgpt, "unavailable")],
            )),
        );
        let broken_again = engine
            .check_rule("r1", &backend, 200_000, true, &cancel)
            .unwrap();
        assert!(broken_again.circuit_broken);

        let paused = engine
            .pause_rule_30m("r1", Some(&backend), 205_000)
            .unwrap();
        assert_eq!(paused.kind, ExitGuardEventKind::Paused);
        assert!(!paused.circuit_broken);
        assert!(engine.is_rule_paused("r1", 205_000 + 10 * 60 * 1000));
        assert!(!engine.is_rule_paused("r1", 205_000 + DEFAULT_PAUSE_SECS * 1000));
        assert!(engine.due_rules(205_000 + 10 * 60 * 1000).is_empty());
        assert!(engine.banner_alerts(205_000 + 10 * 60 * 1000).is_empty());
    }

    #[test]
    fn auto_failover_switches_zero_restart_and_pre_check_gate_blocks_during_verify() {
        let mut rule = sample_rule("r-auto", ExitGuardAction::AutoFailover);
        rule.pre_check_gate = true;
        rule.required_ai_services = vec![AiServiceId::Claude];
        rule.drift_lock = DriftLockMode::Off;

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            rules: vec![rule],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "US-Bad", &["US-Bad", "JP-Backup", "JP-2"]);
        backend.set_group("AI-Backup", "JP-2", &["JP-2"]);
        let cancel = AtomicBool::new(false);

        // US-Bad fails country & Claude; JP-Backup fails datacenter; JP-2 passes all.
        backend.push_probe(
            "US-Bad",
            Ok(obs(
                "4.4.4.4",
                "US",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Claude, "unavailable")],
            )),
        );
        backend.push_probe(
            "JP-Backup",
            Ok(obs(
                "5.5.5.5",
                "JP",
                "datacenter",
                IpRiskLevel::Low,
                &[(AiServiceId::Claude, "available")],
            )),
        );
        backend.push_probe(
            "JP-2",
            Ok(obs(
                "6.6.6.6",
                "JP",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Claude, "available")],
            )),
        );

        let events = engine.on_node_changed("AI", "US-Bad", &backend, 50_000, &cancel);
        // Pre-check gate engaged first, then auto-failover switched to JP-2 & released breaker.
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, ExitGuardEventKind::PreCheckBlocked);
        assert_eq!(events[1].kind, ExitGuardEventKind::FailoverSwitched);
        assert_eq!(events[1].switched_to.as_deref(), Some("JP-2"));
        assert!(!events[1].circuit_broken);
        assert_eq!(backend.resolve_group_now("AI").as_deref(), Some("JP-2"));
        assert_eq!(backend.tripped_breakers.lock().unwrap().len(), 1);
        assert_eq!(backend.cleared_breakers.lock().unwrap().len(), 1);
        assert_eq!(backend.closed_groups.lock().unwrap().len(), 1);
    }

    #[test]
    fn cache_ttl_and_exponential_backoff_prevent_probe_storms() {
        let mut rule = sample_rule("r-cache", ExitGuardAction::AlertOnly);
        rule.required_ai_services = vec![AiServiceId::Chatgpt];
        rule.drift_lock = DriftLockMode::Off;
        rule.interval_secs = Some(30);

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            cache_ttl_secs: 60,
            backoff_base_secs: 30,
            backoff_max_secs: 120,
            rules: vec![rule],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "JP-01", &["JP-01"]);
        let cancel = AtomicBool::new(false);

        backend.push_probe(
            "JP-01",
            Ok(obs(
                "1.1.1.1",
                "JP",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Chatgpt, "available")],
            )),
        );

        let first = engine
            .check_rule("r-cache", &backend, 10_000, false, &cancel)
            .unwrap();
        assert!(!first.from_cache);
        assert_eq!(backend.probe_count(), 1);

        // Within 60s cache TTL, a non-forced check hits cache with zero extra probe calls.
        let second = engine
            .check_rule("r-cache", &backend, 45_000, false, &cancel)
            .unwrap();
        assert!(second.from_cache);
        assert_eq!(backend.probe_count(), 1);

        // Simulate two consecutive transport failures -> exponential backoff 30s then 60s.
        backend.push_probe(
            "JP-01",
            Ok(ExitObservation {
                exit_ip_error: Some("timeout".into()),
                ..Default::default()
            }),
        );
        backend.push_probe(
            "JP-01",
            Ok(ExitObservation {
                exit_ip_error: Some("timeout".into()),
                ..Default::default()
            }),
        );

        let fail1 = engine
            .check_rule("r-cache", &backend, 100_000, true, &cancel)
            .unwrap();
        assert!(!fail1.passed);
        assert_eq!(engine.states["r-cache"].consecutive_failures, 1);
        assert_eq!(engine.states["r-cache"].backoff_until_ms, Some(130_000));
        assert!(engine.due_rules(129_999).is_empty());

        let fail2 = engine
            .check_rule("r-cache", &backend, 130_000, true, &cancel)
            .unwrap();
        assert!(!fail2.passed);
        assert_eq!(engine.states["r-cache"].consecutive_failures, 2);
        assert_eq!(engine.states["r-cache"].backoff_until_ms, Some(190_000));
    }

    #[test]
    fn mihomo_unsupported_circuit_break_degrades_gracefully_and_persistence_roundtrips() {
        let mut rule = sample_rule("r-mihomo", ExitGuardAction::CircuitBreak);
        rule.required_ai_services = vec![];
        rule.drift_lock = DriftLockMode::Off;

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            rules: vec![rule],
            ..Default::default()
        });
        let mut backend = MockBackend::new();
        backend.circuit_break_supported = false;
        backend.set_group("AI", "HK-01", &["HK-01"]);
        backend.push_probe(
            "HK-01",
            Ok(obs("8.8.8.8", "HK", "residential", IpRiskLevel::Low, &[])),
        );
        let cancel = AtomicBool::new(false);

        let outcome = engine
            .check_rule("r-mihomo", &backend, 10_000, true, &cancel)
            .unwrap();
        assert!(!outcome.passed);
        assert!(!outcome.circuit_broken);
        assert!(outcome.circuit_break_degraded);
        assert_eq!(outcome.phase, RuleGuardPhase::Alerting);
        let alert = &engine.banner_alerts(10_000)[0];
        assert!(alert.circuit_break_degraded);

        // Config disk persistence & backup value roundtrip.
        let dir = std::env::temp_dir().join(format!(
            "billow-exit-guard-test-{}",
            std::process::id()
        ));
        let path = dir.join("exit_guard.json");
        save_config(&path, engine.config()).unwrap();
        let loaded = load_config(&path);
        assert_eq!(loaded, *engine.config());
        let backup_val = loaded.to_backup_value();
        assert_eq!(ExitGuardConfig::from_backup_value(backup_val.as_ref()), loaded);
        let _ = fs::remove_dir_all(&dir);

        // Test notification helper.
        let test_notif = ExitGuardEngine::build_test_notification(1234);
        assert_eq!(test_notif.kind, ExitGuardEventKind::TestNotification);
        assert!(!test_notif.body.is_empty());
    }

    #[test]
    fn startup_pre_check_gate_app_rule_scope_periodic_schedule_and_disable_cleanup() {
        let app_rule = ExitGuardRule {
            id: "app-cursor".into(),
            name: "Cursor Guard".into(),
            enabled: true,
            scope: ExitGuardScope::AppRule {
                rule_id: "rule-cursor".into(),
                group: Some("AI".into()),
                inbound_name: None,
            },
            allowed_countries: vec!["JP".into()],
            required_ai_services: vec![AiServiceId::Gemini],
            max_risk: Some(IpRiskLevel::Medium),
            reject_datacenter: false,
            drift_lock: DriftLockMode::Country,
            baseline: None,
            pre_check_gate: true,
            action: ExitGuardAction::CircuitBreak,
            fallback_group: None,
            fallback_nodes: Vec::new(),
            circuit_break_on_failover_exhausted: true,
            interval_secs: Some(60),
            check_on_node_change: true,
        };

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            rules: vec![app_rule],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "JP-01", &["JP-01"]);
        let cancel = AtomicBool::new(false);

        // 1. Startup pre-check blocks then clears when JP-01 passes.
        backend.push_probe(
            "JP-01",
            Ok(obs(
                "10.0.0.1",
                "JP",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Gemini, "available")],
            )),
        );
        let startup_events = engine.on_startup(&backend, 10_000, &cancel);
        assert_eq!(startup_events.len(), 2);
        assert_eq!(startup_events[0].kind, ExitGuardEventKind::PreCheckBlocked);
        assert_eq!(startup_events[1].kind, ExitGuardEventKind::Recovered);
        assert_eq!(backend.tripped_breakers.lock().unwrap().len(), 1);
        assert_eq!(
            backend.tripped_breakers.lock().unwrap()[0].rule_id.as_deref(),
            Some("rule-cursor")
        );
        assert_eq!(backend.cleared_breakers.lock().unwrap().len(), 1);

        // 2. Periodic tick before 60s interval does nothing; at 70_000ms it runs and trips on US drift.
        assert!(engine.run_due_checks(&backend, 50_000, &cancel).is_empty());
        backend.push_probe(
            "JP-01",
            Ok(obs(
                "10.0.0.2",
                "US",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Gemini, "available")],
            )),
        );
        let periodic = engine.run_due_checks(&backend, 70_000, &cancel);
        assert_eq!(periodic.len(), 1);
        assert_eq!(periodic[0].kind, ExitGuardEventKind::CircuitBroken);
        assert!(periodic[0].circuit_broken);

        // 3. Disabling Exit Guard globally immediately clears active circuit breakers.
        let mut disabled_cfg = engine.config().clone();
        disabled_cfg.enabled = false;
        engine.update_config(disabled_cfg, Some(&backend));
        assert_eq!(backend.cleared_breakers.lock().unwrap().len(), 2);
        assert!(engine.banner_alerts(75_000).is_empty());
    }

    #[test]
    fn controller_backend_refuses_node_probe_without_probe_slots_instead_of_mixed_port() {
        use std::io::{ErrorKind, Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mixed_port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let accepted_clone = accepted.clone();
        let stop_clone = stop.clone();

        let srv = std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        accepted_clone.fetch_add(1, Ordering::SeqCst);
                        let mut buf = [0u8; 512];
                        let _ = stream.read(&mut buf);
                        let _ = stream.write_all(
                            b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let pool = ProbeSlotPool::new();
        let endpoint = ControllerEndpoint {
            host: "127.0.0.1".into(),
            port: 1,
            secret: String::new(),
        };
        let mut backend =
            ControllerExitGuardBackend::new(endpoint.clone(), &pool, Vec::new(), Some(mixed_port));
        backend.exit_timeout = Duration::from_millis(300);
        let cancel = AtomicBool::new(false);

        // Requesting a concrete node with empty probe_slots MUST fail with no_probe_slots
        // and MUST NOT touch fallback_mixed_port.
        let err = backend
            .probe_target(Some("HK-01"), &[AiServiceId::Chatgpt], false, 10_000, &cancel)
            .unwrap_err();
        assert_eq!(err, "no_probe_slots");
        assert_eq!(accepted.load(Ordering::SeqCst), 0);

        // Requesting default exit (node == None) without fallback_mixed_port fails cleanly.
        let no_port_backend =
            ControllerExitGuardBackend::new(endpoint, &pool, Vec::new(), None);
        assert_eq!(
            no_port_backend
                .probe_target(None, &[], false, 10_000, &cancel)
                .unwrap_err(),
            "no_fallback_mixed_port"
        );

        // Requesting default exit (node == None) WITH fallback_mixed_port uses mixed_port
        // and does not attribute a fake node name.
        let default_obs = backend
            .probe_target(None, &[], false, 10_000, &cancel)
            .unwrap();
        assert!(default_obs.node.is_none());
        assert!(accepted.load(Ordering::SeqCst) >= 1);

        stop.store(true, Ordering::Relaxed);
        let _ = srv.join();
    }

    #[test]
    fn probe_backend_errors_update_backoff_last_error_and_exit_pre_check_blocking() {
        // 1. Periodic run_due_checks: Err("no_probe_slots") must schedule backoff/next_due,
        // record last_error, emit an event, and NOT cause a retry storm.
        let mut periodic_rule = sample_rule("r-err", ExitGuardAction::AlertOnly);
        periodic_rule.interval_secs = Some(30);
        periodic_rule.drift_lock = DriftLockMode::Off;

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            backoff_base_secs: 30,
            backoff_max_secs: 120,
            rules: vec![periodic_rule],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "HK-01", &["HK-01"]);
        backend.push_probe("HK-01", Err("no_probe_slots".into()));
        backend.push_probe("HK-01", Err("no_probe_slots".into()));
        let cancel = AtomicBool::new(false);

        let ev1 = engine.run_due_checks(&backend, 10_000, &cancel);
        assert_eq!(ev1.len(), 1);
        assert_eq!(ev1[0].kind, ExitGuardEventKind::ViolationDetected);
        let st1 = &engine.states["r-err"];
        assert_eq!(st1.consecutive_failures, 1);
        assert_eq!(st1.backoff_until_ms, Some(40_000));
        assert_eq!(st1.next_due_at_ms, 40_000);
        assert_eq!(st1.last_error.as_deref(), Some("no_probe_slots"));
        assert_eq!(backend.probe_count(), 1);

        // Immediately calling due_rules / run_due_checks again must NOT re-probe.
        assert!(engine.due_rules(10_001).is_empty());
        assert!(engine.run_due_checks(&backend, 39_999, &cancel).is_empty());
        assert_eq!(backend.probe_count(), 1);

        // At 40_000ms the second error doubles backoff to 60s (100_000ms).
        let ev2 = engine.run_due_checks(&backend, 40_000, &cancel);
        assert_eq!(ev2.len(), 1);
        assert_eq!(engine.states["r-err"].consecutive_failures, 2);
        assert_eq!(engine.states["r-err"].backoff_until_ms, Some(100_000));
        assert!(engine.due_rules(99_999).is_empty());
        assert_eq!(backend.probe_count(), 2);

        // 2. Startup / node-change with pre_check_gate must exit PreCheckBlocking and record last_error.
        let mut pre_alert = sample_rule("r-pre-alert", ExitGuardAction::AlertOnly);
        pre_alert.pre_check_gate = true;
        pre_alert.drift_lock = DriftLockMode::Off;
        let mut pre_break = sample_rule("r-pre-break", ExitGuardAction::CircuitBreak);
        pre_break.pre_check_gate = true;
        pre_break.drift_lock = DriftLockMode::Off;

        let mut engine2 = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            backoff_base_secs: 30,
            rules: vec![pre_alert, pre_break],
            ..Default::default()
        });
        let backend2 = MockBackend::new();
        backend2.set_group("AI", "HK-01", &["HK-01"]);
        backend2.push_probe("HK-01", Err("no_probe_slots".into()));
        backend2.push_probe("HK-01", Err("put_selection_failed".into()));

        let startup_ev = engine2.on_startup(&backend2, 50_000, &cancel);
        assert_eq!(startup_ev.len(), 4);
        assert_eq!(engine2.states["r-pre-alert"].phase, RuleGuardPhase::Alerting);
        assert!(!engine2.states["r-pre-alert"].circuit_broken);
        assert_eq!(
            engine2.states["r-pre-alert"].last_error.as_deref(),
            Some("no_probe_slots")
        );
        assert_eq!(engine2.states["r-pre-alert"].consecutive_failures, 1);
        assert_eq!(engine2.states["r-pre-alert"].backoff_until_ms, Some(80_000));

        assert_eq!(
            engine2.states["r-pre-break"].phase,
            RuleGuardPhase::CircuitBroken
        );
        assert!(engine2.states["r-pre-break"].circuit_broken);
        assert_eq!(
            engine2.states["r-pre-break"].last_error.as_deref(),
            Some("put_selection_failed")
        );
        assert_eq!(engine2.states["r-pre-break"].consecutive_failures, 1);
        assert_eq!(engine2.states["r-pre-break"].backoff_until_ms, Some(80_000));

        // 3. Cancellation must propagate Err(REASON_CANCELLED) without advancing backoff.
        backend2.push_probe("HK-01", Err(probe::REASON_CANCELLED.into()));
        let cancel_err = engine2
            .check_rule("r-pre-alert", &backend2, 90_000, true, &cancel)
            .unwrap_err();
        assert_eq!(cancel_err, probe::REASON_CANCELLED);
        assert_eq!(engine2.states["r-pre-alert"].consecutive_failures, 1);
    }

    #[test]
    fn update_config_clears_old_breaker_and_resets_state_when_rule_scope_changes() {
        let mut rule = sample_rule("r1", ExitGuardAction::CircuitBreak);
        rule.required_ai_services = vec![];
        rule.drift_lock = DriftLockMode::Off;

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            rules: vec![rule.clone()],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "HK-01", &["HK-01"]);
        backend.push_probe(
            "HK-01",
            Ok(obs("9.9.9.9", "HK", "residential", IpRiskLevel::Low, &[])),
        );
        let cancel = AtomicBool::new(false);

        let tripped = engine
            .check_rule("r1", &backend, 10_000, true, &cancel)
            .unwrap();
        assert!(tripped.circuit_broken);
        assert_eq!(backend.tripped_breakers.lock().unwrap()[0].id.as_deref(), Some("group:AI"));

        // Edit rule r1 keeping id="r1" and enabled=true, but changing scope to Group("Coding").
        let mut updated_cfg = engine.config().clone();
        updated_cfg.rules[0].scope = ExitGuardScope::Group {
            group: "Coding".into(),
        };
        engine.update_config(updated_cfg, Some(&backend));

        assert_eq!(
            backend.cleared_breakers.lock().unwrap().as_slice(),
            &["group:AI".to_string()]
        );
        let st = &engine.states["r1"];
        assert!(!st.circuit_broken);
        assert_eq!(st.phase, RuleGuardPhase::Idle);
        assert!(st.last_violations.is_empty());
        assert!(st.active_node.is_none());
        assert_eq!(st.next_due_at_ms, 0);

        // AppRule scope field change (rule_id / inbound_name) must also clear old breaker.
        let mut app_cfg = engine.config().clone();
        app_cfg.rules[0].scope = ExitGuardScope::AppRule {
            rule_id: "app-a".into(),
            group: Some("AI".into()),
            inbound_name: None,
        };
        engine.update_config(app_cfg, Some(&backend));
        backend.push_probe(
            "HK-01",
            Ok(obs("9.9.9.9", "HK", "residential", IpRiskLevel::Low, &[])),
        );
        let tripped_app = engine
            .check_rule("r1", &backend, 20_000, true, &cancel)
            .unwrap();
        assert!(tripped_app.circuit_broken);

        let mut app_cfg2 = engine.config().clone();
        app_cfg2.rules[0].scope = ExitGuardScope::AppRule {
            rule_id: "app-b".into(),
            group: Some("AI".into()),
            inbound_name: Some("dev-port".into()),
        };
        engine.update_config(app_cfg2, Some(&backend));
        assert_eq!(
            backend.cleared_breakers.lock().unwrap().as_slice(),
            &["group:AI".to_string(), "group:AI|rule:app-a".to_string()]
        );
        assert!(!engine.states["r1"].circuit_broken);
    }

    #[test]
    fn auto_failover_supports_nested_fallback_group_and_skips_ineligible_or_failing_candidates() {
        let cancel = AtomicBool::new(false);

        // 1. Nested fallback_group: AI -> [HK-01, AI-Backup], AI-Backup -> [JP-01, JP-02].
        let mut nested_rule = sample_rule("r-nested", ExitGuardAction::AutoFailover);
        nested_rule.required_ai_services = vec![AiServiceId::Claude];
        nested_rule.drift_lock = DriftLockMode::Off;
        nested_rule.fallback_nodes = Vec::new();
        nested_rule.fallback_group = Some("AI-Backup".into());

        let mut engine = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            rules: vec![nested_rule],
            ..Default::default()
        });
        let backend = MockBackend::new();
        backend.set_group("AI", "HK-01", &["HK-01", "AI-Backup"]);
        backend.set_group("AI-Backup", "JP-02", &["JP-01", "JP-02"]);

        backend.push_probe(
            "HK-01",
            Ok(obs(
                "1.1.1.1",
                "HK",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Claude, "unavailable")],
            )),
        );
        backend.push_probe(
            "JP-01",
            Ok(obs(
                "2.2.2.2",
                "JP",
                "residential",
                IpRiskLevel::Low,
                &[(AiServiceId::Claude, "available")],
            )),
        );

        let events = engine.on_node_changed("AI", "HK-01", &backend, 10_000, &cancel);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, ExitGuardEventKind::FailoverSwitched);
        assert_eq!(events[0].switched_to.as_deref(), Some("JP-01"));
        assert_eq!(backend.resolve_group_now("AI").as_deref(), Some("AI-Backup"));
        assert_eq!(
            backend.resolve_group_now("AI-Backup").as_deref(),
            Some("JP-01")
        );
        let closed = backend.closed_groups.lock().unwrap();
        assert!(closed.contains(&("AI-Backup".into(), "JP-01".into())));
        assert!(closed.contains(&("AI".into(), "AI-Backup".into())));

        // 2. Stale fallback_nodes not in AI are skipped without probing; runtime select error
        // on one candidate continues to the next valid candidate instead of aborting.
        let mut fallback_rule = sample_rule("r-stale", ExitGuardAction::AutoFailover);
        fallback_rule.required_ai_services = vec![];
        fallback_rule.drift_lock = DriftLockMode::Off;
        fallback_rule.fallback_group = None;
        fallback_rule.fallback_nodes = vec![
            "Removed-Node".into(),
            "JP-Select-Fail".into(),
            "JP-Good".into(),
        ];

        let mut engine2 = ExitGuardEngine::new(ExitGuardConfig {
            enabled: true,
            rules: vec![fallback_rule],
            ..Default::default()
        });
        let backend2 = MockBackend::new();
        backend2.set_group("AI", "HK-01", &["HK-01", "JP-Select-Fail", "JP-Good"]);
        backend2.fail_select("AI", "JP-Select-Fail");

        backend2.push_probe(
            "HK-01",
            Ok(obs("3.3.3.3", "HK", "residential", IpRiskLevel::Low, &[])),
        );
        backend2.push_probe(
            "JP-Select-Fail",
            Ok(obs("4.4.4.4", "JP", "residential", IpRiskLevel::Low, &[])),
        );
        backend2.push_probe(
            "JP-Good",
            Ok(obs("5.5.5.5", "JP", "residential", IpRiskLevel::Low, &[])),
        );

        let outcome = engine2
            .check_rule("r-stale", &backend2, 20_000, true, &cancel)
            .unwrap();
        assert!(outcome.passed);
        assert_eq!(outcome.phase, RuleGuardPhase::FailoverSwitched);
        assert_eq!(outcome.switched_to.as_deref(), Some("JP-Good"));
        assert_eq!(backend2.resolve_group_now("AI").as_deref(), Some("JP-Good"));
        // Removed-Node must never have been probed.
        assert!(!backend2
            .probe_calls
            .lock()
            .unwrap()
            .iter()
            .any(|n| n == "Removed-Node"));
    }
}
