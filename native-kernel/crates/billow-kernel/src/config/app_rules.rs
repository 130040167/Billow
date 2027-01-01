//! Native `x-billow-app-rules` configuration parser and validator (R2, R3, R8).
//!
//! Supports per-application routing (`Proxy` / `Direct` / `Block`), Windows MSIX
//! `PackageFamilyName`, shared-runtime command-line wildcards and CWD prefix
//! filters (AND/OR, rejecting `..` traversal), up to 16 priority-ordered
//! split-lane exceptions (derived child process names, custom domains, 4 built-in
//! presets), per-rule Tailscale bypass, up to 32 global private LAN/NAS bypass
//! entries (excluding default gateways and never permitting ports 53/853),
//! cross-subscription static proxies, and default app policy with automatic
//! system exemptions.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Deserialize;
use serde_yaml::Value;

use super::ipnet_like::IpNet;
use super::{parse_unsigned_ranges, Action, ConfigError, PortRange, RuleContext};

/// Hard cap on split-lane exceptions per application rule (R3).
pub const MAX_SPLIT_LANES_PER_RULE: usize = 16;
/// Hard cap on global private LAN/NAS direct bypass entries (R3).
pub const MAX_LAN_BYPASS_ENTRIES: usize = 32;

/// Default policy for processes not matching any explicit application rule (R2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefaultAppPolicy {
    #[default]
    Direct,
    Proxy,
    Block,
}

/// Primary action of an application rule (R3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppRuleAction {
    Proxy,
    Direct,
    Block,
}

/// Boolean combinator for shared-runtime `cmdline` + `cwd` filters (R3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeFilterLogic {
    #[default]
    And,
    Or,
}

/// The 4 built-in high-bandwidth split-lane presets (R3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplitLanePreset {
    DevPackageManagers,
    GithubReleases,
    AiModelRepos,
    IdeExtensions,
}

impl SplitLanePreset {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dev_package_managers" | "dev-package-managers" | "package_managers" | "package-managers" => {
                Some(Self::DevPackageManagers)
            }
            "github_releases" | "github-releases" | "github_large_files" | "github-large-files" => {
                Some(Self::GithubReleases)
            }
            "ai_model_repos" | "ai-model-repos" | "ai_models" | "ai-models" | "model_repos" => {
                Some(Self::AiModelRepos)
            }
            "ide_extensions" | "ide-extensions" | "ide_marketplace" | "ide-marketplace" => {
                Some(Self::IdeExtensions)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::DevPackageManagers => "dev_package_managers",
            Self::GithubReleases => "github_releases",
            Self::AiModelRepos => "ai_model_repos",
            Self::IdeExtensions => "ide_extensions",
        }
    }

    /// Previewable domain patterns belonging to each built-in preset.
    pub fn domains(self) -> &'static [&'static str] {
        match self {
            Self::DevPackageManagers => &[
                "registry.npmjs.org",
                "+.npmjs.org",
                "registry.yarnpkg.com",
                "pypi.org",
                "files.pythonhosted.org",
                "crates.io",
                "static.crates.io",
                "index.crates.io",
                "proxy.golang.org",
                "sum.golang.org",
                "rubygems.org",
                "repo1.maven.org",
                "repo.maven.apache.org",
                "services.gradle.org",
                "api.nuget.org",
                "globalcdn.nuget.org",
                "packagist.org",
                "repo.packagist.org",
                "pub.dev",
                "storage.googleapis.com",
                "formulae.brew.sh",
                "conda.anaconda.org",
            ],
            Self::GithubReleases => &[
                "objects.githubusercontent.com",
                "release-assets.githubusercontent.com",
                "github-releases.githubusercontent.com",
                "codeload.github.com",
                "uploads.github.com",
                "raw.githubusercontent.com",
                "media.githubusercontent.com",
                "lfs.github.com",
                "pkg.github.com",
                "ghcr.io",
            ],
            Self::AiModelRepos => &[
                "huggingface.co",
                "+.huggingface.co",
                "hf.co",
                "+.hf.co",
                "cdn-lfs.huggingface.co",
                "cdn-lfs-us-1.huggingface.co",
                "ollama.com",
                "registry.ollama.ai",
                "civitai.com",
                "+.civitai.com",
                "modelscope.cn",
                "+.modelscope.cn",
            ],
            Self::IdeExtensions => &[
                "marketplace.visualstudio.com",
                "+.vsassets.io",
                "update.code.visualstudio.com",
                "vscode.download.prss.microsoft.com",
                "az764295.vo.msecnd.net",
                "open-vsx.org",
                "+.open-vsx.org",
                "plugins.jetbrains.com",
                "download.jetbrains.com",
                "download-cdn.jetbrains.com",
                "downloads.cursor.sh",
                "+.cursor.sh",
            ],
        }
    }
}

/// Target action of a split-lane exception (R3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitLaneAction {
    Direct,
    DefaultRules,
    Block,
    Target {
        name: String,
        resolved: Option<Action>,
        target_missing: bool,
    },
}

/// One priority-ordered split-lane exception under a proxied app rule (R3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitLaneConfig {
    pub id: String,
    pub name: Option<String>,
    pub enabled: bool,
    pub priority: i32,
    pub child_processes: Vec<String>,
    pub domains: Vec<String>,
    pub presets: Vec<SplitLanePreset>,
    pub action: SplitLaneAction,
    pub allow_quic: Option<bool>,
}

/// One entry in the global private LAN / NAS direct bypass whitelist (max 32).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanBypassEntry {
    pub net: IpNet,
    /// Empty means all non-DNS ports (ports 53/853 are always excluded at runtime).
    pub ports: Vec<PortRange>,
}

/// One per-application routing rule in `x-billow-app-rules`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRuleConfig {
    pub id: String,
    pub name: Option<String>,
    pub enabled: bool,
    pub action: AppRuleAction,
    pub target: Option<String>,
    /// `None` for `Proxy` means delegate to default Clash rule splitting.
    pub resolved_action: Option<Action>,
    pub target_missing: bool,
    pub fail_closed: bool,
    pub kill_switch: bool,
    pub process_names: Vec<String>,
    pub process_paths: Vec<String>,
    pub dir_prefixes: Vec<String>,
    pub msix_package_families: Vec<String>,
    pub cmdline_patterns: Vec<String>,
    pub cwd_prefixes: Vec<String>,
    pub filter_logic: RuntimeFilterLogic,
    pub inherit_children: bool,
    pub allow_quic: Option<bool>,
    pub bypass_tailscale: bool,
    pub bypass_lan_whitelist: bool,
    pub split_lanes: Vec<SplitLaneConfig>,
}

impl AppRuleConfig {
    /// True when this rule carries shared-runtime `cmdline` or `cwd` filters.
    pub fn has_runtime_filters(&self) -> bool {
        !self.cmdline_patterns.is_empty() || !self.cwd_prefixes.is_empty()
    }
}

/// Parsed `x-billow-app-rules` block attached to [`crate::config::Config`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRulesConfig {
    pub enabled: bool,
    pub default_policy: DefaultAppPolicy,
    pub default_target: Option<String>,
    pub default_target_action: Option<Action>,
    pub default_target_missing: bool,
    pub drop_quic_by_default: bool,
    pub lan_bypass_whitelist: Vec<LanBypassEntry>,
    pub default_gateways: Vec<IpAddr>,
    pub extra_system_exempt_processes: Vec<String>,
    pub extra_system_exempt_paths: Vec<String>,
    pub rules: Vec<AppRuleConfig>,
}

impl Default for AppRulesConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_policy: DefaultAppPolicy::Direct,
            default_target: None,
            default_target_action: None,
            default_target_missing: false,
            drop_quic_by_default: false,
            lan_bypass_whitelist: Vec::new(),
            default_gateways: Vec::new(),
            extra_system_exempt_processes: Vec::new(),
            extra_system_exempt_paths: Vec::new(),
            rules: Vec::new(),
        }
    }
}

impl AppRulesConfig {
    pub fn is_active(&self) -> bool {
        self.enabled
    }

    pub fn drop_quic_by_default(&self) -> bool {
        self.enabled && self.drop_quic_by_default
    }
}

// ---------------------------------------------------------------------------
// Raw deserialization structs (accepting both kebab-case and snake_case)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RawAppRules {
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default, rename = "default-policy", alias = "default_policy")]
    default_policy: DefaultAppPolicy,
    #[serde(default, rename = "default-target", alias = "default_target")]
    default_target: Option<String>,
    #[serde(default = "default_true", rename = "drop-quic-by-default", alias = "drop_quic_by_default")]
    drop_quic_by_default: bool,
    #[serde(
        default,
        rename = "lan-bypass-whitelist",
        alias = "lan_bypass_whitelist",
        alias = "global-lan-whitelist",
        alias = "global_lan_whitelist"
    )]
    lan_bypass_whitelist: Vec<RawLanBypassEntry>,
    #[serde(default, rename = "default-gateways", alias = "default_gateways")]
    default_gateways: Vec<String>,
    #[serde(
        default,
        rename = "extra-system-exempt-processes",
        alias = "extra_system_exempt_processes"
    )]
    extra_system_exempt_processes: Vec<String>,
    #[serde(
        default,
        rename = "extra-system-exempt-paths",
        alias = "extra_system_exempt_paths"
    )]
    extra_system_exempt_paths: Vec<String>,
    #[serde(default)]
    rules: Vec<RawAppRule>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawLanBypassEntry {
    Shorthand(String),
    Object {
        #[serde(alias = "ip", alias = "address", alias = "prefix")]
        cidr: String,
        #[serde(default, alias = "port")]
        ports: Option<RawPortSpec>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawPortSpec {
    Single(u16),
    Range(String),
    List(Vec<RawPortItem>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawPortItem {
    Single(u16),
    Range(String),
}

#[derive(Deserialize)]
struct RawAppRule {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_true")]
    enabled: bool,
    action: AppRuleAction,
    #[serde(default)]
    target: Option<String>,
    #[serde(default, rename = "fail-closed", alias = "fail_closed")]
    fail_closed: bool,
    #[serde(default, rename = "kill-switch", alias = "kill_switch")]
    kill_switch: bool,
    #[serde(default, rename = "process-names", alias = "process_names")]
    process_names: Vec<String>,
    #[serde(default, rename = "process-name", alias = "process_name")]
    process_name: Option<String>,
    #[serde(default, rename = "process-paths", alias = "process_paths")]
    process_paths: Vec<String>,
    #[serde(default, rename = "process-path", alias = "process_path")]
    process_path: Option<String>,
    #[serde(default, rename = "dir-prefixes", alias = "dir_prefixes", alias = "path-prefixes", alias = "path_prefixes")]
    dir_prefixes: Vec<String>,
    #[serde(default, rename = "dir-prefix", alias = "dir_prefix")]
    dir_prefix: Option<String>,
    #[serde(
        default,
        rename = "msix-package-families",
        alias = "msix_package_families",
        alias = "package-families",
        alias = "package_families"
    )]
    msix_package_families: Vec<String>,
    #[serde(
        default,
        rename = "msix-package-family",
        alias = "msix_package_family",
        alias = "package-family",
        alias = "package_family"
    )]
    msix_package_family: Option<String>,
    #[serde(default, rename = "cmdline-patterns", alias = "cmdline_patterns")]
    cmdline_patterns: Vec<String>,
    #[serde(default, rename = "cmdline", alias = "cmdline-pattern", alias = "cmdline_pattern")]
    cmdline: Option<String>,
    #[serde(default, rename = "cwd-prefixes", alias = "cwd_prefixes")]
    cwd_prefixes: Vec<String>,
    #[serde(default, rename = "cwd", alias = "cwd-prefix", alias = "cwd_prefix")]
    cwd: Option<String>,
    #[serde(
        default,
        rename = "filter-logic",
        alias = "filter_logic",
        alias = "runtime-filter-mode",
        alias = "runtime_filter_mode",
        alias = "match-logic",
        alias = "match_logic"
    )]
    filter_logic: RuntimeFilterLogic,
    #[serde(default = "default_true", rename = "inherit-children", alias = "inherit_children")]
    inherit_children: bool,
    #[serde(default, rename = "allow-quic", alias = "allow_quic")]
    allow_quic: Option<bool>,
    #[serde(default, rename = "bypass-tailscale", alias = "bypass_tailscale")]
    bypass_tailscale: bool,
    #[serde(
        default,
        rename = "bypass-lan-whitelist",
        alias = "bypass_lan_whitelist",
        alias = "bypass-lan",
        alias = "bypass_lan"
    )]
    bypass_lan_whitelist: bool,
    #[serde(default, rename = "split-lanes", alias = "split_lanes", alias = "lanes")]
    split_lanes: Vec<RawSplitLane>,
}

#[derive(Deserialize)]
struct RawSplitLane {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default, rename = "child-processes", alias = "child_processes")]
    child_processes: Vec<String>,
    #[serde(default, rename = "child-process", alias = "child_process")]
    child_process: Option<String>,
    #[serde(default, alias = "domain-patterns", alias = "domain_patterns")]
    domains: Vec<String>,
    #[serde(default)]
    presets: Vec<String>,
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default, rename = "allow-quic", alias = "allow_quic")]
    allow_quic: Option<bool>,
}

fn default_true() -> bool {
    true
}

/// Extract optional `static-proxies` / `static_proxies` from `x-billow-app-rules`
/// so cross-subscription static nodes can be parsed into `Config.proxies` before
/// `RuleContext` is constructed.
pub(super) fn extract_static_proxies(value: Option<&Value>) -> Option<&Value> {
    let mapping = value?.as_mapping()?;
    mapping
        .get(Value::String("static-proxies".into()))
        .or_else(|| mapping.get(Value::String("static_proxies".into())))
        .filter(|v| !v.is_null())
}

/// Parse and validate `x-billow-app-rules`.
pub(super) fn parse(
    value: Option<&Value>,
    path: &str,
    context: &RuleContext<'_>,
    warnings: &mut Vec<String>,
) -> Result<AppRulesConfig, ConfigError> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(AppRulesConfig::default());
    };
    let raw: RawAppRules = serde_yaml::from_value(value.clone()).map_err(|error| {
        ConfigError::InvalidValue(format!("{path}: x-billow-app-rules: {error}"))
    })?;

    if raw.lan_bypass_whitelist.len() > MAX_LAN_BYPASS_ENTRIES {
        return Err(ConfigError::InvalidValue(format!(
            "{path}: x-billow-app-rules.lan-bypass-whitelist exceeds maximum of {MAX_LAN_BYPASS_ENTRIES} entries"
        )));
    }
    let mut lan_bypass_whitelist = Vec::with_capacity(raw.lan_bypass_whitelist.len());
    for (idx, item) in raw.lan_bypass_whitelist.into_iter().enumerate() {
        let loc = format!("{path}: x-billow-app-rules.lan-bypass-whitelist[{idx}]");
        lan_bypass_whitelist.push(parse_lan_entry(item, &loc)?);
    }

    let mut default_gateways = Vec::with_capacity(raw.default_gateways.len());
    for (idx, gw) in raw.default_gateways.into_iter().enumerate() {
        let trimmed = gw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ip = trimmed.parse::<IpAddr>().map_err(|_| {
            ConfigError::InvalidValue(format!(
                "{path}: x-billow-app-rules.default-gateways[{idx}]: invalid IP '{trimmed}'"
            ))
        })?;
        default_gateways.push(ip.to_canonical());
    }

    let mut extra_system_exempt_paths = Vec::new();
    for (idx, p) in raw.extra_system_exempt_paths.into_iter().enumerate() {
        let loc = format!("{path}: x-billow-app-rules.extra-system-exempt-paths[{idx}]");
        extra_system_exempt_paths.push(validate_safe_path_prefix(&p, false, &loc)?);
    }

    let (default_target, default_target_action, default_target_missing) =
        resolve_optional_target(raw.default_target, false, context, warnings, &format!("{path}: x-billow-app-rules.default-target"));

    let mut seen_ids = BTreeSet::new();
    let mut rules = Vec::with_capacity(raw.rules.len());
    for (idx, rule) in raw.rules.into_iter().enumerate() {
        let loc = format!("{path}: x-billow-app-rules.rules[{idx}]");
        let id = rule
            .id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("app-rule-{idx}"));
        if !seen_ids.insert(id.clone()) {
            return Err(ConfigError::InvalidValue(format!(
                "{loc}: duplicate app rule id '{id}'"
            )));
        }

        // Redline (R8): Kill Switch app rule cannot target DIRECT.
        if rule.kill_switch {
            let direct_target = rule
                .target
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("DIRECT"));
            if rule.action == AppRuleAction::Direct || direct_target {
                return Err(ConfigError::InvalidValue(format!(
                    "{loc}: kill-switch app rule '{id}' cannot use DIRECT action or target"
                )));
            }
        }

        let mut process_names = clean_non_empty(rule.process_names);
        if let Some(single) = rule.process_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            process_names.push(single);
        }

        let mut raw_paths = clean_non_empty(rule.process_paths);
        if let Some(single) = rule.process_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            raw_paths.push(single);
        }
        let mut process_paths = Vec::with_capacity(raw_paths.len());
        for p in raw_paths {
            process_paths.push(validate_safe_path_prefix(&p, false, &format!("{loc}.process-paths"))?);
        }

        let mut raw_dirs = clean_non_empty(rule.dir_prefixes);
        if let Some(single) = rule.dir_prefix.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            raw_dirs.push(single);
        }
        let mut dir_prefixes = Vec::with_capacity(raw_dirs.len());
        for d in raw_dirs {
            dir_prefixes.push(validate_safe_path_prefix(&d, false, &format!("{loc}.dir-prefixes"))?);
        }

        let mut msix_package_families = clean_non_empty(rule.msix_package_families);
        if let Some(single) = rule.msix_package_family.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            msix_package_families.push(single);
        }

        let mut cmdline_patterns = clean_non_empty(rule.cmdline_patterns);
        if let Some(single) = rule.cmdline.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            cmdline_patterns.push(single);
        }

        let mut raw_cwds = clean_non_empty(rule.cwd_prefixes);
        if let Some(single) = rule.cwd.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            raw_cwds.push(single);
        }
        let mut cwd_prefixes = Vec::with_capacity(raw_cwds.len());
        for cwd in raw_cwds {
            cwd_prefixes.push(validate_safe_path_prefix(&cwd, true, &format!("{loc}.cwd-prefixes"))?);
        }

        if process_names.is_empty()
            && process_paths.is_empty()
            && dir_prefixes.is_empty()
            && msix_package_families.is_empty()
        {
            return Err(ConfigError::InvalidValue(format!(
                "{loc}: app rule '{id}' requires at least one process name, path, dir prefix, or MSIX package family"
            )));
        }

        if rule.split_lanes.len() > MAX_SPLIT_LANES_PER_RULE {
            return Err(ConfigError::InvalidValue(format!(
                "{loc}: app rule '{id}' exceeds maximum of {MAX_SPLIT_LANES_PER_RULE} split-lanes"
            )));
        }

        let (target, resolved_action, target_missing) = match rule.action {
            AppRuleAction::Direct => (None, Some(Action::Direct), false),
            AppRuleAction::Block => (None, Some(Action::Reject), false),
            AppRuleAction::Proxy => resolve_optional_target(
                rule.target,
                rule.fail_closed || rule.kill_switch,
                context,
                warnings,
                &loc,
            ),
        };

        let mut split_lanes = Vec::with_capacity(rule.split_lanes.len());
        for (lane_idx, lane) in rule.split_lanes.into_iter().enumerate() {
            let lane_loc = format!("{loc}.split-lanes[{lane_idx}]");
            split_lanes.push(parse_split_lane(
                lane,
                lane_idx,
                rule.fail_closed || rule.kill_switch,
                context,
                warnings,
                &lane_loc,
            )?);
        }
        // Sort by explicit priority (stable sort preserves declaration order on equal priority).
        split_lanes.sort_by_key(|lane| lane.priority);

        rules.push(AppRuleConfig {
            id,
            name: rule.name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            enabled: rule.enabled,
            action: rule.action,
            target,
            resolved_action,
            target_missing,
            fail_closed: rule.fail_closed,
            kill_switch: rule.kill_switch,
            process_names,
            process_paths,
            dir_prefixes,
            msix_package_families,
            cmdline_patterns,
            cwd_prefixes,
            filter_logic: rule.filter_logic,
            inherit_children: rule.inherit_children,
            allow_quic: rule.allow_quic,
            bypass_tailscale: rule.bypass_tailscale,
            bypass_lan_whitelist: rule.bypass_lan_whitelist,
            split_lanes,
        });
    }

    Ok(AppRulesConfig {
        enabled: raw.enabled,
        default_policy: raw.default_policy,
        default_target,
        default_target_action,
        default_target_missing,
        drop_quic_by_default: raw.drop_quic_by_default,
        lan_bypass_whitelist,
        default_gateways,
        extra_system_exempt_processes: clean_non_empty(raw.extra_system_exempt_processes),
        extra_system_exempt_paths,
        rules,
    })
}

fn clean_non_empty(list: Vec<String>) -> Vec<String> {
    list.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn resolve_optional_target(
    raw_target: Option<String>,
    fail_closed: bool,
    context: &RuleContext<'_>,
    warnings: &mut Vec<String>,
    loc: &str,
) -> (Option<String>, Option<Action>, bool) {
    let Some(target) = raw_target.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return (None, None, false);
    };
    if target.eq_ignore_ascii_case("DEFAULT") || target.eq_ignore_ascii_case("RULE") {
        return (None, None, false);
    }
    if target.eq_ignore_ascii_case("DIRECT") {
        return (Some(target), Some(Action::Direct), false);
    }
    if target.eq_ignore_ascii_case("REJECT") {
        return (Some(target), Some(Action::Reject), false);
    }
    if target.eq_ignore_ascii_case("REJECT-DROP") {
        return (Some(target), Some(Action::RejectDrop), false);
    }
    if let Some(action) = (context.named)(&target) {
        return (Some(target), Some(action), false);
    }
    warnings.push(format!(
        "{loc}: target '{target}' does not exist in proxies or proxy-groups{}",
        if fail_closed { " (fail-closed -> REJECT)" } else { "" }
    ));
    let action = if fail_closed { Some(Action::Reject) } else { None };
    (Some(target), action, true)
}

fn parse_split_lane(
    lane: RawSplitLane,
    index: usize,
    fail_closed: bool,
    context: &RuleContext<'_>,
    warnings: &mut Vec<String>,
    loc: &str,
) -> Result<SplitLaneConfig, ConfigError> {
    let id = lane
        .id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("lane-{index}"));

    let mut child_processes = clean_non_empty(lane.child_processes);
    if let Some(single) = lane.child_process.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        child_processes.push(single);
    }
    let domains = clean_non_empty(lane.domains);
    let mut presets = Vec::with_capacity(lane.presets.len());
    for raw_preset in lane.presets {
        let preset = SplitLanePreset::parse(&raw_preset).ok_or_else(|| {
            ConfigError::InvalidValue(format!(
                "{loc}: unknown split-lane preset '{raw_preset}'"
            ))
        })?;
        if !presets.contains(&preset) {
            presets.push(preset);
        }
    }
    if child_processes.is_empty() && domains.is_empty() && presets.is_empty() {
        return Err(ConfigError::InvalidValue(format!(
            "{loc}: split-lane '{id}' requires at least one child process, domain pattern, or preset"
        )));
    }

    let action_token = lane.action.as_deref().map(str::trim).unwrap_or("");
    let target_token = lane.target.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let action = match action_token.to_ascii_lowercase().as_str() {
        "direct" => SplitLaneAction::Direct,
        "block" | "reject" | "reject-drop" => SplitLaneAction::Block,
        "default" | "default-rules" | "default_rules" | "rule" | "rules" => SplitLaneAction::DefaultRules,
        "proxy" | "target" | "" => {
            if let Some(target_name) = target_token {
                let (_, resolved, missing) =
                    resolve_optional_target(Some(target_name.to_string()), fail_closed, context, warnings, loc);
                if matches!(resolved, Some(Action::Direct)) && !missing {
                    SplitLaneAction::Direct
                } else if matches!(resolved, Some(Action::Reject | Action::RejectDrop)) && !missing {
                    SplitLaneAction::Block
                } else {
                    SplitLaneAction::Target {
                        name: target_name.to_string(),
                        resolved,
                        target_missing: missing,
                    }
                }
            } else if action_token.is_empty() {
                return Err(ConfigError::InvalidValue(format!(
                    "{loc}: split-lane '{id}' requires action or target"
                )));
            } else {
                SplitLaneAction::DefaultRules
            }
        }
        other => {
            // Allow shorthand `action: "<GroupOrNodeName>"` directly.
            let (_, resolved, missing) =
                resolve_optional_target(Some(other.to_string()), fail_closed, context, warnings, loc);
            SplitLaneAction::Target {
                name: action_token.to_string(),
                resolved,
                target_missing: missing,
            }
        }
    };

    Ok(SplitLaneConfig {
        id,
        name: lane.name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        enabled: lane.enabled,
        priority: lane.priority.unwrap_or(index as i32),
        child_processes,
        domains,
        presets,
        action,
        allow_quic: lane.allow_quic,
    })
}

/// Validate a filesystem path prefix and strictly reject `..` path traversal.
pub fn validate_safe_path_prefix(
    raw: &str,
    require_absolute: bool,
    loc: &str,
) -> Result<String, ConfigError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ConfigError::InvalidValue(format!("{loc}: path must not be empty")));
    }
    if trimmed.contains('\0') {
        return Err(ConfigError::InvalidValue(format!("{loc}: path contains NUL byte")));
    }
    for segment in trimmed.split(['/', '\\']) {
        if segment == ".." {
            return Err(ConfigError::InvalidValue(format!(
                "{loc}: path '{trimmed}' must not contain '..' traversal segments"
            )));
        }
    }
    if require_absolute && !is_absolute_path_str(trimmed) {
        return Err(ConfigError::InvalidValue(format!(
            "{loc}: CWD prefix '{trimmed}' must be an absolute path"
        )));
    }
    Ok(trimmed.to_string())
}

fn is_absolute_path_str(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with("\\\\") {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn parse_lan_entry(raw: RawLanBypassEntry, loc: &str) -> Result<LanBypassEntry, ConfigError> {
    let (cidr_raw, ports_spec) = match raw {
        RawLanBypassEntry::Shorthand(s) => split_shorthand_cidr_ports(s.trim()),
        RawLanBypassEntry::Object { cidr, ports } => (cidr.trim().to_string(), ports),
    };
    let net = parse_ip_or_cidr(&cidr_raw).ok_or_else(|| {
        ConfigError::InvalidValue(format!("{loc}: invalid IP/CIDR '{cidr_raw}'"))
    })?;
    if net.prefix() == 0 {
        return Err(ConfigError::InvalidValue(format!(
            "{loc}: wildcard prefix '{cidr_raw}' is forbidden in LAN bypass whitelist"
        )));
    }
    if !is_private_or_local_net(&net) {
        return Err(ConfigError::InvalidValue(format!(
            "{loc}: '{cidr_raw}' is not a private/local IP or CIDR"
        )));
    }
    let ports = match ports_spec {
        None => Vec::new(),
        Some(RawPortSpec::Single(p)) => vec![(p, p)],
        Some(RawPortSpec::Range(spec)) => parse_unsigned_ranges::<u16>(&spec, loc)?,
        Some(RawPortSpec::List(items)) => {
            let mut out = Vec::new();
            for item in items {
                match item {
                    RawPortItem::Single(p) => out.push((p, p)),
                    RawPortItem::Range(spec) => out.extend(parse_unsigned_ranges::<u16>(&spec, loc)?),
                }
            }
            out
        }
    };
    // Reject explicit port-only entries targeting 53 or 853.
    if !ports.is_empty()
        && ports
            .iter()
            .all(|&(start, end)| (start == 53 && end == 53) || (start == 853 && end == 853))
    {
        return Err(ConfigError::InvalidValue(format!(
            "{loc}: DNS ports 53 and 853 cannot be added to LAN direct bypass whitelist"
        )));
    }
    Ok(LanBypassEntry { net, ports })
}

fn split_shorthand_cidr_ports(s: &str) -> (String, Option<RawPortSpec>) {
    // Support "[fd00::1]:445", "192.168.1.10:445", "192.168.1.0/24:8000-8080".
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((addr, after)) = rest.split_once(']') {
            if let Some(port_part) = after.strip_prefix(':') {
                return (addr.to_string(), Some(RawPortSpec::Range(port_part.to_string())));
            }
            return (addr.to_string(), None);
        }
    }
    // IPv4 or IPv4 CIDR with optional :port(s). Bare IPv6 has >= 2 colons.
    if s.matches(':').count() == 1 {
        if let Some((addr, port_part)) = s.rsplit_once(':') {
            return (addr.to_string(), Some(RawPortSpec::Range(port_part.to_string())));
        }
    }
    (s.to_string(), None)
}

fn parse_ip_or_cidr(raw: &str) -> Option<IpNet> {
    if let Ok(net) = raw.parse::<IpNet>() {
        return Some(net);
    }
    let ip = raw.parse::<IpAddr>().ok()?.to_canonical();
    let prefix = match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    IpNet::new(ip, prefix).ok()
}

/// Checks whether a CIDR prefix is strictly contained within private/local/CGNAT
/// address space (RFC1918, RFC6598, link-local, loopback, IPv6 ULA / link-local).
pub fn is_private_or_local_net(net: &IpNet) -> bool {
    match net.masked().network() {
        IpAddr::V4(v4) => {
            let p = net.prefix();
            let oct = v4.octets();
            (oct[0] == 10 && p >= 8)
                || (oct[0] == 172 && (16..=31).contains(&oct[1]) && p >= 12)
                || (oct[0] == 192 && oct[1] == 168 && p >= 16)
                || (oct[0] == 100 && (64..=127).contains(&oct[1]) && p >= 10)
                || (oct[0] == 169 && oct[1] == 254 && p >= 16)
                || (oct[0] == 127 && p >= 8)
        }
        IpAddr::V6(v6) => {
            let p = net.prefix();
            let seg = v6.segments();
            ((seg[0] & 0xfe00) == 0xfc00 && p >= 7)
                || ((seg[0] & 0xffc0) == 0xfe80 && p >= 10)
                || (v6 == Ipv6Addr::LOCALHOST && p == 128)
        }
    }
}

/// Checks whether a single IP address is loopback, private, link-local, multicast
/// or broadcast (used for automatic default-policy LAN/loopback exemption).
pub fn is_loopback_or_lan_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || is_cgnat_v4(v4)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || ((v6.segments()[0] & 0xfe00) == 0xfc00)
                || ((v6.segments()[0] & 0xffc0) == 0xfe80)
        }
    }
}

fn is_cgnat_v4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_config;

    fn base_yaml_with_app_rules(app_rules_yaml: &str) -> String {
        format!(
            r#"
mixed-port: 0
proxies:
  - name: jp-node
    type: socks5
    server: 127.0.0.1
    port: 1080
proxy-groups:
  - name: JP-Group
    type: select
    proxies: [jp-node]
rules:
  - MATCH,JP-Group
x-billow-app-rules:
{app_rules_yaml}
"#
        )
    }

    #[test]
    fn parses_full_app_rules_including_static_proxies_msix_runtime_and_split_lanes() {
        let yaml = base_yaml_with_app_rules(
            r#"
  enabled: true
  default-policy: direct
  drop-quic-by-default: true
  default-gateways: ["192.168.1.1"]
  lan-bypass-whitelist:
    - "192.168.1.0/24:445"
    - cidr: "10.0.0.0/8"
      ports: "8000-8080"
  static-proxies:
    - name: cross-sub-static
      type: socks5
      server: 127.0.0.1
      port: 1081
  rules:
    - id: cursor-ide
      action: proxy
      target: cross-sub-static
      process-names: ["cursor.exe"]
      bypass-tailscale: true
      bypass-lan-whitelist: true
      allow-quic: false
      split-lanes:
        - id: low-prio
          priority: 20
          domains: ["+.cdn.example.com"]
          action: direct
        - id: high-prio
          priority: 5
          presets: ["dev_package_managers", "github_releases", "ai_model_repos", "ide_extensions"]
          action: target
          target: JP-Group
    - id: terminal-msix
      action: proxy
      msix-package-family: "Microsoft.WindowsTerminal_8wekyb3d8bbwe"
    - id: node-project
      action: proxy
      target: JP-Group
      process-name: "node.exe"
      cmdline-patterns: ["*claude*"]
      cwd-prefixes: ["C:\\work\\ai-repo"]
      filter-logic: and
"#,
        );
        let loaded = load_config(&yaml, "test.yaml").expect("valid app rules config");
        let cfg = &loaded.config;
        assert!(cfg.app_rules.enabled);
        assert_eq!(cfg.app_rules.default_policy, DefaultAppPolicy::Direct);
        assert!(cfg.app_rules.drop_quic_by_default());
        assert_eq!(cfg.app_rules.lan_bypass_whitelist.len(), 2);
        assert_eq!(cfg.app_rules.default_gateways, vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))]);
        // Static proxy was merged into Config.proxies and resolved on rule 0.
        assert!(cfg.proxies.iter().any(|p| p.name == "cross-sub-static"));
        assert_eq!(cfg.app_rules.rules.len(), 3);
        let r0 = &cfg.app_rules.rules[0];
        assert!(matches!(r0.resolved_action, Some(Action::Proxy(_))));
        assert!(!r0.target_missing);
        // Split-lanes sorted by priority (5 before 20).
        assert_eq!(r0.split_lanes[0].id, "high-prio");
        assert_eq!(r0.split_lanes[0].presets.len(), 4);
        assert_eq!(r0.split_lanes[1].id, "low-prio");
        // Default-split proxy rule has resolved_action == None.
        assert_eq!(cfg.app_rules.rules[1].resolved_action, None);
        assert_eq!(cfg.app_rules.rules[1].msix_package_families, vec!["Microsoft.WindowsTerminal_8wekyb3d8bbwe"]);
        assert!(cfg.app_rules.rules[2].has_runtime_filters());
    }

    #[test]
    fn rejects_path_traversal_and_relative_cwd() {
        let traversal = base_yaml_with_app_rules(
            r#"
  rules:
    - id: bad-cwd
      action: proxy
      process-name: node.exe
      cwd-prefixes: ["C:\\work\\..\\secret"]
"#,
        );
        let err = load_config(&traversal, "test.yaml").unwrap_err();
        assert!(err.to_string().contains(".."), "unexpected error: {err}");

        let relative = base_yaml_with_app_rules(
            r#"
  rules:
    - id: rel-cwd
      action: proxy
      process-name: node.exe
      cwd-prefixes: ["relative/dir"]
"#,
        );
        let err = load_config(&relative, "test.yaml").unwrap_err();
        assert!(err.to_string().contains("absolute"), "unexpected error: {err}");
    }

    #[test]
    fn enforces_max_16_split_lanes_and_max_32_lan_entries() {
        let mut lanes = String::new();
        for i in 0..17 {
            lanes.push_str(&format!(
                "        - id: l{i}\n          domains: [\"d{i}.example.com\"]\n          action: direct\n"
            ));
        }
        let too_many_lanes = base_yaml_with_app_rules(&format!(
            "  rules:\n    - id: r1\n      action: proxy\n      process-name: app.exe\n      split-lanes:\n{lanes}"
        ));
        assert!(load_config(&too_many_lanes, "test.yaml").is_err());

        let mut lans = String::new();
        for i in 0..33 {
            lans.push_str(&format!("    - \"192.168.1.{}\"\n", i + 2));
        }
        let too_many_lan = base_yaml_with_app_rules(&format!("  lan-bypass-whitelist:\n{lans}"));
        assert!(load_config(&too_many_lan, "test.yaml").is_err());
    }

    #[test]
    fn rejects_kill_switch_direct_and_public_or_dns_only_lan_entries() {
        let ks_direct = base_yaml_with_app_rules(
            r#"
  rules:
    - id: ks
      action: direct
      kill-switch: true
      process-name: curl.exe
"#,
        );
        assert!(load_config(&ks_direct, "test.yaml").is_err());

        let ks_direct_target = base_yaml_with_app_rules(
            r#"
  rules:
    - id: ks2
      action: proxy
      target: DIRECT
      kill-switch: true
      process-name: curl.exe
"#,
        );
        assert!(load_config(&ks_direct_target, "test.yaml").is_err());

        let public_lan = base_yaml_with_app_rules(
            r#"
  lan-bypass-whitelist:
    - "8.8.8.8/32"
"#,
        );
        assert!(load_config(&public_lan, "test.yaml").is_err());

        let dns_port_only = base_yaml_with_app_rules(
            r#"
  lan-bypass-whitelist:
    - "192.168.1.2:53"
"#,
        );
        assert!(load_config(&dns_port_only, "test.yaml").is_err());
    }

    #[test]
    fn listener_fail_closed_allows_missing_target_and_blocks_instead_of_erroring() {
        let yaml = r#"
mixed-port: 0
listeners:
  - name: custom-jp
    type: mixed
    listen: 127.0.0.1
    port: 0
    proxy: DeletedNode
    fail-closed: true
"#;
        let loaded = load_config(yaml, "test.yaml").expect("fail-closed missing target loads");
        assert_eq!(loaded.config.extra_inbounds.len(), 1);
        let inbound = &loaded.config.extra_inbounds[0];
        assert!(inbound.fail_closed);
        assert_eq!(inbound.proxy, Some(Action::Reject));
        assert_eq!(inbound.missing_target.as_deref(), Some("DeletedNode"));

        let yaml_non_fc = r#"
mixed-port: 0
listeners:
  - name: custom-jp
    type: mixed
    listen: 127.0.0.1
    port: 0
    proxy: DeletedNode
"#;
        assert!(load_config(yaml_non_fc, "test.yaml").is_err());
    }
}
