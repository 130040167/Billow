//! Process lineage tracking, tombstone bridging, CLI/Job session attribution
//! and bounded process-tree snapshots (R2, R3, R6, R10).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lru::LruCache;
use serde::{Deserialize, Serialize};

/// Hard cap on root trees in a [`ProcessTreeSnapshot`].
pub const MAX_PROCESS_TREES: usize = 128;
/// Hard cap on total nodes across all trees in a [`ProcessTreeSnapshot`].
pub const MAX_PROCESS_TREE_NODES: usize = 512;
/// Maximum number of tombstone records retained for exited intermediate launchers.
pub const MAX_TOMBSTONE_ENTRIES: usize = 2048;
/// Retention window for exited parent tombstones.
pub const TOMBSTONE_TTL: Duration = Duration::from_secs(600);
/// Maximum ancestor chain depth walked during attribution (cycle guard).
pub const MAX_LINEAGE_DEPTH: usize = 32;
/// Maximum top recent domains emitted per process node.
pub const MAX_TOP_DOMAINS: usize = 5;
/// Maximum distinct domains tracked per process node in memory.
const MAX_TRACKED_DOMAINS_PER_PROCESS: usize = 32;
/// Maximum live process metadata records retained in the observation cache.
const MAX_LIVE_CACHE_ENTRIES: usize = 4096;

/// Stable identity of one OS process instance, resilient to PID reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcessKey {
    pub pid: u32,
    pub creation_time: u64,
}

/// Rich process metadata collected at connection attribution time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessMetadata {
    pub pid: u32,
    pub creation_time: u64,
    pub ppid: Option<u32>,
    pub name: Option<String>,
    pub image_path: Option<String>,
    #[serde(skip_serializing)]
    pub cmdline: Option<String>,
    pub redacted_cmdline: Option<String>,
    pub cwd: Option<String>,
    pub msix_package_family: Option<String>,
    pub uid: Option<u32>,
}

impl ProcessMetadata {
    pub fn key(&self) -> ProcessKey {
        ProcessKey {
            pid: self.pid,
            creation_time: self.creation_time,
        }
    }

    pub fn display_name(&self) -> String {
        if let Some(name) = &self.name {
            if !name.is_empty() {
                return name.clone();
            }
        }
        if let Some(path) = &self.image_path {
            if let Some(file) = std::path::Path::new(path).file_name() {
                let s = file.to_string_lossy();
                if !s.is_empty() {
                    return s.into_owned();
                }
            }
            if !path.is_empty() {
                return path.clone();
            }
        }
        format!("pid:{}", self.pid)
    }

    pub fn to_lineage_node(&self, tombstone: bool) -> LineageNode {
        LineageNode {
            pid: self.pid,
            creation_time: self.creation_time,
            ppid: self.ppid,
            name: self.display_name(),
            image_path: self.image_path.clone(),
            redacted_cmdline: self
                .redacted_cmdline
                .clone()
                .or_else(|| self.cmdline.as_deref().map(redact_cmdline)),
            cwd: self.cwd.clone(),
            msix_package_family: self.msix_package_family.clone(),
            tombstone,
        }
    }
}

/// How a connection's process attribution matched a rule or session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchOrigin {
    Direct,
    Parent,
    Tombstone,
    Job,
    Cli,
    Shim,
    #[default]
    Default,
}

impl MatchOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Parent => "parent",
            Self::Tombstone => "tombstone",
            Self::Job => "job",
            Self::Cli => "cli",
            Self::Shim => "shim",
            Self::Default => "default",
        }
    }
}

/// One node in a connection's process ancestry chain (leaf -> ... -> root).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineageNode {
    pub pid: u32,
    pub creation_time: u64,
    pub ppid: Option<u32>,
    pub name: String,
    pub image_path: Option<String>,
    pub redacted_cmdline: Option<String>,
    pub cwd: Option<String>,
    pub msix_package_family: Option<String>,
    pub tombstone: bool,
}

/// Resolved process ancestry and session/job adjudication for one flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessLineage {
    pub chain: Vec<LineageNode>,
    pub origin: MatchOrigin,
    pub matched_rule_id: Option<String>,
    pub session_id: Option<String>,
    pub job_id: Option<String>,
    pub target: Option<String>,
    pub strict: bool,
    pub allow_quic: Option<bool>,
}

/// Registered CLI (`billow run`) / Shim / Windows Job session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliSession {
    pub session_id: String,
    pub root_pid: u32,
    #[serde(default)]
    pub root_creation_time: u64,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub origin: MatchOrigin,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub fail_closed: bool,
    #[serde(default)]
    pub allow_quic: bool,
    #[serde(default = "default_true")]
    pub inherit_children: bool,
    #[serde(default)]
    pub bypass_tailscale: bool,
    #[serde(default)]
    pub bypass_lan: bool,
    #[serde(default)]
    pub rule_id: Option<String>,
    #[serde(default = "now_unix_ms")]
    pub created_at_ms: u64,
}

fn default_true() -> bool {
    true
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One node in the bounded process-tree snapshot (`GET /billow/process-tree`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessTreeNode {
    pub pid: u32,
    pub creation_time: u64,
    pub ppid: Option<u32>,
    pub name: String,
    pub image_path: Option<String>,
    pub redacted_cmdline: Option<String>,
    pub cwd: Option<String>,
    pub msix_package_family: Option<String>,
    pub tombstone: bool,
    pub origin: MatchOrigin,
    pub rule_id: Option<String>,
    pub target: Option<String>,
    pub session_id: Option<String>,
    pub active_connections: u32,
    pub top_domains: Vec<(String, u64)>,
    pub children: Vec<ProcessTreeNode>,
}

/// Bounded forest snapshot of active and tombstone-bridged processes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessTreeSnapshot {
    pub trees: Vec<ProcessTreeNode>,
    pub total_trees: usize,
    pub total_nodes: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
struct LiveEntry {
    meta: ProcessMetadata,
    last_seen: Instant,
    rule_id: Option<String>,
    target: Option<String>,
    origin: MatchOrigin,
    session_id: Option<String>,
    job_id: Option<String>,
}

#[derive(Debug, Clone)]
struct TombstoneEntry {
    meta: ProcessMetadata,
    exited_at: Instant,
    rule_id: Option<String>,
    target: Option<String>,
    origin: MatchOrigin,
    session_id: Option<String>,
    job_id: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct ActivityEntry {
    active_connections: u32,
    domains: HashMap<String, u64>,
}

struct TrackerState {
    live: LruCache<u32, LiveEntry>,
    tombstones: LruCache<ProcessKey, TombstoneEntry>,
    sessions: HashMap<String, CliSession>,
    activity: HashMap<ProcessKey, ActivityEntry>,
}

impl Default for TrackerState {
    fn default() -> Self {
        Self {
            live: LruCache::new(NonZeroUsize::new(MAX_LIVE_CACHE_ENTRIES).unwrap()),
            tombstones: LruCache::new(NonZeroUsize::new(MAX_TOMBSTONE_ENTRIES).unwrap()),
            sessions: HashMap::new(),
            activity: HashMap::new(),
        }
    }
}

/// Thread-safe process lineage, tombstone, session and activity tracker.
pub struct ProcessLineageTracker {
    state: Mutex<TrackerState>,
    tombstone_ttl: Duration,
}

impl Default for ProcessLineageTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessLineageTracker {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(TrackerState::default()),
            tombstone_ttl: TOMBSTONE_TTL,
        }
    }

    #[cfg(test)]
    fn with_tombstone_ttl(ttl: Duration) -> Self {
        Self {
            state: Mutex::new(TrackerState::default()),
            tombstone_ttl: ttl,
        }
    }

    /// Observe a live process and refresh its metadata in the cache.
    /// If the PID was previously occupied by an older process instance (lower
    /// `creation_time`), the older instance is preserved as a tombstone first
    /// unless a newer PID reused the slot.
    pub fn observe_live(&self, meta: ProcessMetadata) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::insert_live_locked(&mut state, meta, now);
    }

    fn insert_live_locked(state: &mut TrackerState, mut meta: ProcessMetadata, now: Instant) {
        if meta.redacted_cmdline.is_none() {
            meta.redacted_cmdline = meta.cmdline.as_deref().map(redact_cmdline);
        }
        let pid = meta.pid;
        let promote_existing = match state.live.get_mut(&pid) {
            Some(existing)
                if existing.meta.creation_time == meta.creation_time
                    || meta.creation_time == 0
                    || existing.meta.creation_time == 0 =>
            {
                if meta.creation_time == 0 {
                    meta.creation_time = existing.meta.creation_time;
                }
                existing.meta = meta;
                existing.last_seen = now;
                return;
            }
            Some(existing) if existing.meta.creation_time > meta.creation_time => {
                // Out-of-order observation of an older exited process after PID
                // reuse: keep the newer live process and preserve the older
                // instance in the tombstone cache if absent.
                let old_key = meta.key();
                if state.tombstones.peek(&old_key).is_none() {
                    state.tombstones.put(
                        old_key,
                        TombstoneEntry {
                            meta,
                            exited_at: now,
                            rule_id: None,
                            target: None,
                            origin: MatchOrigin::Default,
                            session_id: None,
                            job_id: None,
                        },
                    );
                }
                return;
            }
            Some(_) => true,
            None => false,
        };
        if promote_existing {
            Self::promote_to_tombstone_locked(state, pid, now);
        }
        state.live.put(
            pid,
            LiveEntry {
                meta,
                last_seen: now,
                rule_id: None,
                target: None,
                origin: MatchOrigin::Default,
                session_id: None,
                job_id: None,
            },
        );
    }

    /// Explicitly mark a process as exited, moving it into the tombstone cache
    /// so surviving descendants continue inheriting its lineage & rule.
    pub fn mark_exited(&self, pid: u32) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::promote_to_tombstone_locked(&mut state, pid, now);
    }

    fn promote_to_tombstone_locked(state: &mut TrackerState, pid: u32, now: Instant) {
        if let Some(entry) = state.live.pop(&pid) {
            let key = entry.meta.key();
            state.tombstones.put(
                key,
                TombstoneEntry {
                    meta: entry.meta,
                    exited_at: now,
                    rule_id: entry.rule_id,
                    target: entry.target,
                    origin: entry.origin,
                    session_id: entry.session_id,
                    job_id: entry.job_id,
                },
            );
        }
    }

    /// Record the resolved rule/target/origin for an observed process so
    /// descendants (including across tombstone bridges) can inherit it.
    pub fn record_rule_match(
        &self,
        key: ProcessKey,
        rule_id: Option<String>,
        target: Option<String>,
        origin: MatchOrigin,
        session_id: Option<String>,
        job_id: Option<String>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.live.get_mut(&key.pid) {
            if entry.meta.creation_time == key.creation_time || key.creation_time == 0 {
                entry.rule_id = rule_id;
                entry.target = target;
                entry.origin = origin;
                entry.session_id = session_id;
                entry.job_id = job_id;
                return;
            }
        }
        if let Some(entry) = state.tombstones.get_mut(&key) {
            entry.rule_id = rule_id;
            entry.target = target;
            entry.origin = origin;
            entry.session_id = session_id;
            entry.job_id = job_id;
            return;
        }
        if key.creation_time == 0 {
            let latest_key = state
                .tombstones
                .iter()
                .filter(|(k, _)| k.pid == key.pid)
                .map(|(&k, _)| k)
                .max_by_key(|k| k.creation_time);
            if let Some(tomb_key) = latest_key {
                if let Some(entry) = state.tombstones.get_mut(&tomb_key) {
                    entry.rule_id = rule_id;
                    entry.target = target;
                    entry.origin = origin;
                    entry.session_id = session_id;
                    entry.job_id = job_id;
                }
            }
        }
    }

    /// Register or update a CLI / Shim / Job session.
    pub fn register_session(&self, mut session: CliSession) {
        if matches!(session.origin, MatchOrigin::Default) {
            session.origin = if session.job_id.is_some() {
                MatchOrigin::Job
            } else {
                MatchOrigin::Cli
            };
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sessions.insert(session.session_id.clone(), session);
    }

    /// Unregister a CLI / Shim / Job session by ID.
    pub fn unregister_session(&self, session_id: &str) -> Option<CliSession> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sessions.remove(session_id)
    }

    /// Snapshot all currently registered sessions.
    pub fn list_sessions(&self) -> Vec<CliSession> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<_> = state.sessions.values().cloned().collect();
        list.sort_by(|a, b| a.created_at_ms.cmp(&b.created_at_ms).then_with(|| a.session_id.cmp(&b.session_id)));
        list
    }

    /// Look up the highest-priority session for a process and its resolved chain.
    pub fn matching_session_for_lineage(
        &self,
        lineage: &ProcessLineage,
    ) -> Option<CliSession> {
        let id = lineage.session_id.as_deref()?;
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sessions.get(id).cloned()
    }

    /// Record an active connection and optional destination domain for a process.
    pub fn record_connection(
        &self,
        key: ProcessKey,
        domain: Option<&str>,
        rule_id: Option<&str>,
        target: Option<&str>,
        origin: MatchOrigin,
        session_id: Option<&str>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state.live.get_mut(&key.pid) {
            if entry.meta.creation_time == key.creation_time || key.creation_time == 0 {
                if let Some(rule_id) = rule_id {
                    entry.rule_id = Some(rule_id.to_owned());
                }
                if let Some(target) = target {
                    entry.target = Some(target.to_owned());
                }
                if origin != MatchOrigin::Default {
                    entry.origin = origin;
                }
                if let Some(session_id) = session_id {
                    entry.session_id = Some(session_id.to_owned());
                }
            }
        }
        let act = state.activity.entry(key).or_default();
        act.active_connections = act.active_connections.saturating_add(1);
        if let Some(domain) = domain.filter(|d| !d.is_empty()) {
            let lower = domain.to_ascii_lowercase();
            if let Some(count) = act.domains.get_mut(&lower) {
                *count = count.saturating_add(1);
            } else if act.domains.len() < MAX_TRACKED_DOMAINS_PER_PROCESS {
                act.domains.insert(lower, 1);
            } else if let Some(min_key) = act
                .domains
                .iter()
                .min_by_key(|(_, c)| **c)
                .map(|(k, _)| k.clone())
            {
                if act.domains.get(&min_key).copied().unwrap_or(0) <= 1 {
                    act.domains.remove(&min_key);
                    act.domains.insert(lower, 1);
                }
            }
        }
    }

    /// Decrement active connection count for a closed connection.
    pub fn release_connection(&self, key: ProcessKey) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(act) = state.activity.get_mut(&key) {
            act.active_connections = act.active_connections.saturating_sub(1);
        }
    }

    /// Resolve full ancestry, tombstone bridging, and Job/CLI/Shim session
    /// priority adjudication using the host platform's process metadata reader.
    pub fn resolve_lineage(&self, leaf: ProcessMetadata) -> ProcessLineage {
        self.resolve_lineage_with(
            leaf,
            |pid| super::collect_metadata(pid),
            |pid, job_id| super::is_process_in_job(pid, job_id),
        )
    }

    /// Deterministic lineage resolver accepting injectable OS lookups (used by
    /// both production and unit tests).
    pub fn resolve_lineage_with<F, J>(
        &self,
        leaf: ProcessMetadata,
        mut lookup_parent: F,
        mut in_job: J,
    ) -> ProcessLineage
    where
        F: FnMut(u32) -> Option<ProcessMetadata>,
        J: FnMut(u32, &str) -> bool,
    {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_expired_tombstones_locked(&mut state, now, self.tombstone_ttl);
        Self::insert_live_locked(&mut state, leaf.clone(), now);

        let mut chain = Vec::with_capacity(8);
        let mut visited = HashSet::new();
        visited.insert(leaf.pid);
        chain.push(leaf.to_lineage_node(false));

        let mut current_ppid = leaf.ppid;
        let mut child_creation_time = leaf.creation_time;
        let mut inherited_rule: Option<(String, Option<String>, MatchOrigin, Option<String>, Option<String>)> = None;

        // Walk upward to root (bounded to MAX_LINEAGE_DEPTH, cycle-protected).
        while let Some(ppid) = current_ppid {
            if ppid == 0 || chain.len() >= MAX_LINEAGE_DEPTH || !visited.insert(ppid) {
                break;
            }
            let live_parent = lookup_parent(ppid).filter(|parent| {
                // Guard against PID reuse: a genuine parent cannot have been
                // created strictly after its child.
                parent.creation_time == 0
                    || child_creation_time == 0
                    || parent.creation_time <= child_creation_time
            });
            if let Some(parent) = live_parent {
                Self::insert_live_locked(&mut state, parent.clone(), now);
                if inherited_rule.is_none() {
                    if let Some(entry) = state.live.get(&ppid) {
                        if let Some(rule_id) = &entry.rule_id {
                            inherited_rule = Some((
                                rule_id.clone(),
                                entry.target.clone(),
                                MatchOrigin::Parent,
                                entry.session_id.clone(),
                                entry.job_id.clone(),
                            ));
                        }
                    }
                }
                current_ppid = parent.ppid;
                child_creation_time = parent.creation_time;
                chain.push(parent.to_lineage_node(false));
                continue;
            }

            // Live lookup failed (or PID was reused by a younger process):
            // promote any cached live observation of `ppid` whose creation_time
            // predates the child into a tombstone, then bridge through tombstone.
            let should_promote = state.live.peek(&ppid).is_some_and(|cached| {
                cached.meta.creation_time == 0
                    || child_creation_time == 0
                    || cached.meta.creation_time <= child_creation_time
            });
            if should_promote {
                Self::promote_to_tombstone_locked(&mut state, ppid, now);
            }
            let best_tomb_key = state
                .tombstones
                .iter()
                .filter(|(k, _)| {
                    k.pid == ppid
                        && (k.creation_time == 0
                            || child_creation_time == 0
                            || k.creation_time <= child_creation_time)
                })
                .map(|(&k, _)| k)
                .max_by_key(|k| k.creation_time);
            if let Some(tomb_key) = best_tomb_key {
                if let Some(tomb) = state.tombstones.get(&tomb_key).cloned() {
                    if inherited_rule.is_none() {
                        if let Some(rule_id) = &tomb.rule_id {
                            inherited_rule = Some((
                                rule_id.clone(),
                                tomb.target.clone(),
                                MatchOrigin::Tombstone,
                                tomb.session_id.clone(),
                                tomb.job_id.clone(),
                            ));
                        }
                    }
                    current_ppid = tomb.meta.ppid;
                    child_creation_time = tomb.meta.creation_time;
                    chain.push(tomb.meta.to_lineage_node(true));
                    continue;
                }
            }
            break;
        }

        // Strict priority adjudication for registered Job / CLI / Shim sessions:
        // 1) Active Windows nested Job Object match (strict sessions win ties,
        //    then newest session, then deterministic `session_id` tie-breaker).
        // 2) Direct or ancestor CLI / Shim session match (closest ancestor wins;
        //    strict wins ties, then newest session, then `session_id`).
        let mut best_job: Option<&CliSession> = None;
        for session in state.sessions.values() {
            let Some(job_id) = session.job_id.as_deref() else { continue };
            let is_session_root = leaf.pid == session.root_pid
                && (session.root_creation_time == 0
                    || leaf.creation_time == 0
                    || leaf.creation_time == session.root_creation_time);
            let matched = ((is_session_root || session.inherit_children)
                && in_job(leaf.pid, job_id))
                || chain.iter().enumerate().any(|(depth, node)| {
                    (depth == 0 || session.inherit_children)
                        && node.pid == session.root_pid
                        && (session.root_creation_time == 0
                            || node.creation_time == 0
                            || node.creation_time == session.root_creation_time)
                });
            if matched {
                let replace = match best_job {
                    None => true,
                    Some(prev) => {
                        (session.strict, session.created_at_ms, session.session_id.as_str())
                            > (prev.strict, prev.created_at_ms, prev.session_id.as_str())
                    }
                };
                if replace {
                    best_job = Some(session);
                }
            }
        }
        if let Some(session) = best_job.cloned() {
            return ProcessLineage {
                chain,
                origin: MatchOrigin::Job,
                matched_rule_id: session.rule_id,
                session_id: Some(session.session_id),
                job_id: session.job_id,
                target: session.target,
                strict: session.strict,
                allow_quic: Some(session.allow_quic),
            };
        }

        let mut best_cli: Option<(usize, &CliSession)> = None;
        for (depth, node) in chain.iter().enumerate() {
            for session in state.sessions.values() {
                if depth > 0 && !session.inherit_children {
                    continue;
                }
                if node.pid == session.root_pid
                    && (session.root_creation_time == 0
                        || node.creation_time == 0
                        || node.creation_time == session.root_creation_time)
                {
                    let replace = match best_cli {
                        None => true,
                        Some((prev_depth, prev)) => {
                            // Closer ancestor wins; at equal depth strict wins.
                            (
                                std::cmp::Reverse(depth),
                                session.strict,
                                session.created_at_ms,
                                session.session_id.as_str(),
                            ) > (
                                std::cmp::Reverse(prev_depth),
                                prev.strict,
                                prev.created_at_ms,
                                prev.session_id.as_str(),
                            )
                        }
                    };
                    if replace {
                        best_cli = Some((depth, session));
                    }
                }
            }
        }
        if let Some((_, session)) = best_cli.map(|(d, s)| (d, s.clone())) {
            let origin = match session.origin {
                MatchOrigin::Shim => MatchOrigin::Shim,
                MatchOrigin::Job => MatchOrigin::Job,
                _ => MatchOrigin::Cli,
            };
            return ProcessLineage {
                chain,
                origin,
                matched_rule_id: session.rule_id,
                session_id: Some(session.session_id),
                job_id: session.job_id,
                target: session.target,
                strict: session.strict,
                allow_quic: Some(session.allow_quic),
            };
        }

        if let Some((rule_id, target, origin, session_id, job_id)) = inherited_rule {
            return ProcessLineage {
                chain,
                origin,
                matched_rule_id: Some(rule_id),
                session_id,
                job_id,
                target,
                strict: false,
                allow_quic: None,
            };
        }

        ProcessLineage {
            chain,
            origin: MatchOrigin::Default,
            matched_rule_id: None,
            session_id: None,
            job_id: None,
            target: None,
            strict: false,
            allow_quic: None,
        }
    }

    fn prune_expired_tombstones_locked(state: &mut TrackerState, now: Instant, ttl: Duration) {
        let expired: Vec<ProcessKey> = state
            .tombstones
            .iter()
            .filter_map(|(&key, entry)| {
                (now.saturating_duration_since(entry.exited_at) >= ttl).then_some(key)
            })
            .collect();
        for key in expired {
            if let Some(removed) = state.tombstones.pop(&key) {
                state.activity.remove(&removed.meta.key());
            }
        }
    }

    /// Build a bounded process-tree forest snapshot (capped at
    /// [`MAX_PROCESS_TREES`] = 128 root trees and [`MAX_PROCESS_TREE_NODES`] = 512
    /// total nodes).
    pub fn snapshot_tree(&self) -> ProcessTreeSnapshot {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_expired_tombstones_locked(&mut state, now, self.tombstone_ttl);

        struct RawNode {
            meta: ProcessMetadata,
            tombstone: bool,
            origin: MatchOrigin,
            rule_id: Option<String>,
            target: Option<String>,
            session_id: Option<String>,
            active_connections: u32,
            top_domains: Vec<(String, u64)>,
        }

        let mut nodes: BTreeMap<ProcessKey, RawNode> = BTreeMap::new();
        let mut pid_to_keys: HashMap<u32, Vec<ProcessKey>> = HashMap::new();

        for (_, entry) in state.live.iter() {
            let key = entry.meta.key();
            let act = state.activity.get(&key);
            nodes.insert(
                key,
                RawNode {
                    meta: entry.meta.clone(),
                    tombstone: false,
                    origin: entry.origin,
                    rule_id: entry.rule_id.clone(),
                    target: entry.target.clone(),
                    session_id: entry.session_id.clone(),
                    active_connections: act.map_or(0, |a| a.active_connections),
                    top_domains: top_domains_for(act),
                },
            );
            pid_to_keys.entry(entry.meta.pid).or_default().push(key);
        }
        for (_, entry) in state.tombstones.iter() {
            let key = entry.meta.key();
            if nodes.contains_key(&key) {
                continue;
            }
            let act = state.activity.get(&key);
            nodes.insert(
                key,
                RawNode {
                    meta: entry.meta.clone(),
                    tombstone: true,
                    origin: entry.origin,
                    rule_id: entry.rule_id.clone(),
                    target: entry.target.clone(),
                    session_id: entry.session_id.clone(),
                    active_connections: act.map_or(0, |a| a.active_connections),
                    top_domains: top_domains_for(act),
                },
            );
            pid_to_keys.entry(entry.meta.pid).or_default().push(key);
        }

        // Link children to their matching parent instance (selecting the latest
        // instance of `ppid` created at or before the child so PID reuse keeps
        // surviving descendants attached to their tombstone parent).
        let mut children_map: HashMap<ProcessKey, Vec<ProcessKey>> = HashMap::new();
        let mut has_parent: HashSet<ProcessKey> = HashSet::new();
        for (&key, node) in &nodes {
            let Some(ppid) = node.meta.ppid.filter(|&p| p != 0 && p != key.pid) else {
                continue;
            };
            let Some(candidates) = pid_to_keys.get(&ppid) else {
                continue;
            };
            let parent_key = candidates
                .iter()
                .copied()
                .filter(|&candidate| {
                    candidate != key
                        && (candidate.creation_time == 0
                            || key.creation_time == 0
                            || candidate.creation_time <= key.creation_time)
                })
                .max_by_key(|&candidate| {
                    let is_live = nodes.get(&candidate).is_some_and(|n| !n.tombstone);
                    (candidate.creation_time, is_live)
                });
            let Some(parent_key) = parent_key else {
                continue;
            };
            children_map.entry(parent_key).or_default().push(key);
            has_parent.insert(key);
        }

        // Prioritize roots with active connections or matched rules/sessions.
        let mut roots: Vec<ProcessKey> = nodes
            .keys()
            .copied()
            .filter(|k| !has_parent.contains(k))
            .collect();
        roots.sort_by(|a, b| {
            let na = &nodes[a];
            let nb = &nodes[b];
            let score = |n: &RawNode| {
                (
                    n.active_connections > 0,
                    n.session_id.is_some() || n.rule_id.is_some(),
                    !n.tombstone,
                    n.active_connections,
                )
            };
            score(nb).cmp(&score(na)).then_with(|| a.cmp(b))
        });

        let total_trees = roots.len();
        let total_nodes = nodes.len();
        let mut truncated = total_trees > MAX_PROCESS_TREES || total_nodes > MAX_PROCESS_TREE_NODES;
        let mut remaining_nodes = MAX_PROCESS_TREE_NODES;
        let mut emitted_trees = Vec::new();
        let mut built_visited = HashSet::new();

        #[allow(clippy::too_many_arguments)]
        fn build_subtree(
            key: ProcessKey,
            nodes: &BTreeMap<ProcessKey, RawNode>,
            children_map: &HashMap<ProcessKey, Vec<ProcessKey>>,
            remaining: &mut usize,
            truncated: &mut bool,
            visited: &mut HashSet<ProcessKey>,
            depth: usize,
        ) -> Option<ProcessTreeNode> {
            if *remaining == 0 {
                *truncated = true;
                return None;
            }
            if depth >= MAX_LINEAGE_DEPTH || !visited.insert(key) {
                return None;
            }
            *remaining -= 1;
            let raw = nodes.get(&key)?;
            let mut children = Vec::new();
            if let Some(child_keys) = children_map.get(&key) {
                for &child_key in child_keys {
                    if *remaining == 0 {
                        *truncated = true;
                        break;
                    }
                    if let Some(child) = build_subtree(
                        child_key,
                        nodes,
                        children_map,
                        remaining,
                        truncated,
                        visited,
                        depth + 1,
                    ) {
                        children.push(child);
                    }
                }
            }
            Some(ProcessTreeNode {
                pid: raw.meta.pid,
                creation_time: raw.meta.creation_time,
                ppid: raw.meta.ppid,
                name: raw.meta.display_name(),
                image_path: raw.meta.image_path.clone(),
                redacted_cmdline: raw
                    .meta
                    .redacted_cmdline
                    .clone()
                    .or_else(|| raw.meta.cmdline.as_deref().map(redact_cmdline)),
                cwd: raw.meta.cwd.clone(),
                msix_package_family: raw.meta.msix_package_family.clone(),
                tombstone: raw.tombstone,
                origin: raw.origin,
                rule_id: raw.rule_id.clone(),
                target: raw.target.clone(),
                session_id: raw.session_id.clone(),
                active_connections: raw.active_connections,
                top_domains: raw.top_domains.clone(),
                children,
            })
        }

        for root_key in roots.into_iter().take(MAX_PROCESS_TREES) {
            if remaining_nodes == 0 {
                truncated = true;
                break;
            }
            if let Some(tree) = build_subtree(
                root_key,
                &nodes,
                &children_map,
                &mut remaining_nodes,
                &mut truncated,
                &mut built_visited,
                0,
            ) {
                emitted_trees.push(tree);
            }
        }

        ProcessTreeSnapshot {
            trees: emitted_trees,
            total_trees,
            total_nodes,
            truncated,
        }
    }
}

fn top_domains_for(activity: Option<&ActivityEntry>) -> Vec<(String, u64)> {
    let Some(act) = activity else {
        return Vec::new();
    };
    let mut pairs: Vec<(String, u64)> = act.domains.iter().map(|(k, &v)| (k.clone(), v)).collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs.truncate(MAX_TOP_DOMAINS);
    pairs
}

/// Process-wide lineage tracker shared across TUN/listener attribution and
/// controller snapshots.
pub fn global_tracker() -> &'static ProcessLineageTracker {
    static TRACKER: OnceLock<ProcessLineageTracker> = OnceLock::new();
    TRACKER.get_or_init(ProcessLineageTracker::new)
}

/// Redact likely credentials/tokens from a command line for safe UI / API display.
pub fn redact_cmdline(raw: &str) -> String {
    let mut out = Vec::new();
    let mut redact_next = false;
    for token in raw.split_whitespace() {
        if redact_next {
            out.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if is_sensitive_flag_name(&lower) {
            out.push(token.to_string());
            redact_next = true;
            continue;
        }
        if let Some((k, _)) = token.split_once('=') {
            let kl = k.to_ascii_lowercase();
            if is_sensitive_key(&kl) {
                out.push(format!("{k}=[REDACTED]"));
                continue;
            }
        }
        if let Some(redacted_url) = redact_url_userinfo(token) {
            out.push(redacted_url);
            continue;
        }
        out.push(token.to_string());
    }
    out.join(" ")
}

fn is_sensitive_flag_name(lower: &str) -> bool {
    matches!(
        lower,
        "-p" | "--password"
            | "--passwd"
            | "--pass"
            | "--token"
            | "--api-key"
            | "--apikey"
            | "--secret"
            | "--auth"
            | "--proxy-user"
            | "-u"
            | "--bearer"
    )
}

fn is_sensitive_key(lower: &str) -> bool {
    let stripped = lower.trim_start_matches('-');
    stripped.contains("password")
        || stripped.contains("passwd")
        || stripped.contains("secret")
        || stripped.contains("token")
        || stripped.contains("api_key")
        || stripped.contains("api-key")
        || stripped.contains("apikey")
        || stripped.contains("private_key")
        || stripped.contains("authorization")
}

fn redact_url_userinfo(token: &str) -> Option<String> {
    let scheme_end = token.find("://")?;
    let after_scheme = &token[scheme_end + 3..];
    let authority_end = after_scheme.find('/').unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let at_pos = authority.rfind('@')?;
    let prefix = &token[..scheme_end + 3];
    let host_and_rest = &after_scheme[at_pos + 1..];
    Some(format!("{prefix}[REDACTED]@{host_and_rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(pid: u32, creation_time: u64, ppid: Option<u32>, name: &str) -> ProcessMetadata {
        ProcessMetadata {
            pid,
            creation_time,
            ppid,
            name: Some(name.into()),
            image_path: Some(format!("C:\\Apps\\{name}")),
            cmdline: Some(format!("{name} --run")),
            redacted_cmdline: None,
            cwd: Some("C:\\Work".into()),
            msix_package_family: None,
            uid: None,
        }
    }

    #[test]
    fn tombstone_bridges_exited_intermediate_launcher() {
        let tracker = ProcessLineageTracker::new();
        let ide = meta(100, 1000, Some(1), "cursor.exe");
        let shell = meta(200, 2000, Some(100), "powershell.exe");
        let child = meta(300, 3000, Some(200), "node.exe");

        tracker.observe_live(ide.clone());
        tracker.observe_live(shell.clone());
        tracker.record_rule_match(
            ide.key(),
            Some("rule-cursor".into()),
            Some("US-Group".into()),
            MatchOrigin::Direct,
            None,
            None,
        );
        // Intermediate powershell.exe exits!
        tracker.mark_exited(200);

        // Live OS lookup only sees ide (100), NOT exited shell (200).
        let lineage = tracker.resolve_lineage_with(
            child,
            |pid| (pid == 100).then(|| ide.clone()),
            |_, _| false,
        );
        assert_eq!(lineage.chain.len(), 3);
        assert_eq!(lineage.chain[0].pid, 300);
        assert!(!lineage.chain[0].tombstone);
        assert_eq!(lineage.chain[1].pid, 200);
        assert!(lineage.chain[1].tombstone);
        assert_eq!(lineage.chain[2].pid, 100);
        assert!(!lineage.chain[2].tombstone);
        assert_eq!(lineage.matched_rule_id.as_deref(), Some("rule-cursor"));
        assert_eq!(lineage.target.as_deref(), Some("US-Group"));
        assert_eq!(lineage.origin, MatchOrigin::Parent);
    }

    #[test]
    fn pid_reuse_cannot_hijack_parent_lineage() {
        let tracker = ProcessLineageTracker::new();
        let child = meta(300, 3000, Some(200), "curl.exe");
        // PID 200 was recycled by a brand-new process created AFTER child (creation_time 9000 > 3000).
        let reused_pid = meta(200, 9000, Some(1), "unrelated.exe");

        let lineage = tracker.resolve_lineage_with(
            child,
            |pid| (pid == 200).then(|| reused_pid.clone()),
            |_, _| false,
        );
        assert_eq!(lineage.chain.len(), 1);
        assert_eq!(lineage.chain[0].pid, 300);
    }

    #[test]
    fn job_session_takes_priority_over_cli_and_parent_rules() {
        let tracker = ProcessLineageTracker::new();
        let ide = meta(100, 1000, Some(1), "code.exe");
        let child = meta(300, 3000, Some(100), "git.exe");

        tracker.observe_live(ide.clone());
        tracker.record_rule_match(
            ide.key(),
            Some("rule-code".into()),
            Some("ProxyA".into()),
            MatchOrigin::Direct,
            None,
            None,
        );
        tracker.register_session(CliSession {
            session_id: "cli-1".into(),
            root_pid: 100,
            root_creation_time: 1000,
            job_id: None,
            origin: MatchOrigin::Cli,
            target: Some("ProxyB".into()),
            strict: false,
            fail_closed: false,
            allow_quic: false,
            inherit_children: true,
            bypass_tailscale: false,
            bypass_lan: false,
            rule_id: None,
            created_at_ms: 10,
        });
        tracker.register_session(CliSession {
            session_id: "job-1".into(),
            root_pid: 300,
            root_creation_time: 3000,
            job_id: Some("job-strict-1".into()),
            origin: MatchOrigin::Job,
            target: Some("ProxyStrict".into()),
            strict: true,
            fail_closed: true,
            allow_quic: true,
            inherit_children: true,
            bypass_tailscale: false,
            bypass_lan: false,
            rule_id: None,
            created_at_ms: 20,
        });

        let lineage = tracker.resolve_lineage_with(
            child,
            |pid| (pid == 100).then(|| ide.clone()),
            |pid, job| pid == 300 && job == "job-strict-1",
        );
        assert_eq!(lineage.origin, MatchOrigin::Job);
        assert_eq!(lineage.session_id.as_deref(), Some("job-1"));
        assert_eq!(lineage.target.as_deref(), Some("ProxyStrict"));
        assert!(lineage.strict);
        assert_eq!(lineage.allow_quic, Some(true));
    }

    #[test]
    fn snapshot_enforces_128_tree_and_512_node_hard_caps() {
        let tracker = ProcessLineageTracker::new();
        // Create 200 independent root trees, each with 4 children (1000 total nodes).
        for root_idx in 0..200u32 {
            let root_pid = 10_000 + root_idx * 10;
            tracker.observe_live(meta(root_pid, 100, None, "root.exe"));
            for c in 1..=4u32 {
                tracker.observe_live(meta(root_pid + c, 200, Some(root_pid), "child.exe"));
            }
        }
        let snap = tracker.snapshot_tree();
        assert!(snap.truncated);
        assert!(snap.trees.len() <= MAX_PROCESS_TREES);

        fn count_nodes(nodes: &[ProcessTreeNode]) -> usize {
            nodes.iter().map(|n| 1 + count_nodes(&n.children)).sum()
        }
        let emitted_nodes = count_nodes(&snap.trees);
        assert!(emitted_nodes <= MAX_PROCESS_TREE_NODES);
        assert_eq!(snap.total_trees, 200);
        assert_eq!(snap.total_nodes, 1000);
    }

    #[test]
    fn redacts_secrets_and_urls_in_command_lines() {
        let cmd = "curl -u alice:s3cret --token tok_123 --api-key=sk-live https://user:pass@example.com/v1?x=1";
        let redacted = redact_cmdline(cmd);
        assert!(!redacted.contains("s3cret"), "{redacted}");
        assert!(!redacted.contains("tok_123"), "{redacted}");
        assert!(!redacted.contains("sk-live"), "{redacted}");
        assert!(!redacted.contains("pass@"), "{redacted}");
        assert!(redacted.contains("https://[REDACTED]@example.com/v1?x=1"), "{redacted}");
    }

    #[test]
    fn expired_tombstones_are_pruned() {
        let tracker = ProcessLineageTracker::with_tombstone_ttl(Duration::from_millis(1));
        let shell = meta(200, 2000, Some(100), "cmd.exe");
        tracker.observe_live(shell);
        tracker.mark_exited(200);
        std::thread::sleep(Duration::from_millis(10));
        let snap = tracker.snapshot_tree();
        assert_eq!(snap.total_nodes, 0);
    }

    #[test]
    fn pid_reuse_promotes_old_live_entry_to_tombstone_and_preserves_tree() {
        let tracker = ProcessLineageTracker::new();
        let ide = meta(100, 1000, Some(1), "cursor.exe");
        let shell = meta(200, 2000, Some(100), "cmd.exe");
        let grandchild = meta(300, 3000, Some(200), "mcp-server.exe");
        let reused_pid = meta(200, 9000, Some(1), "unrelated.exe");

        tracker.observe_live(ide.clone());
        tracker.observe_live(shell.clone());
        tracker.record_rule_match(
            ide.key(),
            Some("rule-cursor".into()),
            Some("JP-Group".into()),
            MatchOrigin::Direct,
            None,
            None,
        );
        tracker.record_rule_match(
            shell.key(),
            Some("rule-shell".into()),
            Some("JP-Group".into()),
            MatchOrigin::Parent,
            None,
            None,
        );

        // Intermediate shell exits without an explicit mark_exited call, and
        // Windows immediately reuses PID 200 for an unrelated process.
        tracker.observe_live(reused_pid.clone());

        // Surviving grandchild resolves its lineage: OS sees reused PID 200
        // (creation_time 9000 > 3000), so resolver must bridge via the
        // auto-promoted tombstone (200, 2000) -> ide (100, 1000).
        let lineage = tracker.resolve_lineage_with(
            grandchild.clone(),
            |pid| match pid {
                200 => Some(reused_pid.clone()),
                100 => Some(ide.clone()),
                _ => None,
            },
            |_, _| false,
        );
        assert_eq!(lineage.chain.len(), 3);
        assert_eq!(lineage.chain[0].pid, 300);
        assert_eq!(lineage.chain[1].pid, 200);
        assert_eq!(lineage.chain[1].creation_time, 2000);
        assert!(lineage.chain[1].tombstone);
        assert_eq!(lineage.chain[2].pid, 100);
        assert_eq!(lineage.matched_rule_id.as_deref(), Some("rule-shell"));
        assert_eq!(lineage.origin, MatchOrigin::Tombstone);

        // Process tree snapshot must attach grandchild (300, 3000) under
        // tombstone shell (200, 2000) under ide (100, 1000), while keeping
        // reused unrelated.exe (200, 9000) as a separate root!
        let snap = tracker.snapshot_tree();
        assert_eq!(snap.total_nodes, 4);
        let ide_tree = snap
            .trees
            .iter()
            .find(|n| n.pid == 100 && n.creation_time == 1000)
            .expect("ide root present");
        assert_eq!(ide_tree.children.len(), 1);
        let shell_node = &ide_tree.children[0];
        assert_eq!(shell_node.pid, 200);
        assert_eq!(shell_node.creation_time, 2000);
        assert!(shell_node.tombstone);
        assert_eq!(shell_node.children.len(), 1);
        assert_eq!(shell_node.children[0].pid, 300);
        assert!(!shell_node.children[0].tombstone);

        let unrelated_tree = snap
            .trees
            .iter()
            .find(|n| n.pid == 200 && n.creation_time == 9000)
            .expect("reused PID present as separate root");
        assert!(!unrelated_tree.tombstone);
        assert!(unrelated_tree.children.is_empty());
    }

    #[test]
    fn job_session_respects_no_children_and_deterministic_tie_breaker() {
        let tracker = ProcessLineageTracker::new();
        let parent = meta(100, 1000, Some(1), "cli-root.exe");
        let child = meta(300, 3000, Some(100), "spawned.exe");

        // Job session with inherit_children = false must only match root_pid,
        // NOT a child even if Windows reports the child inside the Job object.
        tracker.register_session(CliSession {
            session_id: "job-no-children".into(),
            root_pid: 100,
            root_creation_time: 1000,
            job_id: Some("job-nc".into()),
            origin: MatchOrigin::Job,
            target: Some("ProxyNoChildren".into()),
            strict: true,
            fail_closed: true,
            allow_quic: false,
            inherit_children: false,
            bypass_tailscale: false,
            bypass_lan: false,
            rule_id: None,
            created_at_ms: 100,
        });

        let child_lineage = tracker.resolve_lineage_with(
            child.clone(),
            |pid| (pid == 100).then(|| parent.clone()),
            |_, job| job == "job-nc",
        );
        assert_ne!(child_lineage.origin, MatchOrigin::Job);
        assert!(child_lineage.session_id.is_none());

        let root_lineage = tracker.resolve_lineage_with(
            parent.clone(),
            |_| None,
            |pid, job| pid == 100 && job == "job-nc",
        );
        assert_eq!(root_lineage.origin, MatchOrigin::Job);
        assert_eq!(root_lineage.session_id.as_deref(), Some("job-no-children"));

        // Equal strictness + equal created_at_ms must pick deterministically by session_id.
        let tracker2 = ProcessLineageTracker::new();
        for sid in ["job-a", "job-z", "job-m"] {
            tracker2.register_session(CliSession {
                session_id: sid.into(),
                root_pid: 100,
                root_creation_time: 1000,
                job_id: Some(format!("handle-{sid}")),
                origin: MatchOrigin::Job,
                target: Some(format!("Target-{sid}")),
                strict: true,
                fail_closed: true,
                allow_quic: false,
                inherit_children: true,
                bypass_tailscale: false,
                bypass_lan: false,
                rule_id: None,
                created_at_ms: 500,
            });
        }
        let resolved = tracker2.resolve_lineage_with(
            child,
            |pid| (pid == 100).then(|| parent.clone()),
            |_, _| true,
        );
        assert_eq!(resolved.session_id.as_deref(), Some("job-z"));
    }
}
