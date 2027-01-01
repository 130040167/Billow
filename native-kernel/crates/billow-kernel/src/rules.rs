//! Immutable rule set shared through `Arc` and released when the last session drops it.
//!
//! The declarative [`crate::config::Rule`] list is compiled into matchers that
//! own their regular expressions, loaded geosite/geoip data and rule-provider
//! snapshots. Evaluation keeps Mihomo's first-match order: a matching rule's
//! target is the outbound, `SUB-RULE` lets the named list choose it, and a
//! configuration without `MATCH` falls through to DIRECT.

pub mod app_rules;
mod index;

use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{
    Action, Config, ConfigError, InType, Matcher, NetworkKind, PortKind, PortRange, ProcessKind,
    Rule, RuleBehavior, RuleRegex,
};
use crate::geodata::{DomainPattern, DomainSet, GeoIpRanges, live::{GeoMatch, LiveGeodata, Selector}};
use crate::provider::{IndexedProvider, ProviderPayload, RuleProviders};
use crate::groups::GroupRegistry;
use crate::proxies::{Protocol, RematchOutbound};
use crate::sniff::Filters as SnifferFilters;
use index::RuleIndex;

/// Destination and connection metadata available before dialling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Lowercased destination host; empty when the destination was a literal IP
    /// (Mihomo's `Metadata.Host` is empty in that case).
    pub host: String,
    pub(crate) sniffed_host: Option<String>,
    pub ip: Option<IpAddr>,
    pub port: u16,
    pub(crate) udp_port_pool: u64,
    pub network: Option<NetworkKind>,
    pub source_ip: Option<IpAddr>,
    pub source_port: u16,
    pub in_port: u16,
    pub in_type: Option<InType>,
    pub(crate) in_name: Option<Arc<str>>,
    pub(crate) in_user: Option<String>,
    pub(crate) special_rules: Option<Arc<str>>,
    pub(crate) rematch_name: Option<Arc<str>>,
    pub process_name: Option<String>,
    pub process_path: Option<String>,
    pub uid: Option<u32>,
    pub dscp: u8,
    pub(crate) process_checked: bool,
    pub(crate) process_peer: Option<std::net::SocketAddr>,
    pub(crate) process_pid: Option<u32>,
    pub(crate) process_metadata: Option<Arc<crate::process::ProcessMetadata>>,
    pub(crate) process_lineage: Option<Arc<crate::process::ProcessLineage>>,
    pub(crate) app_rule_id: Option<String>,
    pub(crate) app_match_origin: Option<crate::process::MatchOrigin>,
    pub(crate) app_allow_quic: Option<bool>,
    pub(crate) app_split_lane_id: Option<String>,
    pub(crate) app_rule_label: Option<String>,
}

impl Target {
    pub fn new(host: &str, ip: Option<IpAddr>) -> Self {
        let parsed = host.parse::<IpAddr>().ok();
        Target {
            host: if parsed.is_some() {
                String::new()
            } else {
                host.to_ascii_lowercase()
            },
            sniffed_host: None,
            ip: ip.or(parsed),
            port: 0,
            udp_port_pool: 0,
            network: None,
            source_ip: None,
            source_port: 0,
            in_port: 0,
            in_type: None,
            in_name: None,
            in_user: None,
            special_rules: None,
            rematch_name: None,
            process_name: None,
            process_path: None,
            uid: None,
            dscp: 0,
            process_checked: false,
            process_peer: None,
            process_pid: None,
            process_metadata: None,
            process_lineage: None,
            app_rule_id: None,
            app_match_origin: None,
            app_allow_quic: None,
            app_split_lane_id: None,
            app_rule_label: None,
        }
    }

    /// A sniffed name may drive domain matching while `host` still drives DNS.
    pub(crate) fn rule_host(&self) -> &str {
        self.sniffed_host.as_deref().unwrap_or(&self.host)
    }

    pub(crate) fn apply_rematch(&mut self, outbound: &RematchOutbound) {
        if let Some(name) = &outbound.name {
            self.rematch_name = Some(name.clone());
        }
        if let Some(sub_rule) = &outbound.sub_rule {
            self.special_rules = Some(sub_rule.clone());
        }
    }

    pub(crate) fn apply_sniffed_host(&mut self, host: String, rewrite: bool) {
        if rewrite {
            self.host.clone_from(&host);
            self.ip = None;
        }
        self.sniffed_host = Some(host);
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn with_network(mut self, network: NetworkKind) -> Self {
        self.network = Some(network);
        self
    }

    pub fn with_source(mut self, ip: IpAddr, port: u16) -> Self {
        self.source_ip = Some(ip);
        self.source_port = port;
        self
    }

    pub fn with_inbound(mut self, port: u16, in_type: InType) -> Self {
        self.in_port = port;
        self.in_type = Some(in_type);
        self
    }

    pub fn with_process(mut self, name: Option<&str>, path: Option<&str>) -> Self {
        self.process_name = name.map(str::to_string);
        self.process_path = path.map(str::to_string);
        self.process_checked = true;
        self
    }

    pub fn with_process_metadata(mut self, metadata: Arc<crate::process::ProcessMetadata>) -> Self {
        self.process_pid = Some(metadata.pid);
        self.process_name = metadata.name.clone().or_else(|| {
            let disp = metadata.display_name();
            (!disp.starts_with("pid:")).then_some(disp)
        });
        self.process_path = metadata.image_path.clone();
        self.uid = metadata.uid;
        self.process_metadata = Some(metadata);
        self.process_checked = true;
        self
    }

    pub fn with_process_lineage(mut self, lineage: Arc<crate::process::ProcessLineage>) -> Self {
        self.app_match_origin = Some(lineage.origin);
        self.app_allow_quic = lineage.allow_quic;
        self.process_lineage = Some(lineage);
        self.process_checked = true;
        self
    }

    pub(crate) fn inbound_name(&self) -> &str {
        self.in_name.as_deref().unwrap_or(match self.in_type {
            Some(InType::Tun) => "DEFAULT-TUN",
            Some(InType::Socks5) if self.network == Some(NetworkKind::Udp) => "DEFAULT-SOCKS",
            Some(InType::Socks4 | InType::Socks5 | InType::Http | InType::Https) => "DEFAULT-MIXED",
            _ => "",
        })
    }

    pub(crate) fn with_process_peer(mut self, peer: Option<std::net::SocketAddr>) -> Self {
        self.process_peer = peer;
        self
    }
}

/// Why a rule fired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleMatch {
    pub rule: Rule,
    pub index: usize,
    /// The outbound that won; `SUB-RULE` may differ from `rule.action`.
    pub action: Action,
}

impl RuleMatch {
    /// `DOMAIN-SUFFIX,x -> s1`; proxy names are resolved through the config.
    pub fn label(&self, config: &Config) -> String {
        rule_label(&self.rule.matcher, self.action, config)
    }
}

fn rule_label(matcher: &Matcher, action: Action, config: &Config) -> String {
    use std::fmt::Write;
    let name = config.action_name_ref(action);
    let mut label = String::with_capacity(48 + name.len());
    write!(&mut label, "{matcher} -> {name}").expect("writing a string");
    label
}

impl std::fmt::Display for RuleMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} -> {}", self.rule.matcher, self.action.as_str())
    }
}

/// The runtime owns the compiled rule throughout a routing decision. Keep its
/// matcher borrowed even for nested logical rules and long provider names.
/// A sub-rule can select a different action from its parent's placeholder.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RuleRef<'a> {
    pub rule: &'a Rule,
    pub index: usize,
    pub action: Action,
}

/// A device association may wait for DNS in another task. Its session and
/// target retain the same rule list, so only the position and action need
/// to travel with the datagram. Fetch the matcher once when opening a flow.
#[cfg(feature = "device-vpn")]
#[derive(Clone, Copy)]
pub(crate) struct RuleChoice {
    index: usize,
    pub action: Action,
}

#[cfg(feature = "device-vpn")]
impl RuleChoice {
    pub(crate) fn resolve<'a>(self, rules: &'a RuleSet, target: &Target) -> RuleRef<'a> {
        if self.index == usize::MAX {
            return RuleRef::forced(self.action);
        }
        let list = rules.special_rules(target).unwrap_or(&rules.rules);
        RuleRef { rule: &list[self.index].source, index: self.index, action: self.action }
    }
}

impl RuleRef<'_> {
    pub(crate) fn forced(action: Action) -> RuleRef<'static> {
        static FALLTHROUGH: Rule = Rule {
            matcher: Matcher::Match,
            action: Action::Direct,
            no_resolve: false,
        };
        RuleRef { rule: &FALLTHROUGH, index: usize::MAX, action }
    }

    pub(crate) fn matched_rule(self) -> bool {
        self.index != usize::MAX
    }

    #[cfg(feature = "device-vpn")]
    pub(crate) fn choice(self) -> RuleChoice {
        RuleChoice { index: self.index, action: self.action }
    }

    pub(crate) fn label(self, config: &Config) -> String {
        rule_label(&self.rule.matcher, self.action, config)
    }

    pub(crate) fn connection_fields(self, config: &Config, target: &Target) -> (&'static str, String) {
        if !self.matched_rule() {
            if let Some(label) = target.app_rule_label.as_deref() {
                let kind = if label.starts_with("session:") {
                    "Session"
                } else {
                    "AppRule"
                };
                return (kind, label.to_string());
            }
        }
        let (kind, payload) = config.rule_fields(&self.rule.matcher, self.index, target.special_rules.as_deref());
        (kind, payload.into_owned())
    }

    pub(crate) fn into_owned(self) -> RuleMatch {
        let mut rule = self.rule.clone();
        rule.action = self.action;
        RuleMatch { rule, index: self.index, action: self.action }
    }
}

impl std::fmt::Display for RuleRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} -> {}", self.rule.matcher, self.action.as_str())
    }
}

/// State carried between rule evaluations when an IP-based rule needs the
/// destination resolved. The engine first evaluates with
/// [`MatchInput::default`], resolves the host when [`MatchStep::NeedResolve`]
/// comes back, and then re-evaluates with `resolved: true` and the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MatchInput {
    /// Address learned by a previous resolution pass.
    pub ip: Option<IpAddr>,
    /// `true` after a resolution attempt (a `None` IP then means "resolution
    /// failed", and no rule asks again).
    pub resolved: bool,
}

/// One step of the lazy IP resolution used by the pinned `RuleMatchHelper`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchStep {
    /// The first matching rule (and the outbound it selects).
    Matched(RuleMatch),
    /// An IP-based rule with `no-resolve` unset needs the host resolved; the
    /// engine resolves it, then calls [`RuleSet::evaluate_step`] again with the
    /// same start index.
    NeedResolve,
    /// The matching process rule requires the OS socket owner.
    NeedProcess,
    /// No rule matched; the built-in DIRECT fallthrough applies.
    Fallthrough,
}

pub(crate) enum RuleStep<'a> {
    Matched(RuleRef<'a>),
    NeedResolve,
    NeedProcess,
    Fallthrough,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Yes,
    No,
    /// An IP-based rule needs the destination resolved first.
    Resolve,
    Process,
}

/// The engine replays a pass after an asynchronous lookup. Make the answer
/// visible only at the first matcher that would have requested it. This
/// also preserves evaluation order inside logical rules and providers.
#[derive(Default)]
struct ResolveState<'a> {
    groups: Option<&'a GroupRegistry>,
    ip: Option<IpAddr>,
    lookup: MatchInput,
    find_process: bool,
    // Non-ASCII process metadata is lowercased at most once per pass.
    lower_name: Option<String>,
    lower_path: Option<String>,
}

/// One compiled rule and the declarative source used for labels.
#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub source: Rule,
    pub matcher: CompiledMatcher,
}

/// Matchers that own compiled regexes and geodata references.
#[derive(Debug, Clone)]
pub enum CompiledMatcher {
    Domain(String),
    DomainSuffix(String),
    DomainKeyword(String),
    DomainRegex(RuleRegex),
    DomainWildcard(String),
    GeoSite(GeoMatch),
    GeoIp { matcher: GeoMatch, source: bool },
    IpAsn {
        asn: String,
        source: bool,
        db: GeoMatch,
    },
    IpCidr { net: crate::config::ipnet_like::IpNet, source: bool },
    IpSuffix { net: crate::config::ipnet_like::IpNet, source: bool },
    Port { kind: PortKind, ranges: Vec<PortRange> },
    Dscp(u64),
    Uid(Vec<(u32, u32)>),
    Network(NetworkKind),
    InType(Vec<InType>),
    InName(Vec<String>),
    InUser(Vec<String>),
    RematchName(Vec<String>),
    Process { kind: ProcessKind, pattern: ProcessPattern },
    ProcessWildcard { kind: ProcessKind, pattern: String },
    RuleSet { name: String, source: bool },
    SubRule { gate: Box<CompiledRule>, name: String },
    And(Vec<CompiledRule>),
    Or(Vec<CompiledRule>),
    Not(Box<CompiledRule>),
    Match,
}

/// A process name or path matcher.
#[derive(Debug, Clone)]
pub enum ProcessPattern {
    Exact(String),
    Regex(RuleRegex),
}

/// A provider snapshot compiled into a matcher, replaced atomically on update.
#[derive(Debug)]
pub struct CompiledRuleSet {
    pub behavior: crate::config::RuleBehavior,
    pub domain: DomainSet,
    pub cidr: Vec<crate::config::ipnet_like::IpNet>,
    /// Keep the original networks for inspection, but search disjoint ranges
    /// for large text, YAML and inline providers.
    pub(crate) cidr_ranges: Option<Box<GeoIpRanges>>,
    pub classical: Vec<CompiledRule>,
    pub(crate) indexed: Option<IndexedProvider>,
    pub(crate) mrs: Option<Arc<crate::geodata::mrs::MrsMatcher>>,
    /// Number of entries as reported by the provider payload.
    pub count: usize,
}

impl CompiledRuleSet {
    fn matches_domain(&self, host: &str) -> bool {
        match &self.mrs {
            Some(mrs) => mrs.matches_domain(host),
            None => self.domain.matches(host),
        }
    }

    fn matches_ip(&self, ip: IpAddr) -> bool {
        match (&self.mrs, &self.cidr_ranges) {
            (Some(mrs), _) => mrs.matches_ip(ip),
            (_, Some(ranges)) => ranges.contains(ip),
            _ => self.cidr.iter().any(|net| net.contains(ip)),
        }
    }

    fn matches_state(
        &self,
        target: &Target,
        state: &mut ResolveState,
        set: &RuleSet,
        allow_resolve: bool,
        source: bool,
    ) -> Outcome {
        match self.behavior {
            crate::config::RuleBehavior::Domain => flag(self.matches_domain(target.rule_host())),
            crate::config::RuleBehavior::IpCidr => {
                let ip = match resolve_ip(target, state, source, allow_resolve) {
                    Ok(ip) => ip,
                    Err(()) => return Outcome::Resolve,
                };
                flag(ip.is_some_and(|ip| self.matches_ip(ip)))
            }
            crate::config::RuleBehavior::Classical => {
                let first_domain = self.indexed.as_ref().and_then(|index| {
                    index.domains.first_match(target.rule_host()).unwrap_or_else(|error| {
                        tracing::error!(%error, "cannot read the rule-provider domain index");
                        None
                    })
                });
                for (position, rule) in self.classical.iter().enumerate() {
                    if let (Some(domain), Some(index)) = (first_domain, &self.indexed) {
                        if domain < index.other_positions[position] {
                            return Outcome::Yes;
                        }
                    }
                    match rule.matches_state(target, state, set, allow_resolve) {
                        Outcome::Yes => return Outcome::Yes,
                        pending @ (Outcome::Resolve | Outcome::Process) => return pending,
                        Outcome::No => {}
                    }
                }
                flag(first_domain.is_some())
            }
        }
    }
}

/// Lock-free hit counters paired 1:1 with top-level compiled rules (16 bytes/rule).
#[derive(Debug, Default)]
struct RuleHitStat {
    hits: AtomicU64,
    last_hit_ms: AtomicU64,
}

/// Point-in-time snapshot of one top-level rule's hit statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RuleHitSnapshot {
    pub hit_count: u64,
    pub last_hit_ms: u64,
}

/// Compiled top-level rules plus the provider registry and sub-rule lists.
#[derive(Debug)]
pub struct RuleSet {
    rules: Vec<CompiledRule>,
    hit_stats: Vec<RuleHitStat>,
    index: Option<RuleIndex>,
    pub(crate) may_match_process: bool,
    pub(crate) app_rules: Option<app_rules::CompiledAppRules>,
    sub_rules: BTreeMap<String, Vec<CompiledRule>>,
    pub providers: Arc<RuleProviders>,
    pub(crate) sniffer_filters: SnifferFilters,
}

fn may_match_process(rule: &CompiledRule, slots: &BTreeMap<String, Arc<RuleProviderSlot>>) -> bool {
    match &rule.matcher {
        CompiledMatcher::Process { .. } | CompiledMatcher::ProcessWildcard { .. }
        | CompiledMatcher::Uid(_) => true,
        // A hot update can introduce a process rule in a classical provider.
        CompiledMatcher::RuleSet { name, .. } => slots.get(name)
            .is_some_and(|slot| slot.config.behavior == RuleBehavior::Classical),
        CompiledMatcher::And(children) | CompiledMatcher::Or(children) => {
            children.iter().any(|child| may_match_process(child, slots))
        }
        CompiledMatcher::Not(child) | CompiledMatcher::SubRule { gate: child, .. } => {
            may_match_process(child, slots)
        }
        _ => false,
    }
}

impl RuleSet {
    /// Compile `config` against already-prepared providers.
    pub fn compile(config: &Config, providers: Arc<RuleProviders>) -> Result<Arc<Self>, ConfigError> {
        let sniffer_filters = config.sniffer.compile_filters(&providers)?;
        let app_rules = app_rules::CompiledAppRules::compile(&config.app_rules);
        Self::compile_with_filters(
            &config.rules,
            &config.sub_rules,
            providers,
            sniffer_filters,
            app_rules,
        )
    }

    pub(crate) fn compile_rules(
        source: &[Rule],
        sub: &BTreeMap<String, Vec<Rule>>,
        providers: Arc<RuleProviders>,
    ) -> Result<Arc<Self>, ConfigError> {
        Self::compile_with_filters(source, sub, providers, SnifferFilters::default(), None)
    }

    fn compile_with_filters(
        source: &[Rule],
        sub: &BTreeMap<String, Vec<Rule>>,
        providers: Arc<RuleProviders>,
        sniffer_filters: SnifferFilters,
        app_rules: Option<app_rules::CompiledAppRules>,
    ) -> Result<Arc<Self>, ConfigError> {
        let geodata = &providers.geodata;
        let slots = providers.slots();
        let mut sub_rules = BTreeMap::new();
        for (name, rules) in sub {
            let mut compiled = Vec::with_capacity(rules.len());
            for rule in rules {
                compiled.push(compile_rule(rule, geodata, &slots)?);
            }
            sub_rules.insert(name.clone(), compiled);
        }
        let mut rules = Vec::with_capacity(source.len());
        for rule in source {
            rules.push(compile_rule(rule, geodata, &slots)?);
        }
        let hit_stats = (0..rules.len()).map(|_| RuleHitStat::default()).collect();
        Ok(Arc::new(RuleSet {
            may_match_process: app_rules.is_some()
                || rules.iter().chain(sub_rules.values().flatten())
                    .any(|rule| may_match_process(rule, &slots)),
            app_rules,
            index: RuleIndex::build(&rules),
            rules,
            hit_stats,
            sub_rules,
            providers,
            sniffer_filters,
        }))
    }

    pub(crate) fn matches_provider_domain(&self, slot: &RuleProviderSlot, host: &str) -> bool {
        let snapshot = slot.snapshot();
        match snapshot.compiled.behavior {
            RuleBehavior::Domain => snapshot.compiled.matches_domain(host),
            RuleBehavior::IpCidr => false,
            RuleBehavior::Classical => self.matches_classical_filter(&snapshot.compiled, host, None),
        }
    }

    pub(crate) fn matches_provider_ip(&self, slot: &RuleProviderSlot, ip: IpAddr) -> bool {
        let snapshot = slot.snapshot();
        match snapshot.compiled.behavior {
            RuleBehavior::Domain => false,
            RuleBehavior::IpCidr => snapshot.compiled.matches_ip(ip),
            RuleBehavior::Classical => self.matches_classical_filter(&snapshot.compiled, "", Some(ip)),
        }
    }

    fn matches_classical_filter(&self, compiled: &CompiledRuleSet, host: &str, ip: Option<IpAddr>) -> bool {
        // MatchDomain and MatchIp supply one field. Mihomo's other metadata
        // defaults are TCP/HTTP, with no DNS or process lookup helper.
        static EMPTY_INBOUND: std::sync::OnceLock<Arc<str>> = std::sync::OnceLock::new();
        let mut target = Target::new("", ip)
            .with_network(NetworkKind::Tcp)
            .with_inbound(0, InType::Http);
        target.host = host.to_ascii_lowercase();
        target.in_name = Some(EMPTY_INBOUND.get_or_init(|| "".into()).clone());
        let mut state = ResolveState {
            groups: None,
            ip: None,
            lookup: MatchInput { ip: None, resolved: true },
            find_process: false,
            ..ResolveState::default()
        };
        matches!(compiled.matches_state(&target, &mut state, self, false, false), Outcome::Yes)
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// Record one live hit for the top-level rule at `index`. Out-of-bounds
    /// indices (including `usize::MAX` fallthrough) are ignored.
    pub fn record_hit(&self, index: usize) {
        let Some(stat) = self.hit_stats.get(index) else {
            return;
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX));
        stat.last_hit_ms.store(now_ms, Ordering::Relaxed);
        stat.hits.fetch_add(1, Ordering::Release);
    }

    /// Read the current lock-free hit count and last hit timestamp (epoch ms)
    /// for the top-level rule at `index`.
    pub fn hit_stat(&self, index: usize) -> RuleHitSnapshot {
        let Some(stat) = self.hit_stats.get(index) else {
            return RuleHitSnapshot::default();
        };
        let hit_count = stat.hits.load(Ordering::Acquire);
        if hit_count == 0 {
            return RuleHitSnapshot::default();
        }
        let last_hit_ms = stat.last_hit_ms.load(Ordering::Relaxed);
        RuleHitSnapshot {
            hit_count,
            last_hit_ms,
        }
    }

    pub fn provider_count(&self) -> usize {
        self.providers.rule_provider_count()
    }

    /// The built-in fallthrough used when no rule matches: DIRECT.
    pub fn fallthrough_match() -> RuleMatch {
        RuleRef::forced(Action::Direct).into_owned()
    }

    /// First matching rule wins; without `MATCH`, built-in DIRECT. This entry
    /// never resolves a name (the caller provides `target.ip` when known), so
    /// diagnostics and tests keep the pre-DNS behaviour.
    pub fn evaluate(&self, target: &Target) -> RuleMatch {
        self.evaluate_preview(target, None).into_owned()
    }

    pub(crate) fn evaluate_preview(&self, target: &Target, groups: Option<&GroupRegistry>) -> RuleRef<'_> {
        let input = MatchInput { ip: None, resolved: true };
        let mut start = 0;
        while let RuleStep::Matched(found) = self.evaluate_with_process(target, input, start, false, groups) {
            if !groups.is_some_and(|groups| groups.rule_group_selects_pass(found.action, target, &Protocol::Pass)) {
                return found;
            }
            start = found.index + 1;
        }
        RuleRef::forced(Action::Direct)
    }

    /// Evaluate from `start`. An IP-based rule whose `no-resolve` flag is unset
    /// stops the pass with [`MatchStep::NeedResolve`] when the destination is a
    /// name and no address is known yet; the caller resolves and calls again
    /// with the same `start` and `resolved: true`.
    pub fn evaluate_step(&self, target: &Target, input: MatchInput, start: usize) -> MatchStep {
        match self.evaluate_with_process(target, input, start, false, None) {
            RuleStep::Matched(hit) => MatchStep::Matched(hit.into_owned()),
            RuleStep::NeedResolve => MatchStep::NeedResolve,
            RuleStep::NeedProcess => MatchStep::NeedProcess,
            RuleStep::Fallthrough => MatchStep::Fallthrough,
        }
    }

    pub(crate) fn evaluate_with_process(
        &self, target: &Target, input: MatchInput, mut start: usize,
        find_process: bool, groups: Option<&GroupRegistry>,
    ) -> RuleStep<'_> {
        let mut state = ResolveState {
            groups,
            ip: if input.resolved { None } else { input.ip },
            lookup: input,
            find_process,
            ..ResolveState::default()
        };
        loop {
            // A PASS rule can itself trigger DNS. Later rules keep that IP.
            match self.scan_rules(target, &mut state, start) {
                RuleStep::Matched(found) if found.action == Action::Pass => start = found.index + 1,
                step => return step,
            }
        }
    }

    fn special_rules(&self, target: &Target) -> Option<&[CompiledRule]> {
        self.sub_rules.get(target.special_rules.as_deref()?).map(Vec::as_slice)
    }

    fn scan_rules(&self, target: &Target, state: &mut ResolveState, start: usize) -> RuleStep<'_> {
        let special_rules = self.special_rules(target);
        let rules = special_rules.unwrap_or(&self.rules);
        let table = self.index.as_ref().filter(|_| special_rules.is_none());
        let mut candidates = None;
        let mut index = start;
        // Check the first rule in place. A hit or a pending lookup here
        // needs neither a hash key nor any searches through later rules.
        while let Some(rule) = rules.get(index) {
            let had_ip = state.ip.is_some();
            match rule.matches_state(target, state, self, true) {
                Outcome::Resolve => return RuleStep::NeedResolve,
                Outcome::Process => return RuleStep::NeedProcess,
                Outcome::Yes => {
                    let action = match &rule.matcher {
                        CompiledMatcher::SubRule { name, .. } => {
                            match self.match_sub_rules(name, target, state) {
                                Ok(action) => action,
                                Err(Outcome::Resolve) => return RuleStep::NeedResolve,
                                Err(Outcome::Process) => return RuleStep::NeedProcess,
                                Err(_) => unreachable!("only lookups suspend a rule pass"),
                            }
                        }
                        _ => Some(rule.source.action),
                    };
                    if let Some(action) = action {
                        return RuleStep::Matched(RuleRef { rule: &rule.source, index, action });
                    }
                }
                Outcome::No => {}
            }
            index += 1;
            if let Some(table) = table {
                // A miss inside a logical rule, provider or sub-rule can
                // reveal a DNS answer. Reconsider later IP rules once, at
                // that exact position, including no-resolve entries.
                if !had_ip && state.ip.is_some() {
                    candidates = None;
                }
                let remaining = candidates.get_or_insert_with(|| table.candidates(target, index, state));
                let Some(next) = remaining.next() else { break };
                index = next;
            }
        }
        RuleStep::Fallthrough
    }

    fn match_sub_rules(
        &self,
        name: &str,
        target: &Target,
        state: &mut ResolveState,
    ) -> Result<Option<Action>, Outcome> {
        let Some(rules) = self.sub_rules.get(name) else {
            return Ok(None);
        };
        // A miss resumes the parent at its next entry. A concrete action
        // ends the entire descent. Flat sub-rules allocate neither collection.
        let mut remaining = rules.iter();
        let mut parents = Vec::new();
        let mut visited = HashSet::new();
        loop {
            let Some(rule) = remaining.next() else {
                let Some(parent) = parents.pop() else { return Ok(None) };
                remaining = parent;
                continue;
            };
            match rule.matches_state(target, state, self, true) {
                pending @ (Outcome::Resolve | Outcome::Process) => return Err(pending),
                Outcome::Yes => {
                    if let CompiledMatcher::SubRule { name, .. } = &rule.matcher {
                        // Shared branches only need re-evaluation if an earlier
                        // matcher has since made a DNS answer visible.
                        if visited.insert((name.as_str(), state.ip)) {
                            if let Some(branch) = self.sub_rules.get(name) {
                                parents.push(remaining);
                                remaining = branch.iter();
                            }
                        }
                        continue;
                    }
                    let action = rule.source.action;
                    if action != Action::PassRule && !state.groups.is_some_and(|groups| {
                        groups.rule_group_selects_pass(action, target, &Protocol::PassRule)
                    }) {
                        return Ok(Some(action));
                    }
                }
                Outcome::No => {}
            }
        }
    }
}

impl CompiledRule {
    fn matches_state(
        &self,
        target: &Target,
        state: &mut ResolveState,
        set: &RuleSet,
        outer_allow: bool,
    ) -> Outcome {
        self.matcher.matches_state(target, state, set, outer_allow && !self.source.no_resolve)
    }
}

/// `true`/`false` as an [`Outcome`] without a resolution request.
fn flag(value: bool) -> Outcome {
    if value {
        Outcome::Yes
    } else {
        Outcome::No
    }
}

fn resolve_ip(
    target: &Target,
    state: &mut ResolveState,
    source: bool,
    allow: bool,
) -> Result<Option<IpAddr>, ()> {
    if source {
        return Ok(target.source_ip);
    }
    if let Some(ip) = target.ip {
        return Ok(Some(ip));
    }
    if let Some(ip) = state.ip {
        return Ok(Some(ip));
    }
    if !allow || target.host.is_empty() {
        return Ok(None);
    }
    if state.lookup.resolved {
        state.ip = state.lookup.ip;
        return Ok(state.ip);
    }
    Err(())
}

impl CompiledMatcher {
    fn matches_state(
        &self,
        target: &Target,
        state: &mut ResolveState,
        set: &RuleSet,
        allow_resolve: bool,
    ) -> Outcome {
        let hit = match self {
            CompiledMatcher::Domain(value) => target.rule_host() == value,
            CompiledMatcher::DomainSuffix(value) => {
                let host = target.rule_host();
                host == value || host.strip_suffix(value).is_some_and(|prefix| prefix.ends_with('.'))
            }
            CompiledMatcher::DomainKeyword(value) => target.rule_host().contains(value),
            CompiledMatcher::DomainRegex(regex) => regex.is_match(target.rule_host()),
            CompiledMatcher::DomainWildcard(pattern) => wildcard_match::<false>(pattern, target.rule_host()),
            CompiledMatcher::GeoSite(matcher) => matcher.domain(target.rule_host()),
            CompiledMatcher::GeoIp { matcher, source } => {
                let ip = match resolve_ip(target, state, *source, allow_resolve) {
                    Ok(ip) => ip,
                    Err(()) => return Outcome::Resolve,
                };
                ip.is_some_and(|ip| matcher.matches(ip))
            }
            CompiledMatcher::IpAsn {
                asn,
                source,
                db,
            } => {
                let ip = match resolve_ip(target, state, *source, allow_resolve) {
                    Ok(ip) => ip,
                    Err(()) => return Outcome::Resolve,
                };
                let Some(ip) = ip else {
                    return Outcome::No;
                };
                db.matches_asn(ip, asn)
            }
            CompiledMatcher::IpCidr { net, source } => {
                let ip = match resolve_ip(target, state, *source, allow_resolve) {
                    Ok(ip) => ip,
                    Err(()) => return Outcome::Resolve,
                };
                ip.is_some_and(|ip| net.contains(ip))
            }
            CompiledMatcher::IpSuffix { net, source } => {
                let ip = match resolve_ip(target, state, *source, allow_resolve) {
                    Ok(ip) => ip,
                    Err(()) => return Outcome::Resolve,
                };
                ip.is_some_and(|ip| ip_suffix_matches(net, ip))
            }
            CompiledMatcher::Port { kind, ranges } => {
                let port = match kind {
                    PortKind::Dst => target.port,
                    PortKind::Src => target.source_port,
                    PortKind::In => target.in_port,
                };
                ranges.is_empty()
                    || ranges
                        .iter()
                        .any(|(start, end)| (*start..=*end).contains(&port))
            }
            CompiledMatcher::Dscp(mask) => *mask & (1 << target.dscp.min(63)) != 0,
            CompiledMatcher::Uid(ranges) => {
                if state.find_process {
                    return Outcome::Process;
                }
                target.uid.is_some_and(|uid| {
                    uid != 0 && ranges.iter().any(|&(start, end)| (start..=end).contains(&uid))
                })
            }
            CompiledMatcher::Network(network) => target.network == Some(*network),
            CompiledMatcher::InType(types) => target
                .in_type
                .is_some_and(|kind| types.contains(&kind)
                    || (matches!(kind, InType::Socks4 | InType::Socks5) && types.contains(&InType::Socks))),
            CompiledMatcher::InName(names) => names.iter().any(|name| name == target.inbound_name()),
            CompiledMatcher::InUser(users) => target.in_user.as_ref()
                .is_some_and(|user| users.contains(user)),
            CompiledMatcher::RematchName(names) => target.rematch_name.as_deref()
                .is_some_and(|name| names.iter().any(|candidate| candidate == name)),
            CompiledMatcher::Process {
                kind,
                pattern,
            } => {
                if state.find_process { return Outcome::Process; }
                let value = match kind {
                    ProcessKind::Name => target.process_name.as_deref(),
                    ProcessKind::Path => target.process_path.as_deref(),
                }.unwrap_or_default();
                match pattern {
                    ProcessPattern::Exact(pattern) => process_eq(pattern, value),
                    ProcessPattern::Regex(regex) => regex.is_match(value),
                }
            }
            CompiledMatcher::ProcessWildcard { kind, pattern } => {
                if state.find_process { return Outcome::Process; }
                let (value, cache) = match kind {
                    ProcessKind::Name => (target.process_name.as_deref(), &mut state.lower_name),
                    ProcessKind::Path => (target.process_path.as_deref(), &mut state.lower_path),
                };
                let value = value.unwrap_or_default();
                if value.is_ascii() {
                    wildcard_match::<true>(pattern, value)
                } else {
                    wildcard_match::<false>(pattern, cache.get_or_insert_with(|| process_lowercase(value)))
                }
            }
            CompiledMatcher::RuleSet { name, source } => {
                let Some(slot) = set.providers.rule_provider(name) else {
                    return Outcome::No;
                };
                let snapshot = slot.snapshot();
                if *source && snapshot.compiled.behavior == RuleBehavior::Classical {
                    // Mihomo swaps source and destination for `src` rule sets
                    // and disables resolution (helper.ResolveIP = nil); the
                    // rule host is unchanged.
                    let swapped = Target {
                        ip: target.source_ip,
                        port: target.source_port,
                        source_ip: target.ip.or(state.ip),
                        source_port: target.port,
                        ..target.clone()
                    };
                    // Neither an active nor a pending destination lookup may
                    // supply a missing source address to a nested matcher.
                    let mut source_state = ResolveState {
                        groups: state.groups,
                        ip: None,
                        lookup: MatchInput { ip: None, resolved: true },
                        find_process: state.find_process,
                        ..ResolveState::default()
                    };
                    return snapshot.compiled.matches_state(
                        &swapped,
                        &mut source_state,
                        set,
                        false,
                        false,
                    );
                }
                return snapshot.compiled.matches_state(
                    target,
                    state,
                    set,
                    allow_resolve,
                    *source,
                );
            }
            CompiledMatcher::And(rules) => {
                for rule in rules {
                    match rule.matches_state(target, state, set, allow_resolve) {
                        Outcome::Yes => {}
                        Outcome::No => return Outcome::No,
                        pending @ (Outcome::Resolve | Outcome::Process) => return pending,
                    }
                }
                return Outcome::Yes;
            }
            CompiledMatcher::Or(rules) => {
                for rule in rules {
                    match rule.matches_state(target, state, set, allow_resolve) {
                        Outcome::Yes => return Outcome::Yes,
                        Outcome::No => {}
                        pending @ (Outcome::Resolve | Outcome::Process) => return pending,
                    }
                }
                return Outcome::No;
            }
            CompiledMatcher::Not(rule) => {
                return match rule.matches_state(target, state, set, allow_resolve) {
                    Outcome::Yes => Outcome::No,
                    Outcome::No => Outcome::Yes,
                    pending @ (Outcome::Resolve | Outcome::Process) => pending,
                };
            }
            CompiledMatcher::Match => true,
            // The list walker descends only after this gate succeeds.
            CompiledMatcher::SubRule { gate, .. } => return gate.matches_state(target, state, set, allow_resolve),
        };
        flag(hit)
    }
}

/// Exact matches and index keys use the same one-to-one simple fold.
fn process_fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    unicode_case_mapping::case_folded(c)
        .and_then(|v| char::from_u32(v.get()))
        .unwrap_or(c)
}

fn process_eq(pattern: &str, value: &str) -> bool {
    // Compare the ASCII prefix without scanning either string twice. The
    // remaining UTF-8 byte lengths can differ even for an equal pair (K, K).
    for (i, (a, b)) in pattern.bytes().zip(value.bytes()).enumerate() {
        if !a.is_ascii() || !b.is_ascii() {
            return pattern[i..].chars().map(process_fold).eq(value[i..].chars().map(process_fold));
        }
        if !a.eq_ignore_ascii_case(&b) {
            return false;
        }
    }
    pattern.len() == value.len()
}
/// The wildcard implementation compares bytes after Go's per-rune ToLower.
/// Lowercasing an entire string would change Greek final sigma in context.
fn process_lowercase(value: &str) -> String {
    value.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

fn wildcard_match<const LOWER_ASCII: bool>(pattern: &str, value: &str) -> bool {
    // Same semantics as the pinned `component/wildcard`: `*` is any run
    // (including empty), `?` exactly one byte, everything else literal.
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let (mut p, mut v) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while v < value.len() {
        let byte = if LOWER_ASCII { value[v].to_ascii_lowercase() } else { value[v] };
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            mark = v;
            p += 1;
        } else if p < pattern.len() && (pattern[p] == b'?' || pattern[p] == byte) {
            p += 1;
            v += 1;
        } else if let Some(star) = star {
            p = star + 1;
            mark += 1;
            v = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// IP-SUFFIX compares the trailing bits of the pattern with the address.
fn ip_suffix_matches(net: &crate::config::ipnet_like::IpNet, ip: IpAddr) -> bool {
    let (pattern, value, width) = match (net.network(), ip) {
        (IpAddr::V4(pattern), IpAddr::V4(value)) => (
            u128::from(u32::from(pattern)),
            u128::from(u32::from(value)),
            32u32,
        ),
        (IpAddr::V6(pattern), IpAddr::V6(value)) => (u128::from(pattern), u128::from(value), 128u32),
        _ => return false,
    };
    let bits = u32::from(net.prefix());
    if bits == 0 {
        return true;
    }
    let mask = if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    };
    (pattern & mask) == (value & mask) && width >= bits
}

fn compile_rule(
    rule: &Rule,
    geodata: &Arc<LiveGeodata>,
    slots: &BTreeMap<String, Arc<RuleProviderSlot>>,
) -> Result<CompiledRule, ConfigError> {
    compile_rule_with_geo(rule, &mut |selector| geodata.bind(selector), slots)
}

fn compile_rule_with_geo(
    rule: &Rule,
    bind: &mut impl FnMut(Selector) -> Result<GeoMatch, ConfigError>,
    slots: &BTreeMap<String, Arc<RuleProviderSlot>>,
) -> Result<CompiledRule, ConfigError> {
    Ok(CompiledRule {
        source: rule.clone(),
        matcher: compile_matcher(&rule.matcher, bind, slots)?,
    })
}

fn compile_matcher(
    matcher: &Matcher,
    bind: &mut impl FnMut(Selector) -> Result<GeoMatch, ConfigError>,
    slots: &BTreeMap<String, Arc<RuleProviderSlot>>,
) -> Result<CompiledMatcher, ConfigError> {
    Ok(match matcher {
        Matcher::Domain(value) => CompiledMatcher::Domain(value.clone()),
        Matcher::DomainSuffix(value) => CompiledMatcher::DomainSuffix(value.clone()),
        Matcher::DomainKeyword(value) => CompiledMatcher::DomainKeyword(value.clone()),
        Matcher::DomainRegex(pattern) => CompiledMatcher::DomainRegex(RuleRegex::compile(pattern)?),
        Matcher::DomainWildcard(pattern) => CompiledMatcher::DomainWildcard(pattern.clone()),
        Matcher::GeoSite(value) => CompiledMatcher::GeoSite(bind(Selector::Site(value.clone()))?),
        Matcher::GeoIp { country, source, .. } => CompiledMatcher::GeoIp {
            matcher: bind(Selector::Country(country.clone()))?,
            source: *source,
        },
        Matcher::IpAsn { asn, source, .. } => {
            let db = bind(Selector::Asn)?;
            CompiledMatcher::IpAsn {
                asn: asn.clone(),
                source: *source,
                db,
            }
        }
        Matcher::IpCidr { net, source, .. } => CompiledMatcher::IpCidr {
            net: *net,
            source: *source,
        },
        Matcher::IpSuffix { net, source, .. } => CompiledMatcher::IpSuffix {
            net: *net,
            source: *source,
        },
        Matcher::Port { kind, ranges } => CompiledMatcher::Port {
            kind: *kind,
            ranges: ranges.clone(),
        },
        Matcher::Dscp { ranges, .. } => {
            let mut mask = if ranges.is_empty() { u64::MAX } else { 0 };
            for &(start, end) in ranges {
                for value in start..=end {
                    mask |= 1 << value;
                }
            }
            CompiledMatcher::Dscp(mask)
        }
        Matcher::Uid { ranges, .. } => CompiledMatcher::Uid(ranges.clone()),
        Matcher::Network(network) => CompiledMatcher::Network(*network),
        Matcher::InType(types) => CompiledMatcher::InType(types.clone()),
        Matcher::InName(payload) => CompiledMatcher::InName(payload.split('/').map(|value| value.trim().to_owned()).collect()),
        Matcher::InUser(payload) => CompiledMatcher::InUser(payload.split('/').map(|value| value.trim().to_owned()).collect()),
        Matcher::RematchName(payload) => CompiledMatcher::RematchName(payload.split('/').map(|value| value.trim().to_owned()).collect()),
        Matcher::Process {
            kind,
            pattern,
            regex,
        } => CompiledMatcher::Process {
            kind: *kind,
            pattern: if *regex {
                ProcessPattern::Regex(RuleRegex::compile(pattern)?)
            } else {
                ProcessPattern::Exact(pattern.clone())
            },
        },
        Matcher::ProcessWildcard { kind, pattern } => CompiledMatcher::ProcessWildcard {
            kind: *kind,
            pattern: process_lowercase(pattern),
        },
        Matcher::RuleSet { name, source, .. } => {
            if !slots.contains_key(name) {
                return Err(ConfigError::ConfigFailed(format!(
                    "RULE-SET references undefined rule-provider '{name}'"
                )));
            }
            CompiledMatcher::RuleSet {
                name: name.clone(),
                source: *source,
            }
        }
        Matcher::SubRule { gate, name } => CompiledMatcher::SubRule {
            gate: Box::new(compile_rule_with_geo(gate, bind, slots)?),
            name: name.clone(),
        },
        Matcher::And(rules) => CompiledMatcher::And(
            rules
                .iter()
                .map(|rule| compile_rule_with_geo(rule, bind, slots))
                .collect::<Result<_, _>>()?,
        ),
        Matcher::Or(rules) => CompiledMatcher::Or(
            rules
                .iter()
                .map(|rule| compile_rule_with_geo(rule, bind, slots))
                .collect::<Result<_, _>>()?,
        ),
        Matcher::Not(rule) => {
            CompiledMatcher::Not(Box::new(compile_rule_with_geo(rule, bind, slots)?))
        }
        Matcher::Match => CompiledMatcher::Match,
    })
}

/// Compile a rule-provider payload into its matcher. Domain/IP payloads are
/// inserted directly; classical payloads are parsed as target-less rules.
pub(crate) fn compile_provider_payload(
    name: &str,
    behavior: crate::config::RuleBehavior,
    payload: &ProviderPayload,
    mut bind: impl FnMut(Selector) -> Result<GeoMatch, ConfigError>,
    slots: &BTreeMap<String, Arc<RuleProviderSlot>>,
) -> Result<CompiledRuleSet, ConfigError> {
    let mut domain = DomainSet::default();
    let mut cidr = Vec::new();
    let mut classical = Vec::new();
    match behavior {
        crate::config::RuleBehavior::Domain => {
            // Mihomo skips invalid domains. A slash is never a domain label.
            domain = DomainSet::new(payload.entries.iter()
                .filter(|entry| !entry.contains('/'))
                .map(|entry| DomainPattern::parse(entry)));
        }
        crate::config::RuleBehavior::IpCidr => {
            for entry in &payload.entries {
                if let Ok(net) = entry.parse::<crate::config::ipnet_like::IpNet>() {
                    cidr.push(net);
                }
            }
        }
        crate::config::RuleBehavior::Classical => {
            classical.reserve_exact(payload.entries.len());
            let names = slots.keys().cloned().collect::<std::collections::BTreeSet<_>>();
            for entry in &payload.entries {
                let rule = parse_provider_rule(name, entry, &names)?;
                classical.push(compile_rule_with_geo(&rule, &mut bind, slots)?);
            }
        }
    }
    let count = match behavior {
        crate::config::RuleBehavior::Domain => domain.len(),
        crate::config::RuleBehavior::IpCidr => cidr.len(),
        crate::config::RuleBehavior::Classical => {
            payload.indexed.as_ref().map_or(classical.len(), |index| index.count)
        }
    };
    Ok(CompiledRuleSet {
        behavior,
        domain,
        count: payload.mrs.as_ref().map_or(count, |mrs| mrs.count),
        cidr_ranges: (cidr.len() >= 32).then(|| Box::new(GeoIpRanges::from_networks(&cidr))),
        cidr,
        classical,
        indexed: payload.indexed.clone(),
        mrs: payload.mrs.clone(),
    })
}

pub(crate) fn parse_provider_rule(
    name: &str,
    entry: &str,
    providers: &std::collections::BTreeSet<String>,
) -> Result<Rule, ConfigError> {
    let rule = crate::config::parse_rule_without_target_in(entry, providers).map_err(|error| {
        ConfigError::Unsupported(format!("rule-provider '{name}' entry {entry:?}: {error}"))
    })?;
    if matches!(rule.matcher, Matcher::Match) {
        return Err(ConfigError::Unsupported(format!(
            "rule-provider '{name}' entry {entry:?}: MATCH is not allowed in a classical rule-provider"
        )));
    }
    Ok(rule)
}

/// Provider state held behind an `RwLock`; an update swaps the `Arc` and the
/// previous snapshot stays alive until every session holding it drops.
#[derive(Debug)]
pub struct RuleProviderSnapshot {
    pub generation: u64,
    pub payload: ProviderPayload,
    pub compiled: Arc<CompiledRuleSet>,
    /// When this generation was read (pinned `Provider.UpdatedAt`).
    pub updated_at: std::time::SystemTime,
}

/// One rule provider slot addressed by `RULE-SET`.
#[derive(Debug)]
pub struct RuleProviderSlot {
    pub name: String,
    pub config: crate::config::RuleProviderConfig,
    state: RwLock<Arc<RuleProviderSnapshot>>,
}

impl RuleProviderSlot {
    pub(crate) fn new(
        name: String,
        config: crate::config::RuleProviderConfig,
        snapshot: RuleProviderSnapshot,
    ) -> Arc<Self> {
        Arc::new(RuleProviderSlot {
            name,
            config,
            state: RwLock::new(Arc::new(snapshot)),
        })
    }

    pub fn snapshot(&self) -> Arc<RuleProviderSnapshot> {
        self.state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn replace(&self, snapshot: RuleProviderSnapshot) -> Arc<RuleProviderSnapshot> {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let old = std::mem::replace(&mut *state, Arc::new(snapshot));
        old
    }

    /// Swaps in a new snapshot and returns the generation it was stamped with.
    /// The `+1` happens under the write lock so two concurrent updates of the
    /// same provider cannot both derive the same generation.
    pub(crate) fn replace_next(&self, mut snapshot: RuleProviderSnapshot) -> u64 {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let generation = state.generation + 1;
        snapshot.generation = generation;
        *state = Arc::new(snapshot);
        generation
    }
}

#[cfg(test)]
mod hit_stat_tests {
    use super::*;
    use crate::config::load_config;

    fn compile_sample(yaml: &str) -> Arc<RuleSet> {
        let loaded = load_config(yaml, "hit-stat-test.yaml").unwrap();
        let dir = std::env::temp_dir();
        let tls = Arc::new(crate::outbound::tls::ClientTls::new(&[]));
        let prepared = crate::provider::prepare(&loaded.config, &dir, &tls).unwrap();
        let providers = crate::provider::finish(
            &loaded.config,
            prepared,
            Arc::new(crate::geodata::Geodata::default()),
            &dir,
            tls,
        )
        .unwrap();
        RuleSet::compile(&loaded.config, providers).unwrap()
    }

    #[test]
    fn hit_stat_layout_is_compact_and_zero_initialized() {
        assert_eq!(std::mem::size_of::<RuleHitStat>(), 16);
        let rules = compile_sample(
            "rules:\n  - DOMAIN,a.example,DIRECT\n  - DOMAIN,b.example,REJECT\n  - MATCH,DIRECT\n",
        );
        assert_eq!(rules.rule_count(), 3);
        for index in 0..rules.rule_count() {
            assert_eq!(rules.hit_stat(index), RuleHitSnapshot::default());
        }
        // Out-of-bounds and fallthrough sentinel must not panic or mutate valid rules.
        rules.record_hit(usize::MAX);
        rules.record_hit(99);
        assert_eq!(rules.hit_stat(usize::MAX), RuleHitSnapshot::default());
        assert_eq!(rules.hit_stat(0), RuleHitSnapshot::default());
    }

    #[test]
    fn preview_evaluation_does_not_increment_hit_stats() {
        let rules = compile_sample(
            "rules:\n  - DOMAIN,a.example,DIRECT\n  - MATCH,DIRECT\n",
        );
        let target = Target::new("a.example", None);
        let found = rules.evaluate(&target);
        assert_eq!(found.index, 0);
        let step = rules.evaluate_step(&target, MatchInput::default(), 0);
        assert!(matches!(step, MatchStep::Matched(m) if m.index == 0));
        assert_eq!(rules.hit_stat(0), RuleHitSnapshot::default());
        assert_eq!(rules.hit_stat(1), RuleHitSnapshot::default());
    }

    #[test]
    fn public_sub_rule_matches_own_the_gate_and_the_selected_action() {
        let yaml = "sub-rules:\n  child: ['MATCH,REJECT']\nrules: ['SUB-RULE,(NETWORK,TCP),child']\n";
        let target = Target::new("a.example", None).with_network(NetworkKind::Tcp);
        let decision = {
            let rules = compile_sample(yaml);
            let borrowed = rules.evaluate_preview(&target, None);
            assert!(std::ptr::eq(borrowed.rule, &rules.rules[0].source));
            let owned = rules.evaluate(&target);
            assert_eq!(owned.action, Action::Reject);
            assert_eq!(owned.rule.action, owned.action);
            assert_eq!(rules.evaluate_step(&target, MatchInput::default(), 0), MatchStep::Matched(owned.clone()));
            owned
        };
        let config = load_config(yaml, "gate.yaml").unwrap().config;
        assert_eq!(decision.label(&config), "SUB-RULE,(NETWORK,TCP),child -> REJECT");
        assert_eq!(RuleSet::fallthrough_match().label(&config), "MATCH -> DIRECT");
    }

    #[test]
    fn process_lookup_eligibility_includes_nested_rules_and_updatable_providers() {
        for (yaml, expected) in [
            ("rules: ['DOMAIN,example.test,DIRECT','MATCH,REJECT']", false),
            #[cfg(any(target_os = "linux", target_os = "android"))]
            ("rules: ['UID,1001,REJECT']", true),
            ("rules: ['NOT,((PROCESS-NAME,Example)),REJECT']", true),
            ("rules: ['AND,((NETWORK,UDP),(PROCESS-PATH-WILDCARD,/apps/*)),REJECT']", true),
            ("rules: ['SUB-RULE,(PROCESS-NAME,tool),inner']\nsub-rules: {inner: ['MATCH,DIRECT']}", true),
            ("rules: ['SUB-RULE,(NETWORK,UDP),inner']\nsub-rules: {inner: ['PROCESS-NAME-REGEX,abc,DIRECT']}", true),
            ("rule-providers: {p: {type: inline, behavior: classical, payload: ['DOMAIN,a.test']}}\nrules: ['RULE-SET,p,DIRECT']", true),
            ("rule-providers: {p: {type: inline, behavior: domain, payload: ['a.test']}}\nrules: ['RULE-SET,p,DIRECT']", false),
        ] {
            assert_eq!(compile_sample(yaml).may_match_process, expected, "{yaml}");
        }
    }

    #[test]
    fn indexed_networks_and_ports_preserve_order_and_lazy_dns_at_every_start() {
        use std::fmt::Write;
        let mut yaml = String::from(concat!(
            "sub-rules:\n  nested: ['IP-CIDR,203.0.113.0/24,REJECT']\nrules:\n",
            "  - IP-CIDR,192.0.2.0/24,REJECT,no-resolve\n",
            "  - SUB-RULE,(NETWORK,UDP),nested\n",
            "  - IP-CIDR,192.0.2.1/24,PASS,no-resolve\n",
            "  - AND,((IP-CIDR,203.0.113.0/24),(NETWORK,TCP)),DIRECT\n",
            "  - IP-CIDR,192.0.2.2/24,DIRECT,no-resolve\n",
            "  - PROCESS-NAME,Agent,REJECT\n",
            "  - IP-CIDR,198.51.100.1/24,DIRECT\n",
            "  - IP-CIDR,192.0.2.20/24,REJECT,no-resolve\n",
            "  - SRC-IP-CIDR,10.0.0.1/8,REJECT\n",
            "  - IP-CIDR6,2001:db8::9/48,PASS\n",
            "  - SRC-IP-CIDR,2001:db8:1::/48,DIRECT\n",
            "  - IP-CIDR6,2001:db8::7/128,DIRECT,no-resolve\n",
            "  - DST-PORT,1-13/65535/443,REJECT\n",
            "  - SRC-PORT,40000-49999,PASS\n",
            "  - IN-PORT,7900/7890,DIRECT\n",
            "  - DST-PORT,9-16,DIRECT\n",
        ));
        for n in 0..80 {
            writeln!(yaml, "  - IP-CIDR,172.16.{n}.1/24,REJECT,no-resolve").unwrap();
            writeln!(yaml, "  - DST-PORT,{},DIRECT", 50100 + n).unwrap();
        }
        yaml.push_str(concat!(
            "  - DST-PORT,50179,REJECT\n",
            "  - IP-CIDR,0.0.0.0/0,REJECT\n",
            "  - IP-CIDR6,::/0,DIRECT\n",
            "  - MATCH,REJECT\n",
        ));
        let indexed = compile_sample(&yaml);
        let mut linear = compile_sample(&yaml);
        assert!(Arc::get_mut(&mut linear).unwrap().index.take().is_some());
        let local = IpAddr::from([192, 0, 2, 7]);
        for target in [
            Target::new("host.test", None).with_network(NetworkKind::Udp),
            Target::new("host.test", None).with_process(Some("agent"), None),
            Target::new("host.test", None).with_network(NetworkKind::Tcp).with_port(9),
            Target::new("", None).with_source(IpAddr::from([10, 1, 2, 3]), 41000),
            Target::new("172.16.79.5", None).with_port(50179),
            Target::new("2001:db8::7", None).with_port(65535),
            Target::new("192.0.2.7", None).with_source("2001:db8:1::f".parse().unwrap(), 40400),
            Target::new("2001:db8:2::1", None).with_inbound(7890, InType::Socks5),
            Target::new("255.255.255.255", None).with_port(13),
        ] {
            for input in [
                MatchInput::default(),
                MatchInput { ip: Some(local), resolved: false },
                MatchInput { ip: Some(local), resolved: true },
                MatchInput { ip: Some("2001:db8::7".parse().unwrap()), resolved: true },
                MatchInput { ip: None, resolved: true },
            ] {
                for start in 0..=indexed.rules.len() {
                    assert_eq!(
                        indexed.evaluate_step(&target, input, start),
                        linear.evaluate_step(&target, input, start),
                        "start={start} {target:?} {input:?}",
                    );
                }
            }
        }
    }

    #[test]
    fn domain_positions_survive_growth_duplicates_and_pass_rules() {
        use std::fmt::Write;
        let mut yaml = String::from("rules:\n");
        for n in 0..2048 {
            writeln!(yaml, "  - DOMAIN,d{n}.test,PASS").unwrap();
            writeln!(yaml, "  - DOMAIN-SUFFIX,d{n}.test,PASS").unwrap();
            writeln!(yaml, "  - DOMAIN,d{n}.test,REJECT").unwrap();
            writeln!(yaml, "  - DOMAIN-SUFFIX,d{n}.test,DIRECT").unwrap();
        }
        let rules = compile_sample(&yaml);
        assert!(rules.index.is_some());
        for n in 0..2048 {
            for (prefix, expected) in [("", 2), ("x.", 3)] {
                let target = Target::new(&format!("{prefix}d{n}.test"), None);
                let step = rules.evaluate_with_process(&target, MatchInput::default(), 0, false, None);
                let RuleStep::Matched(found) = step else { panic!("missing match for {target:?}") };
                assert_eq!(found.index, 4 * n + expected);
            }
        }
    }

    #[test]
    fn indexed_process_and_domain_rules_agree_with_a_linear_scan_at_every_start() {
        use std::fmt::Write;
        let mut yaml = String::from("rules:\n  - DOMAIN-SUFFIX,early.test,DIRECT\n");
        for n in 0..80 {
            writeln!(yaml, "  - PROCESS-NAME,Helper{n:03}.exe,REJECT").unwrap();
        }
        let long = "x".repeat(300);
        yaml.push_str(concat!(
            "  - PROCESS-NAME,Kelvin,REJECT\n",
            "  - DOMAIN,early.test,REJECT\n",
            "  - IP-CIDR,192.0.2.0/24,REJECT\n",
            "  - PROCESS-NAME,KELVIN,DIRECT\n",
            "  - PROCESS-PATH,/Apps/Σ,PASS\n",
            "  - PROCESS-NAME-WILDCARD,Other*,REJECT\n",
            "  - PROCESS-PATH,/apps/ς,DIRECT\n",
            "  - PROCESS-NAME,ẞ,REJECT\n",
        ));
        writeln!(yaml, "  - PROCESS-PATH,/{long}/End,REJECT\n  - MATCH,DIRECT").unwrap();
        let indexed = compile_sample(&yaml);
        let mut linear = compile_sample(&yaml);
        assert!(Arc::get_mut(&mut linear).unwrap().index.take().is_some());
        let evaluate = |rules: &RuleSet, target: &Target, input, start, lookup| {
            match rules.evaluate_with_process(target, input, start, lookup, None) {
                RuleStep::NeedResolve => MatchStep::NeedResolve,
                RuleStep::NeedProcess => MatchStep::NeedProcess,
                RuleStep::Fallthrough => MatchStep::Fallthrough,
                RuleStep::Matched(hit) => MatchStep::Matched(hit.into_owned()),
            }
        };
        for target in [
            Target::new("early.test", None),
            Target::new("host.early.test", None).with_process(Some("helper079.EXE"), None),
            Target::new("other.test", None).with_process(Some("KELVIN"), Some("/apps/σ")),
            Target::new("other.test", None).with_process(Some("kelvin"), None),
            Target::new("other.test", None).with_process(Some("ß"), Some("/apps/Σ")),
            Target::new("other.test", None).with_process(Some("OtherApp"), Some("/apps/ς")),
            Target::new("other.test", None).with_process(None, Some(&format!("/{long}/end"))),
        ] {
            for lookup in [false, true] {
                for resolved in [false, true] {
                    let input = MatchInput { ip: None, resolved };
                    for start in 0..=indexed.rules.len() {
                        assert_eq!(
                            evaluate(&indexed, &target, input, start, lookup),
                            evaluate(&linear, &target, input, start, lookup),
                            "start={start} lookup={lookup} resolved={resolved} {target:?}",
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn process_rules_distinguish_simple_case_folding_from_lowercase_wildcards() {
        // Compare PROCESS-NAME and PROCESS-PATH-WILDCARD on the same input.
        // The latter compares UTF-8 bytes after lowercasing each code point.
        let mut mismatches = Vec::new();
        for (pattern, value, exact, wildcard) in [
            ("ÉDITEUR", "éditeur", true, true),
            ("*ÉDITEUR.???", "monÉditeur.exe", false, true),
            ("*/编辑器/Ap?.EXE", "C:/目录/编辑器/App.exe", false, true),
            ("ΟΣ", "ος", true, false),
            ("straße", "STRASSE", false, false),
            ("ß", "ẞ", true, true),
            ("İ", "i", false, true),
            ("ı", "I", false, false),
            ("K", "K", true, true),
            ("ſoft", "SOFT", true, false),
            ("*suffix", "*prefix-suffix", false, true),
            ("?", "中", false, false),
            ("???", "中", false, true),
        ] {
            let rules = compile_sample(&format!(
                "rules: ['PROCESS-NAME,{pattern},REJECT', 'PROCESS-PATH-WILDCARD,{pattern},REJECT']\n"
            ));
            let name = Target::new("", None).with_process(Some(value), None);
            let path = Target::new("", None).with_process(None, Some(value));
            let actual = (rules.evaluate(&name).index == 0, rules.evaluate(&path).index == 1);
            if actual != (exact, wildcard) {
                mismatches.push((pattern, value, actual));
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }

    #[test]
    fn concurrent_record_hit_is_exact_and_sets_timestamp() {
        let rules = compile_sample(
            "rules:\n  - DOMAIN,a.example,DIRECT\n  - DOMAIN,b.example,REJECT\n",
        );
        let threads = 8usize;
        let per_thread = 2_000u64;
        std::thread::scope(|scope| {
            for t in 0..threads {
                let rules = Arc::clone(&rules);
                scope.spawn(move || {
                    for i in 0..per_thread {
                        rules.record_hit(0);
                        if (i as usize + t) % 2 == 0 {
                            rules.record_hit(1);
                        }
                    }
                });
            }
        });
        let first = rules.hit_stat(0);
        let second = rules.hit_stat(1);
        assert_eq!(first.hit_count, threads as u64 * per_thread);
        assert!(first.last_hit_ms > 0);
        assert_eq!(second.hit_count, threads as u64 * per_thread / 2);
        assert!(second.last_hit_ms > 0);
    }
}
