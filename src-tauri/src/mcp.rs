//! Dual-transport Full-Ops MCP Server (JSON-RPC 2.0) for desktop & headless `billow-server` (R11).
//!
//! Security & privacy invariants:
//! - Default permission tier is `readonly` (`McpPermissionTier::Readonly`).
//! - Local Streamable HTTP transport is DISABLED by default (`http_enabled = false`) and,
//!   when explicitly enabled, is HARDCODED to bind strictly to `127.0.0.1` with constant-time
//!   `Authorization: Bearer <token>` authentication (missing/wrong token returns HTTP 401)
//!   and `Host` header DNS-rebinding protection.
//! - High-risk `full_ops` tools ALWAYS require desktop interactive confirmation (60s timeout
//!   default-deny); headless `billow-server` unconditionally denies `full_ops` tools.
//! - `unlock-all` / `emergency_unlock_all` is unconditionally forbidden through MCP.
//! - Every tool output and audit log passes through full recursive secret redaction so
//!   passwords, private keys, subscription tokens, WebDAV credentials, proxy auth, and
//!   MCP Bearer tokens are NEVER returned in plaintext.
//! - All write/high-risk/denied invocations are logged to a bounded rolling `mcp-audit.jsonl`.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// MCP specification version advertised in `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
/// Default local Streamable HTTP port (disabled by default, bound strictly to 127.0.0.1).
pub const DEFAULT_MCP_HTTP_PORT: u16 = 17890;
/// Default high-risk interactive confirmation timeout (60s, default deny).
pub const DEFAULT_CONFIRM_TIMEOUT_SECS: u64 = 60;
pub const MIN_CONFIRM_TIMEOUT_SECS: u64 = 15;
pub const MAX_CONFIRM_TIMEOUT_SECS: u64 = 120;
/// Maximum HTTP request body size (2 MiB).
const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Maximum HTTP request header size (32 KiB).
const MAX_HTTP_HEADER_BYTES: usize = 32 * 1024;
/// Audit log rolling thresholds.
const MAX_AUDIT_FILE_BYTES: u64 = 2 * 1024 * 1024;
const AUDIT_RETAIN_LINES: usize = 1000;
/// Maximum concurrent HTTP connections.
const MAX_HTTP_CLIENTS: usize = 32;

// ---------------------------------------------------------------------------
// Configuration, Permission Tiers & Views (R11, R12)
// ---------------------------------------------------------------------------

/// Three-tier MCP authorization model (R11). Default is strictly `Readonly`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpPermissionTier {
    #[default]
    Readonly = 0,
    ControlledWrite = 1,
    FullOps = 2,
}

impl McpPermissionTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Readonly => "readonly",
            Self::ControlledWrite => "controlled_write",
            Self::FullOps => "full_ops",
        }
    }

    pub fn allows(self, required: Self) -> bool {
        self >= required
    }
}

/// Persisted MCP Server configuration (`mcp-config.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct McpConfig {
    /// Enable `billow mcp` stdio bridge over authenticated local IPC (no network port).
    #[serde(default = "default_true")]
    pub stdio_enabled: bool,
    /// Enable local `127.0.0.1` Streamable HTTP endpoint. MUST default to `false` (R1, R11, R13).
    #[serde(default)]
    pub http_enabled: bool,
    /// Local loopback port when `http_enabled == true`. Bind host is ALWAYS `127.0.0.1`.
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    /// Permission tier. MUST default to `Readonly` (R11).
    #[serde(default)]
    pub permission_tier: McpPermissionTier,
    /// High-risk desktop confirmation timeout in seconds (15..=120, default 60).
    #[serde(default = "default_confirm_timeout")]
    pub confirm_timeout_secs: u64,
    /// Auto-generated Bearer Token for local HTTP auth. NEVER exported in plaintext backups or MCP.
    #[serde(default)]
    pub bearer_token: String,
}

fn default_true() -> bool {
    true
}

fn default_http_port() -> u16 {
    DEFAULT_MCP_HTTP_PORT
}

fn default_confirm_timeout() -> u64 {
    DEFAULT_CONFIRM_TIMEOUT_SECS
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            stdio_enabled: true,
            http_enabled: false,
            http_port: DEFAULT_MCP_HTTP_PORT,
            permission_tier: McpPermissionTier::Readonly,
            confirm_timeout_secs: DEFAULT_CONFIRM_TIMEOUT_SECS,
            bearer_token: String::new(),
        }
    }
}

impl McpConfig {
    pub fn normalized(mut self) -> Self {
        if self.http_port < 1024 {
            self.http_port = DEFAULT_MCP_HTTP_PORT;
        }
        self.confirm_timeout_secs = self
            .confirm_timeout_secs
            .clamp(MIN_CONFIRM_TIMEOUT_SECS, MAX_CONFIRM_TIMEOUT_SECS);
        self.bearer_token = self
            .bearer_token
            .trim()
            .chars()
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .take(256)
            .collect();
        self
    }

    pub fn ensure_token(&mut self) -> bool {
        if self.bearer_token.len() >= 32 {
            return false;
        }
        self.bearer_token = generate_bearer_token();
        true
    }

    /// Exports only non-sensitive MCP preferences for R12 backup (strips `bearer_token`).
    pub fn to_backup_value(&self) -> Option<Value> {
        let default = Self::default();
        if self.stdio_enabled == default.stdio_enabled
            && self.http_enabled == default.http_enabled
            && self.http_port == default.http_port
            && self.permission_tier == default.permission_tier
            && self.confirm_timeout_secs == default.confirm_timeout_secs
        {
            return None;
        }
        Some(json!({
            "stdioEnabled": self.stdio_enabled,
            "httpEnabled": self.http_enabled,
            "httpPort": self.http_port,
            "permissionTier": self.permission_tier,
            "confirmTimeoutSecs": self.confirm_timeout_secs,
        }))
    }

    /// Restores non-sensitive preferences from backup while preserving the local Bearer token.
    /// Always resets preferences to defaults first so `None` cleanly restores default MCP state
    /// during three-phase rollback (R12).
    pub fn apply_backup_value(&mut self, value: Option<&Value>) {
        let preserved_token = self.bearer_token.clone();
        *self = Self::default();
        self.bearer_token = preserved_token;
        let Some(v) = value else {
            return;
        };
        if let Some(b) = v.get("stdioEnabled").and_then(Value::as_bool) {
            self.stdio_enabled = b;
        }
        if let Some(b) = v.get("httpEnabled").and_then(Value::as_bool) {
            self.http_enabled = b;
        }
        if let Some(p) = v.get("httpPort").and_then(Value::as_u64) {
            if (1024..=65535).contains(&p) {
                self.http_port = p as u16;
            }
        }
        if let Some(tier_val) = v.get("permissionTier") {
            if let Ok(tier) = serde_json::from_value::<McpPermissionTier>(tier_val.clone()) {
                self.permission_tier = tier;
            }
        }
        if let Some(t) = v.get("confirmTimeoutSecs").and_then(Value::as_u64) {
            self.confirm_timeout_secs =
                t.clamp(MIN_CONFIRM_TIMEOUT_SECS, MAX_CONFIRM_TIMEOUT_SECS);
        }
    }
}

/// Partial update payload from UI settings (`set_mcp_config`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct McpConfigUpdate {
    pub stdio_enabled: Option<bool>,
    pub http_enabled: Option<bool>,
    pub http_port: Option<u16>,
    pub permission_tier: Option<McpPermissionTier>,
    pub confirm_timeout_secs: Option<u64>,
}

/// UI-safe MCP server status view (token is ALWAYS masked here).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatusView {
    pub stdio_enabled: bool,
    pub http_enabled: bool,
    pub http_running: bool,
    pub http_listen_addr: String,
    pub http_endpoint_url: String,
    pub http_port: u16,
    pub permission_tier: McpPermissionTier,
    pub confirm_timeout_secs: u64,
    pub headless: bool,
    pub has_token: bool,
    pub token_masked: String,
    pub ipc_endpoint: Option<String>,
    pub tool_count: usize,
    pub stdio_client_config: Value,
    pub http_client_config_masked: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// One-time return payload from `mcp_reset_token` (or explicit UI copy action).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpTokenResetView {
    pub token: String,
    pub token_masked: String,
    pub http_endpoint_url: String,
    pub http_client_config: Value,
    pub status: McpStatusView,
}

/// Generates a 256-bit cryptographically random Bearer token (`blw_<64 hex chars>`).
pub fn generate_bearer_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut out = String::with_capacity(4 + 64);
    out.push_str("blw_");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Masks a Bearer token for display (`blw_****abcd`).
pub fn mask_token(token: &str) -> String {
    let t = token.trim();
    if t.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let prefix: String = chars[..4].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}****{suffix}")
}

/// Builds standard MCP client JSON snippet for `billow mcp` (stdio).
pub fn build_stdio_client_config() -> Value {
    let cmd = if cfg!(target_os = "windows") {
        "billow.com"
    } else {
        "billow"
    };
    json!({
        "mcpServers": {
            "billow": {
                "command": cmd,
                "args": ["mcp"]
            }
        }
    })
}

/// Builds standard MCP client JSON snippet for Streamable HTTP (`127.0.0.1`).
pub fn build_http_client_config(port: u16, token_or_placeholder: &str) -> Value {
    json!({
        "mcpServers": {
            "billow": {
                "type": "streamable-http",
                "url": format!("http://127.0.0.1:{port}/mcp"),
                "headers": {
                    "Authorization": format!("Bearer {token_or_placeholder}")
                }
            }
        }
    })
}

/// Loads `mcp-config.json`, ensuring a valid Bearer token exists on disk while
/// strictly preserving default-OFF `http_enabled = false` and `readonly` tier.
pub fn load_or_init_config(path: &Path) -> McpConfig {
    let mut cfg = fs::read_to_string(path)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str::<McpConfig>(&s).ok())
        .map(McpConfig::normalized)
        .unwrap_or_default();
    if cfg.ensure_token() {
        let _ = save_config(path, &cfg);
    }
    cfg
}

pub fn save_config(path: &Path, config: &McpConfig) -> Result<(), String> {
    let mut normalized = config.clone().normalized();
    normalized.ensure_token();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建 MCP 配置目录：{e}"))?;
    }
    let text = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("无法序列化 MCP 配置：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| format!("无法写入 MCP 临时配置：{e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("无法保存 MCP 配置：{e}")
    })
}

// ---------------------------------------------------------------------------
// Constant-Time Bearer Auth & Host Validation
// ---------------------------------------------------------------------------

/// Constant-time byte comparison using `usize` accumulation (no 256-byte length collision).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff: usize = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0) as usize;
        let bb = b.get(i).copied().unwrap_or(0) as usize;
        diff |= ba ^ bb;
    }
    diff == 0 && !a.is_empty()
}

/// Verifies an `Authorization: Bearer <token>` header value in constant time.
pub fn verify_bearer_header(auth_header: Option<&str>, expected_token: &str) -> bool {
    if expected_token.trim().is_empty() {
        return false;
    }
    let Some(raw) = auth_header.map(str::trim) else {
        return false;
    };
    let Some((scheme, token)) = raw.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return false;
    }
    constant_time_eq(token.trim().as_bytes(), expected_token.trim().as_bytes())
}

/// Validates HTTP `Host` header to defeat DNS rebinding against `127.0.0.1` MCP endpoint.
pub fn is_loopback_host_header(host: Option<&str>) -> bool {
    let Some(raw) = host.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let lower = raw.to_ascii_lowercase();
    let host_only = if let Some(rest) = lower.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        lower.split(':').next().unwrap_or("")
    };
    matches!(host_only, "127.0.0.1" | "localhost" | "::1")
}

// ---------------------------------------------------------------------------
// Full Recursive Secret Redaction (R1, R11)
// ---------------------------------------------------------------------------

const REDACTED: &str = "[REDACTED]";

fn is_sensitive_key(key: &str) -> bool {
    let norm: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    matches!(
        norm.as_str(),
        "password"
            | "passwd"
            | "secret"
            | "token"
            | "bearer"
            | "bearertoken"
            | "accesstoken"
            | "refreshtoken"
            | "privatekey"
            | "privkey"
            | "presharedkey"
            | "authstr"
            | "authkey"
            | "authentication"
            | "apikey"
            | "passphrase"
            | "agekey"
            | "agekeys"
            | "credential"
            | "credentials"
            | "cookie"
            | "setcookie"
            | "authorization"
            | "webdavpassword"
            | "lanauth"
            | "auth"
            | "uuid"
            | "psk"
            | "sharedsecret"
            | "clientsecret"
            | "wireguardprivatekey"
            | "publickey"
    ) || norm.ends_with("password")
        || norm.ends_with("passwd")
        || norm.ends_with("secret")
        || norm.ends_with("token")
        || norm.ends_with("privatekey")
        || norm.ends_with("presharedkey")
        || norm.ends_with("authstr")
        || norm.ends_with("authkey")
        || norm.ends_with("passphrase")
}

/// Recursively redacts sensitive keys and embedded string secrets inside a parsed YAML value.
fn redact_yaml_value(value: &mut serde_yaml::Value, active_token: Option<&str>) -> bool {
    let mut changed = false;
    match value {
        serde_yaml::Value::Mapping(map) => {
            let has_secret_sibling = map
                .keys()
                .filter_map(serde_yaml::Value::as_str)
                .any(is_sensitive_key);
            for (k, v) in map.iter_mut() {
                if let Some(key_str) = k.as_str() {
                    if is_sensitive_key(key_str) {
                        if !v.is_null() && !v.is_bool() {
                            if v.as_str() != Some(REDACTED) {
                                *v = serde_yaml::Value::String(REDACTED.to_string());
                                changed = true;
                            }
                        }
                        continue;
                    }
                    if has_secret_sibling && key_str.eq_ignore_ascii_case("username") && v.is_string() {
                        if v.as_str() != Some(REDACTED) {
                            *v = serde_yaml::Value::String(REDACTED.to_string());
                            changed = true;
                        }
                        continue;
                    }
                }
                if redact_yaml_value(v, active_token) {
                    changed = true;
                }
            }
        }
        serde_yaml::Value::Sequence(items) => {
            for item in items.iter_mut() {
                if redact_yaml_value(item, active_token) {
                    changed = true;
                }
            }
        }
        serde_yaml::Value::String(s) => {
            let next = redact_string_secrets_non_yaml(s, active_token);
            if next != *s {
                *s = next;
                changed = true;
            }
        }
        _ => {}
    }
    changed
}

/// Redacts inline secrets from a string (URLs, Bearer headers, age/PEM keys, flow/block YAML, active token).
pub fn redact_string_secrets(input: &str, active_token: Option<&str>) -> String {
    // 1) If the string parses as a structured YAML Mapping or Sequence (covers BOTH
    // flow-style `{ name: x, password: "..." }` and multi-line block YAML), recursively
    // redact it via `serde_yaml` so inline flow maps can never leak credentials.
    let trimmed = input.trim();
    if trimmed.contains(':')
        && (trimmed.starts_with('{')
            || trimmed.starts_with('[')
            || trimmed.contains('\n')
            || trimmed.starts_with("- "))
    {
        if let Ok(mut yaml_val) = serde_yaml::from_str::<serde_yaml::Value>(trimmed) {
            if matches!(
                yaml_val,
                serde_yaml::Value::Mapping(_) | serde_yaml::Value::Sequence(_)
            ) {
                if redact_yaml_value(&mut yaml_val, active_token) {
                    if let Ok(serialized) = serde_yaml::to_string(&yaml_val) {
                        return redact_string_secrets_non_yaml(serialized.trim_end(), active_token);
                    }
                }
            }
        }
    }

    let mut s = redact_string_secrets_non_yaml(input, active_token);
    if s.contains(':') {
        s = redact_yaml_secret_lines(&s);
    }
    s
}

/// Sanitizes `app_rules::AppRoutingConfig` for read-only MCP inspection: strips all
/// secrets from cross-subscription `static_proxies[*].raw_yaml` structurally.
pub fn sanitize_app_routing_for_mcp(
    mut cfg: crate::app_rules::AppRoutingConfig,
) -> crate::app_rules::AppRoutingConfig {
    for sp in &mut cfg.static_proxies {
        sp.raw_yaml = redact_string_secrets(&sp.raw_yaml, None);
    }
    cfg
}

/// Enforces the Tier 2 vs Tier 3 privilege boundary for `billow_save_app_routing` (R8, R11):
/// Controlled-write MCP callers MUST NOT add, enable, disable, modify, or remove any rule
/// with `kill_switch == true` (per-app persistent WFP Kill Switch requires FullOps/manual UI).
pub fn validate_controlled_write_app_routing_no_kill_switch_change(
    current: &crate::app_rules::AppRoutingConfig,
    next: &crate::app_rules::AppRoutingConfig,
) -> Result<(), String> {
    let cur_norm = current.clone().normalized();
    let next_norm = next.clone().normalized();

    let cur_ks: Vec<&crate::app_rules::AppRule> = cur_norm
        .rules
        .iter()
        .filter(|r| r.kill_switch)
        .collect();
    let next_ks: Vec<&crate::app_rules::AppRule> = next_norm
        .rules
        .iter()
        .filter(|r| r.kill_switch)
        .collect();

    // Disabling app routing globally while any kill_switch rule exists effectively alters KS state.
    if cur_norm.enabled != next_norm.enabled && (!cur_ks.is_empty() || !next_ks.is_empty()) {
        return Err(
            "安全限制：受控写操作 `billow_save_app_routing` 禁止启停包含 Kill Switch 的分应用规则集，请在桌面端手动修改"
                .to_string(),
        );
    }

    if cur_ks.len() != next_ks.len() {
        return Err(
            "安全限制：受控写操作 `billow_save_app_routing` 禁止新增、关闭或删除启用 Kill Switch 的规则，请在桌面端手动修改"
                .to_string(),
        );
    }

    for cur_rule in &cur_ks {
        let matched = next_ks.iter().find(|r| r.id == cur_rule.id);
        match matched {
            Some(next_rule) if *next_rule == *cur_rule => {}
            _ => {
                return Err(format!(
                    "安全限制：受控写操作 `billow_save_app_routing` 禁止变更已启用 Kill Switch 的规则「{}」，请在桌面端手动修改",
                    cur_rule.name
                ));
            }
        }
    }
    Ok(())
}

fn redact_string_secrets_non_yaml(input: &str, active_token: Option<&str>) -> String {
    let mut s = input.to_string();
    if let Some(tok) = active_token.map(str::trim).filter(|t| t.len() >= 8) {
        if s.contains(tok) {
            s = s.replace(tok, REDACTED);
        }
    }
    // Redact PEM private key blocks.
    if s.contains("PRIVATE KEY-----") {
        let mut out = String::with_capacity(s.len());
        let mut in_key = false;
        for line in s.lines() {
            if line.contains("-----BEGIN") && line.contains("PRIVATE KEY-----") {
                in_key = true;
                out.push_str(REDACTED);
                out.push('\n');
                continue;
            }
            if in_key {
                if line.contains("-----END") && line.contains("PRIVATE KEY-----") {
                    in_key = false;
                }
                continue;
            }
            out.push_str(line);
            out.push('\n');
        }
        if !s.ends_with('\n') && out.ends_with('\n') {
            out.pop();
        }
        s = out;
    }
    // Redact AGE-SECRET-KEY-... literals.
    if s.contains("AGE-SECRET-KEY-") {
        let mut result = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(idx) = rest.find("AGE-SECRET-KEY-") {
            result.push_str(&rest[..idx]);
            result.push_str(REDACTED);
            let after = &rest[idx + "AGE-SECRET-KEY-".len()..];
            let end = after
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .unwrap_or(after.len());
            rest = &after[end..];
        }
        result.push_str(rest);
        s = result;
    }
    // Redact `Bearer <token>` patterns.
    if s.to_ascii_lowercase().contains("bearer ") {
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(pos) = rest.to_ascii_lowercase().find("bearer ") {
            out.push_str(&rest[..pos]);
            out.push_str("Bearer ");
            out.push_str(REDACTED);
            let after = &rest[pos + 7..];
            let end = after
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']'))
                .unwrap_or(after.len());
            rest = &after[end..];
        }
        out.push_str(rest);
        s = out;
    }
    // Redact URL userinfo (`scheme://user:pass@host`) and sensitive query params.
    if s.contains("://") {
        s = redact_urls_in_text(&s);
    }
    s
}

fn redact_urls_in_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        // Find start of scheme.
        let before = &rest[..pos];
        let scheme_start = before
            .rfind(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
            .map(|i| i + 1)
            .unwrap_or(0);
        out.push_str(&rest[..scheme_start]);
        let url_start = &rest[scheme_start..];
        let url_end = url_start
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}'))
            .unwrap_or(url_start.len());
        let candidate = &url_start[..url_end];
        out.push_str(&redact_single_url(candidate));
        rest = &url_start[url_end..];
    }
    out.push_str(rest);
    out
}

fn redact_single_url(raw: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    let mut changed = false;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let _ = parsed.set_username("REDACTED");
        let _ = parsed.set_password(None);
        changed = true;
    }
    if parsed.query().is_some() {
        let pairs: Vec<(String, String)> = parsed
            .query_pairs()
            .map(|(k, v)| {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "token"
                        | "password"
                        | "passwd"
                        | "pass"
                        | "secret"
                        | "key"
                        | "apikey"
                        | "api_key"
                        | "auth"
                        | "uuid"
                        | "access_token"
                        | "sub"
                        | "sid"
                ) || kl.contains("token")
                    || kl.contains("secret")
                    || kl.contains("password")
                {
                    changed = true;
                    (k.into_owned(), REDACTED.to_string())
                } else {
                    (k.into_owned(), v.into_owned())
                }
            })
            .collect();
        if changed {
            let encoded = pairs
                .into_iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&");
            parsed.set_query(if encoded.is_empty() {
                None
            } else {
                Some(&encoded)
            });
        }
    }
    if changed {
        parsed.to_string()
    } else {
        raw.to_string()
    }
}

fn redact_yaml_secret_lines(text: &str) -> String {
    let mut changed = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let prefix_len = line.len() - trimmed.len();
            let key_part = trimmed.strip_prefix("- ").unwrap_or(trimmed);
            if let Some((k, v)) = key_part.split_once(':') {
                let k_clean = k.trim().trim_matches(|c| c == '"' || c == '\'');
                let v_clean = v.trim();
                if !k_clean.is_empty()
                    && !v_clean.is_empty()
                    && v_clean != REDACTED
                    && !v_clean.starts_with('{')
                    && !v_clean.starts_with('[')
                    && is_sensitive_key(k_clean)
                {
                    changed = true;
                    let dash = if trimmed.starts_with("- ") { "- " } else { "" };
                    return format!("{}{dash}{k}: {REDACTED}", &line[..prefix_len]);
                }
            }
            line.to_string()
        })
        .collect();
    if changed {
        let mut joined = lines.join("\n");
        if text.ends_with('\n') {
            joined.push('\n');
        }
        joined
    } else {
        text.to_string()
    }
}

/// Recursively redacts all sensitive fields and embedded secret strings in `value`.
pub fn redact_json_value(value: &mut Value, active_token: Option<&str>) {
    match value {
        Value::Object(map) => {
            let has_password_sibling = map.keys().any(|k| is_sensitive_key(k));
            for (k, v) in map.iter_mut() {
                if is_sensitive_key(k) {
                    if !v.is_null() && !matches!(v, Value::Bool(_)) {
                        *v = Value::String(REDACTED.to_string());
                    }
                    continue;
                }
                // Strip username if it sits alongside a credential field (e.g. inbound/proxy auth).
                if has_password_sibling && k.eq_ignore_ascii_case("username") && v.is_string() {
                    *v = Value::String(REDACTED.to_string());
                    continue;
                }
                redact_json_value(v, active_token);
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                redact_json_value(item, active_token);
            }
        }
        Value::String(s) => {
            *s = redact_string_secrets(s, active_token);
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Rolling Audit Log (`mcp-audit.jsonl`) (R11)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpAuditEntry {
    pub timestamp_ms: u64,
    pub transport: String,
    pub client_name: String,
    pub tool: String,
    pub tier: String,
    pub decision: String,
    pub redacted_args: Value,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct McpAuditLogger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl McpAuditLogger {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self, mut entry: McpAuditEntry, active_token: Option<&str>) {
        redact_json_value(&mut entry.redacted_args, active_token);
        if let Some(err) = entry.error.as_mut() {
            *err = redact_string_secrets(err, active_token);
        }
        let Ok(line) = serde_json::to_string(&entry) else {
            return;
        };
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "{line}");
        }
        self.rotate_if_needed_locked();
    }

    fn rotate_if_needed_locked(&self) {
        let Ok(meta) = fs::metadata(&self.path) else {
            return;
        };
        if meta.len() <= MAX_AUDIT_FILE_BYTES {
            return;
        }
        let Ok(content) = fs::read_to_string(&self.path) else {
            return;
        };
        let lines: Vec<&str> = content.lines().collect();
        let keep_from = lines.len().saturating_sub(AUDIT_RETAIN_LINES);
        let trimmed = lines[keep_from..].join("\n") + "\n";
        let tmp = self.path.with_extension("jsonl.tmp");
        if fs::write(&tmp, trimmed).is_ok() {
            let _ = fs::rename(&tmp, &self.path);
        }
    }

    pub fn read_recent(&self, limit: usize) -> Vec<McpAuditEntry> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(content) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let cap = limit.clamp(1, 500);
        content
            .lines()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str::<McpAuditEntry>(l).ok())
            .take(cap)
            .collect()
    }
}

// ---------------------------------------------------------------------------
// High-Risk Interactive Confirmation Gate (Desktop 60s timeout / Headless Deny)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpConfirmRequest {
    pub request_id: String,
    pub client_name: String,
    pub transport: String,
    pub tool: String,
    pub action_summary: String,
    pub impact_summary: String,
    pub redacted_args: Value,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmOutcome {
    Approved,
    DeniedByUser,
    TimedOut,
    HeadlessDenied,
}

struct PendingConfirm {
    decision: Option<bool>,
}

/// Coordinates blocking MCP `full_ops` calls with the desktop interactive modal.
pub struct McpConfirmGate {
    headless: bool,
    seq: AtomicU64,
    pending: Mutex<HashMap<String, (McpConfirmRequest, Arc<(Mutex<PendingConfirm>, Condvar)>)>>,
    notifier: Mutex<Option<Arc<dyn Fn(McpConfirmRequest) + Send + Sync>>>,
}

impl McpConfirmGate {
    pub fn desktop() -> Self {
        Self {
            headless: false,
            seq: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            notifier: Mutex::new(None),
        }
    }

    pub fn headless() -> Self {
        Self {
            headless: true,
            seq: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            notifier: Mutex::new(None),
        }
    }

    pub fn is_headless(&self) -> bool {
        self.headless
    }

    pub fn set_notifier(&self, cb: Arc<dyn Fn(McpConfirmRequest) + Send + Sync>) {
        let mut slot = self.notifier.lock().unwrap_or_else(|p| p.into_inner());
        *slot = Some(cb);
    }

    /// Blocks waiting for desktop user approval up to `timeout`; defaults to deny on timeout.
    pub fn request_confirmation(
        &self,
        client_name: &str,
        transport: &str,
        tool: &str,
        action_summary: &str,
        impact_summary: &str,
        redacted_args: Value,
        timeout: Duration,
    ) -> ConfirmOutcome {
        if self.headless {
            return ConfirmOutcome::HeadlessDenied;
        }
        let notifier = {
            let slot = self.notifier.lock().unwrap_or_else(|p| p.into_inner());
            slot.clone()
        };
        let Some(notify) = notifier else {
            // No UI confirmation channel wired => fail-closed.
            return ConfirmOutcome::HeadlessDenied;
        };

        let now = now_ms();
        let id_num = self.seq.fetch_add(1, Ordering::SeqCst);
        let request_id = format!("mcp-confirm-{now}-{id_num}");
        let expires_at_ms = now.saturating_add(timeout.as_millis() as u64);

        let waiter = Arc::new((Mutex::new(PendingConfirm { decision: None }), Condvar::new()));
        let req = McpConfirmRequest {
            request_id: request_id.clone(),
            client_name: client_name.to_string(),
            transport: transport.to_string(),
            tool: tool.to_string(),
            action_summary: action_summary.to_string(),
            impact_summary: impact_summary.to_string(),
            redacted_args,
            created_at_ms: now,
            expires_at_ms,
        };
        {
            let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            map.insert(request_id.clone(), (req.clone(), Arc::clone(&waiter)));
        }
        notify(req);

        let (lock, cv) = &*waiter;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let deadline = Instant::now() + timeout;
        while guard.decision.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, res) = cv
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|p| p.into_inner());
            guard = next;
            if res.timed_out() {
                break;
            }
        }
        let decision = guard.decision;
        drop(guard);

        {
            let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            map.remove(&request_id);
        }

        match decision {
            Some(true) => ConfirmOutcome::Approved,
            Some(false) => ConfirmOutcome::DeniedByUser,
            None => ConfirmOutcome::TimedOut,
        }
    }

    /// Resolves a pending confirmation request from the desktop frontend modal.
    pub fn respond(&self, request_id: &str, approved: bool) -> bool {
        let waiter = {
            let map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            map.get(request_id).map(|(_, w)| Arc::clone(w))
        };
        let Some(waiter) = waiter else {
            return false;
        };
        let (lock, cv) = &*waiter;
        let mut guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        guard.decision = Some(approved);
        cv.notify_all();
        true
    }

    /// Returns all currently active pending confirmation requests (ordered oldest-first)
    /// so lightweight mode can hydrate modals after recreating the main window (R11).
    pub fn list_pending(&self) -> Vec<McpConfirmRequest> {
        let now = now_ms();
        let map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let mut items: Vec<McpConfirmRequest> = map
            .values()
            .filter(|(req, _)| req.expires_at_ms > now)
            .map(|(req, _)| req.clone())
            .collect();
        items.sort_by_key(|r| r.created_at_ms);
        items
    }
}

// ---------------------------------------------------------------------------
// MCP Tool Catalog & Backend Trait
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct McpToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub tier: McpPermissionTier,
    pub impact_summary: &'static str,
    pub input_schema: Value,
}

/// Returns the complete Billow MCP tool catalog spanning all 3 tiers (R11).
pub fn tool_catalog() -> Vec<McpToolSpec> {
    vec![
        // --- Tier 1: Readonly observation & diagnostics ---
        McpToolSpec {
            name: "billow_get_status",
            description: "Query Billow runtime status, active engine/mode, takeover mode, LAN guard, WSL proxy, and Exit Guard overview.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only status query",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_list_profiles",
            description: "List configured profiles and subscription metadata (credentials and secret URLs redacted).",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only profile overview",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_list_groups",
            description: "List proxy groups, selected nodes, and latest measured delays.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only proxy group list",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_list_connections",
            description: "List active connections including process lineage, match origin, app rule ID, and inbound attribution.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only connection query",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional substring filter" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            }),
        },
        McpToolSpec {
            name: "billow_get_process_tree",
            description: "Fetch bounded process lineage tree snapshot from Billow Rust kernel (gracefully degrades on Mihomo).",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only process tree query",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "enum": ["managed", "cli", "all"] },
                    "onlyWithConnections": { "type": "boolean" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_get_connection_diagnostics",
            description: "Fetch structured connection anomaly diagnostics and context-aware one-click fix suggestions.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only connection diagnostics query",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 512 },
                    "code": { "type": "string" },
                    "process": { "type": "string" },
                    "inbound": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_list_rules",
            description: "List active routing rules, hit counters, custom visual rules, and per-app routing rules (redacted).",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only rules overview",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_get_traffic_stats",
            description: "Query traffic history and traffic insights summary.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only traffic stats",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_get_logs",
            description: "Read recent redacted Billow/kernel log entries.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only log query",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "level": { "type": "string", "enum": ["all", "info", "warning", "error"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 }
                }
            }),
        },
        McpToolSpec {
            name: "billow_list_inbounds",
            description: "List custom local proxy inbounds and WSL 2 proxy status (credentials stripped).",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only inbound list",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_list_shims",
            description: "List persisted CLI command shim definitions.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only CLI shims list",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_get_exit_guard_status",
            description: "Query AI & Exit Risk Guard status, rules, baselines, and active alerts.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only Exit Guard status",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_diagnose_dns",
            description: "Run an on-demand DNS comparison query (kernel DNS vs direct DNS).",
            tier: McpPermissionTier::Readonly,
            impact_summary: "On-demand read-only DNS diagnostic",
            input_schema: json!({
                "type": "object",
                "required": ["name"],
                "properties": {
                    "name": { "type": "string" },
                    "qtype": { "type": "string", "default": "A" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_diagnose_exit_ip",
            description: "Run an on-demand exit IP and risk assessment diagnostic.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "On-demand read-only exit IP diagnostic",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "withDetails": { "type": "boolean", "default": true }
                }
            }),
        },
        McpToolSpec {
            name: "billow_diagnose_service_probe",
            description: "Run an on-demand AI & streaming service availability probe.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "On-demand read-only service probe",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "services": { "type": "array", "items": { "type": "string" } }
                }
            }),
        },
        McpToolSpec {
            name: "billow_diagnose_leak_test",
            description: "Run an on-demand DNS/IPv6/WebRTC leak test.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "On-demand read-only leak test",
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        McpToolSpec {
            name: "billow_match_rule",
            description: "Simulate which routing rule matches a target host/IP/port/process.",
            tier: McpPermissionTier::Readonly,
            impact_summary: "Read-only rule match simulation",
            input_schema: json!({
                "type": "object",
                "required": ["host"],
                "properties": {
                    "host": { "type": "string" },
                    "port": { "type": "integer" },
                    "network": { "type": "string", "enum": ["tcp", "udp"] },
                    "process": { "type": "string" }
                }
            }),
        },
        // --- Tier 2: Controlled Write ---
        McpToolSpec {
            name: "billow_select_node",
            description: "Switch the selected proxy node in a strategy group.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Switches outbound node for a proxy group",
            input_schema: json!({
                "type": "object",
                "required": ["group", "node"],
                "properties": {
                    "group": { "type": "string" },
                    "node": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_set_mode",
            description: "Switch Billow outbound mode (rule | global | direct).",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Changes outbound routing mode",
            input_schema: json!({
                "type": "object",
                "required": ["mode"],
                "properties": {
                    "mode": { "type": "string", "enum": ["rule", "global", "direct"] }
                }
            }),
        },
        McpToolSpec {
            name: "billow_test_group",
            description: "Trigger latency testing for a specific proxy group or all nodes.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Triggers latency probe against nodes",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "group": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_save_visual_rules",
            description: "Update custom visual routing rules.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Updates visual routing rules and reloads kernel",
            input_schema: json!({
                "type": "object",
                "required": ["rules"],
                "properties": {
                    "rules": { "type": "array", "items": { "type": "object" } }
                }
            }),
        },
        McpToolSpec {
            name: "billow_save_app_routing",
            description: "Update per-application fine-grained routing rules and split-lanes.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Updates per-application routing rules and reloads kernel",
            input_schema: json!({
                "type": "object",
                "required": ["config"],
                "properties": {
                    "config": { "type": "object" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_manage_shim",
            description: "Add, edit, enable, disable, or remove a CLI command shim definition.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Modifies CLI shim configuration",
            input_schema: json!({
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["save", "remove", "enable", "disable"] },
                    "name": { "type": "string" },
                    "entry": { "type": "object" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_refresh_profile",
            description: "Refresh active or specified subscription profile and rule providers.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Fetches latest subscription/provider updates",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "profileId": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_exit_guard_pause",
            description: "Pause Exit Guard enforcement for a rule or globally (default 30 minutes).",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Temporarily pauses Exit Guard checks/circuit breakers",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "ruleId": { "type": "string" },
                    "durationSecs": { "type": "integer", "minimum": 60, "maximum": 86400 }
                }
            }),
        },
        McpToolSpec {
            name: "billow_exit_guard_resume",
            description: "Resume paused Exit Guard enforcement for a rule or globally.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Resumes Exit Guard checks",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "ruleId": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_exit_guard_adopt_baseline",
            description: "Adopt the currently observed clean exit IP/country as the new Exit Guard baseline.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Updates Exit Guard drift baseline",
            input_schema: json!({
                "type": "object",
                "required": ["ruleId"],
                "properties": {
                    "ruleId": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_close_connections",
            description: "Close one active connection by ID or close all active connections.",
            tier: McpPermissionTier::ControlledWrite,
            impact_summary: "Closes active proxy connections",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" }
                }
            }),
        },
        // --- Tier 3: Full Ops (Interactive Confirmation Required on Desktop; Denied on Headless) ---
        McpToolSpec {
            name: "billow_import_profile",
            description: "Import a new subscription URL or local YAML profile (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Imports a new external subscription or YAML configuration into Billow",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "name": { "type": "string" },
                    "content": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_delete_profile",
            description: "Permanently delete a profile by ID (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Deletes a stored profile and its overrides",
            input_schema: json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_switch_profile",
            description: "Switch the active profile by name or ID (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Switches active proxy profile and reloads running kernel",
            input_schema: json!({
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_set_system_proxy",
            description: "Enable or disable OS system proxy takeover (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Modifies operating system proxy settings",
            input_schema: json!({
                "type": "object",
                "required": ["enabled"],
                "properties": {
                    "enabled": { "type": "boolean" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_set_tun",
            description: "Enable or disable TUN transparent traffic takeover (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Modifies system TUN virtual network interface and routing table",
            input_schema: json!({
                "type": "object",
                "required": ["enabled"],
                "properties": {
                    "enabled": { "type": "boolean" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_set_allow_lan",
            description: "Enable or disable LAN proxy sharing on the main port (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Exposes or restricts main proxy port on LAN interfaces",
            input_schema: json!({
                "type": "object",
                "required": ["enabled"],
                "properties": {
                    "enabled": { "type": "boolean" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_set_kill_switch",
            description: "Enable or disable Kill Switch (requires desktop confirmation; never invokes unlock-all).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Modifies Kill Switch network leak protection rules",
            input_schema: json!({
                "type": "object",
                "required": ["enabled"],
                "properties": {
                    "enabled": { "type": "boolean" },
                    "allowLan": { "type": "boolean" }
                }
            }),
        },
        McpToolSpec {
            name: "billow_save_custom_inbounds",
            description: "Add, edit, or remove custom local proxy inbounds (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Modifies local proxy listeners and Windows inbound firewall rules",
            input_schema: json!({
                "type": "object",
                "required": ["inbounds"],
                "properties": {
                    "inbounds": { "type": "array", "items": { "type": "object" } }
                }
            }),
        },
        McpToolSpec {
            name: "billow_set_wsl_proxy",
            description: "Enable, disable, or reconfigure the Windows WSL 2 proxy channel (requires desktop confirmation).",
            tier: McpPermissionTier::FullOps,
            impact_summary: "Modifies WSL 2 proxy listener and scoped Windows firewall rules",
            input_schema: json!({
                "type": "object",
                "required": ["config"],
                "properties": {
                    "config": { "type": "object" }
                }
            }),
        },
    ]
}

fn is_forbidden_tool_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase().replace('-', "_");
    lower.contains("unlock_all")
        || lower.contains("emergency_unlock")
        || lower == "unlock"
}

/// Host backend implementing actual Billow operations for MCP tool calls.
pub trait McpBackend: Send + Sync {
    fn server_version(&self) -> String;
    fn call_tool(&self, name: &str, args: Value) -> Result<Value, String>;
}

/// Shared MCP JSON-RPC 2.0 protocol dispatcher with permissions, confirmation, redaction, and audit.
pub struct McpServer {
    config: Mutex<McpConfig>,
    config_path: PathBuf,
    audit: Arc<McpAuditLogger>,
    confirm_gate: Arc<McpConfirmGate>,
    backend: Arc<dyn McpBackend>,
    tools: BTreeMap<String, McpToolSpec>,
}

impl McpServer {
    pub fn new(
        config: McpConfig,
        config_path: PathBuf,
        audit_path: PathBuf,
        confirm_gate: Arc<McpConfirmGate>,
        backend: Arc<dyn McpBackend>,
    ) -> Self {
        let mut cfg = config.normalized();
        cfg.ensure_token();
        let tools = tool_catalog()
            .into_iter()
            .map(|spec| (spec.name.to_string(), spec))
            .collect();
        Self {
            config: Mutex::new(cfg),
            config_path,
            audit: Arc::new(McpAuditLogger::new(audit_path)),
            confirm_gate,
            backend,
            tools,
        }
    }

    pub fn config(&self) -> McpConfig {
        self.config.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn update_config(&self, update: McpConfigUpdate) -> Result<McpConfig, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(v) = update.stdio_enabled {
            cfg.stdio_enabled = v;
        }
        if let Some(v) = update.http_enabled {
            cfg.http_enabled = v;
        }
        if let Some(v) = update.http_port {
            if v < 1024 {
                return Err("MCP HTTP 端口必须在 1024..=65535 范围内".to_string());
            }
            cfg.http_port = v;
        }
        if let Some(v) = update.permission_tier {
            cfg.permission_tier = v;
        }
        if let Some(v) = update.confirm_timeout_secs {
            cfg.confirm_timeout_secs =
                v.clamp(MIN_CONFIRM_TIMEOUT_SECS, MAX_CONFIRM_TIMEOUT_SECS);
        }
        cfg.ensure_token();
        let cloned = cfg.clone();
        save_config(&self.config_path, &cloned)?;
        Ok(cloned)
    }

    pub fn replace_config_from_backup(&self, backup_value: Option<&Value>) -> Result<McpConfig, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|p| p.into_inner());
        cfg.apply_backup_value(backup_value);
        cfg.ensure_token();
        let cloned = cfg.clone();
        save_config(&self.config_path, &cloned)?;
        Ok(cloned)
    }

    pub fn reset_token(&self) -> Result<McpConfig, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|p| p.into_inner());
        cfg.bearer_token = generate_bearer_token();
        let cloned = cfg.clone();
        save_config(&self.config_path, &cloned)?;
        Ok(cloned)
    }

    pub fn verify_bearer(&self, auth_header: Option<&str>) -> bool {
        let cfg = self.config();
        verify_bearer_header(auth_header, &cfg.bearer_token)
    }

    pub fn confirm_gate(&self) -> &Arc<McpConfirmGate> {
        &self.confirm_gate
    }

    pub fn audit_logs(&self, limit: usize) -> Vec<McpAuditEntry> {
        self.audit.read_recent(limit)
    }

    pub fn status_view(
        &self,
        http_running: bool,
        ipc_endpoint: Option<String>,
        last_error: Option<String>,
    ) -> McpStatusView {
        let cfg = self.config();
        let masked = mask_token(&cfg.bearer_token);
        McpStatusView {
            stdio_enabled: cfg.stdio_enabled,
            http_enabled: cfg.http_enabled,
            http_running,
            http_listen_addr: format!("127.0.0.1:{}", cfg.http_port),
            http_endpoint_url: format!("http://127.0.0.1:{}/mcp", cfg.http_port),
            http_port: cfg.http_port,
            permission_tier: cfg.permission_tier,
            confirm_timeout_secs: cfg.confirm_timeout_secs,
            headless: self.confirm_gate.is_headless(),
            has_token: !cfg.bearer_token.is_empty(),
            token_masked: masked.clone(),
            ipc_endpoint,
            tool_count: self.tools.len(),
            stdio_client_config: build_stdio_client_config(),
            http_client_config_masked: build_http_client_config(cfg.http_port, &masked),
            last_error,
        }
    }

    /// Handles one JSON-RPC 2.0 request string. Returns `None` for notifications.
    pub fn handle_jsonrpc_str(
        &self,
        raw: &str,
        transport: &str,
        client_name: &str,
    ) -> Option<String> {
        let parsed: Value = match serde_json::from_str(raw) {
            Ok(v) => v,
            Err(err) => {
                return Some(
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("Parse error: {err}") }
                    })
                    .to_string(),
                );
            }
        };
        self.handle_jsonrpc_value(parsed, transport, client_name)
            .map(|v| v.to_string())
    }

    pub fn handle_jsonrpc_value(
        &self,
        req: Value,
        transport: &str,
        client_name: &str,
    ) -> Option<Value> {
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no `id` and expect no JSON-RPC response.
        if id.is_none() || method == "notifications/initialized" || method.starts_with("notifications/") {
            return None;
        }
        let id = id.unwrap_or(Value::Null);

        if transport == "stdio" && !self.config().stdio_enabled {
            return Some(jsonrpc_error(
                id,
                -32001,
                "MCP stdio transport is disabled in Billow settings",
            ));
        }

        match method {
            "initialize" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "billow-mcp",
                        "version": self.backend.server_version()
                    }
                }
            })),
            "ping" => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            })),
            "tools/list" => {
                let tools: Vec<Value> = self
                    .tools
                    .values()
                    .map(|spec| {
                        json!({
                            "name": spec.name,
                            "description": spec.description,
                            "inputSchema": spec.input_schema,
                            "annotations": {
                                "readOnlyHint": spec.tier == McpPermissionTier::Readonly,
                                "destructiveHint": spec.tier == McpPermissionTier::FullOps,
                                "tier": spec.tier.as_str()
                            }
                        })
                    })
                    .collect();
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": tools }
                }))
            }
            "tools/call" => Some(self.handle_tool_call(id, params, transport, client_name)),
            other => Some(jsonrpc_error(
                id,
                -32601,
                &format!("Method not found: {other}"),
            )),
        }
    }

    fn handle_tool_call(
        &self,
        id: Value,
        params: Value,
        transport: &str,
        client_name: &str,
    ) -> Value {
        let started = Instant::now();
        let tool_name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let cfg = self.config();
        let active_token = (!cfg.bearer_token.is_empty()).then_some(cfg.bearer_token.as_str());
        let mut redacted_args = args.clone();
        redact_json_value(&mut redacted_args, active_token);

        // Hard security redline: NEVER allow silent `unlock-all` via MCP (R11).
        if is_forbidden_tool_name(&tool_name) {
            let msg = "安全限制：禁止通过 MCP 调用 unlock-all 解除持久化网络锁，请在桌面设置或管理员 CLI 中手动执行";
            self.audit.record(
                McpAuditEntry {
                    timestamp_ms: now_ms(),
                    transport: transport.to_string(),
                    client_name: client_name.to_string(),
                    tool: tool_name,
                    tier: "forbidden".to_string(),
                    decision: "denied_forbidden".to_string(),
                    redacted_args,
                    duration_ms: started.elapsed().as_millis() as u64,
                    error: Some(msg.to_string()),
                },
                active_token,
            );
            return jsonrpc_error(id, -32003, msg);
        }

        let Some(spec) = self.tools.get(&tool_name) else {
            return jsonrpc_error(id, -32602, &format!("Unknown MCP tool: {tool_name}"));
        };

        // 1) Tier authorization check.
        if !cfg.permission_tier.allows(spec.tier) {
            let msg = format!(
                "权限不足：工具「{}」需要 {} 权限，当前 MCP 权限档位为 {}",
                spec.name,
                spec.tier.as_str(),
                cfg.permission_tier.as_str()
            );
            self.audit.record(
                McpAuditEntry {
                    timestamp_ms: now_ms(),
                    transport: transport.to_string(),
                    client_name: client_name.to_string(),
                    tool: spec.name.to_string(),
                    tier: spec.tier.as_str().to_string(),
                    decision: "denied_permission".to_string(),
                    redacted_args,
                    duration_ms: started.elapsed().as_millis() as u64,
                    error: Some(msg.clone()),
                },
                active_token,
            );
            return jsonrpc_error(id, -32001, &msg);
        }

        // 2) High-risk confirmation gate for `full_ops`.
        if spec.tier == McpPermissionTier::FullOps {
            let timeout = Duration::from_secs(cfg.confirm_timeout_secs);
            let outcome = self.confirm_gate.request_confirmation(
                client_name,
                transport,
                spec.name,
                spec.description,
                spec.impact_summary,
                redacted_args.clone(),
                timeout,
            );
            match outcome {
                ConfirmOutcome::Approved => {}
                ConfirmOutcome::HeadlessDenied => {
                    let msg = format!(
                        "无头环境安全策略：当前环境无桌面交互确认通道，已默认拒绝高危 MCP 工具「{}」",
                        spec.name
                    );
                    self.audit.record(
                        McpAuditEntry {
                            timestamp_ms: now_ms(),
                            transport: transport.to_string(),
                            client_name: client_name.to_string(),
                            tool: spec.name.to_string(),
                            tier: spec.tier.as_str().to_string(),
                            decision: "denied_headless".to_string(),
                            redacted_args,
                            duration_ms: started.elapsed().as_millis() as u64,
                            error: Some(msg.clone()),
                        },
                        active_token,
                    );
                    return jsonrpc_error(id, -32002, &msg);
                }
                ConfirmOutcome::DeniedByUser => {
                    let msg = format!("用户已在桌面确认弹窗中拒绝高危 MCP 工具「{}」", spec.name);
                    self.audit.record(
                        McpAuditEntry {
                            timestamp_ms: now_ms(),
                            transport: transport.to_string(),
                            client_name: client_name.to_string(),
                            tool: spec.name.to_string(),
                            tier: spec.tier.as_str().to_string(),
                            decision: "denied_user".to_string(),
                            redacted_args,
                            duration_ms: started.elapsed().as_millis() as u64,
                            error: Some(msg.clone()),
                        },
                        active_token,
                    );
                    return jsonrpc_error(id, -32002, &msg);
                }
                ConfirmOutcome::TimedOut => {
                    let msg = format!(
                        "高危 MCP 工具「{}」等待桌面确认超时（{}s），已默认拒绝",
                        spec.name, cfg.confirm_timeout_secs
                    );
                    self.audit.record(
                        McpAuditEntry {
                            timestamp_ms: now_ms(),
                            transport: transport.to_string(),
                            client_name: client_name.to_string(),
                            tool: spec.name.to_string(),
                            tier: spec.tier.as_str().to_string(),
                            decision: "denied_timeout".to_string(),
                            redacted_args,
                            duration_ms: started.elapsed().as_millis() as u64,
                            error: Some(msg.clone()),
                        },
                        active_token,
                    );
                    return jsonrpc_error(id, -32002, &msg);
                }
            }
        }

        // 3) Execute tool and recursively redact EVERY output field.
        let result = self.backend.call_tool(spec.name, args);
        let duration_ms = started.elapsed().as_millis() as u64;
        let should_audit = spec.tier != McpPermissionTier::Readonly;

        match result {
            Ok(mut payload) => {
                redact_json_value(&mut payload, active_token);
                if should_audit {
                    self.audit.record(
                        McpAuditEntry {
                            timestamp_ms: now_ms(),
                            transport: transport.to_string(),
                            client_name: client_name.to_string(),
                            tool: spec.name.to_string(),
                            tier: spec.tier.as_str().to_string(),
                            decision: "executed".to_string(),
                            redacted_args,
                            duration_ms,
                            error: None,
                        },
                        active_token,
                    );
                }
                let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": payload,
                        "isError": false
                    }
                })
            }
            Err(err) => {
                let safe_err = redact_string_secrets(&err, active_token);
                if should_audit {
                    self.audit.record(
                        McpAuditEntry {
                            timestamp_ms: now_ms(),
                            transport: transport.to_string(),
                            client_name: client_name.to_string(),
                            tool: spec.name.to_string(),
                            tier: spec.tier.as_str().to_string(),
                            decision: "error".to_string(),
                            redacted_args,
                            duration_ms,
                            error: Some(safe_err.clone()),
                        },
                        active_token,
                    );
                }
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": safe_err }],
                        "isError": true
                    }
                })
            }
        }
    }
}

fn jsonrpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Local-Only Streamable HTTP Server (Hardcoded 127.0.0.1, Zero Extra Crates)
// ---------------------------------------------------------------------------

/// Lightweight local Streamable HTTP server bound STRICTLY to `127.0.0.1:<port>`.
pub struct McpHttpServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl McpHttpServerHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(150));
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for McpHttpServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the local Streamable HTTP MCP listener strictly on `127.0.0.1:<port>`.
/// Note: The bind IP is hardcoded to `Ipv4Addr::LOCALHOST` and cannot be overridden (R11).
pub fn start_local_http_server(
    port: u16,
    server: Arc<McpServer>,
) -> Result<McpHttpServerHandle, String> {
    let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("无法在 127.0.0.1:{port} 启动 MCP HTTP 服务：{e}"))?;
    let actual_addr = listener
        .local_addr()
        .map_err(|e| format!("无法获取 MCP HTTP 监听地址：{e}"))?;
    // Defensive invariant check.
    if actual_addr.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) {
        return Err("安全断言失败：MCP HTTP 仅允许绑定 127.0.0.1".to_string());
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let join = std::thread::Builder::new()
        .name("billow-mcp-http".to_string())
        .spawn(move || {
            for incoming in listener.incoming() {
                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = incoming else {
                    continue;
                };
                if active.load(Ordering::Acquire) >= MAX_HTTP_CLIENTS {
                    continue;
                }
                let srv = Arc::clone(&server);
                let active_c = Arc::clone(&active);
                active_c.fetch_add(1, Ordering::AcqRel);
                let _ = std::thread::Builder::new()
                    .name("billow-mcp-http-conn".to_string())
                    .spawn(move || {
                        handle_http_connection(stream, &srv);
                        active_c.fetch_sub(1, Ordering::AcqRel);
                    });
            }
        })
        .map_err(|e| format!("无法启动 MCP HTTP 监听线程：{e}"))?;

    Ok(McpHttpServerHandle {
        addr: actual_addr,
        stop,
        join: Some(join),
    })
}

fn handle_http_connection(mut stream: TcpStream, server: &McpServer) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let Some((method, path, headers, body)) = read_http_request(&mut stream) else {
        let _ = write_http_response(
            &mut stream,
            400,
            "Bad Request",
            &[("Content-Type", "application/json")],
            br#"{"error":"bad_request"}"#,
        );
        return;
    };

    // DNS rebinding guard.
    if !is_loopback_host_header(headers.get("host").map(String::as_str)) {
        let _ = write_http_response(
            &mut stream,
            403,
            "Forbidden",
            &[("Content-Type", "application/json")],
            br#"{"error":"forbidden_host"}"#,
        );
        return;
    }

    // Constant-time Bearer Token authentication (missing/wrong => 401).
    let auth_header = headers.get("authorization").map(String::as_str);
    if !server.verify_bearer(auth_header) {
        let _ = write_http_response(
            &mut stream,
            401,
            "Unauthorized",
            &[
                ("Content-Type", "application/json"),
                ("WWW-Authenticate", "Bearer realm=\"billow-mcp\""),
            ],
            br#"{"error":"unauthorized"}"#,
        );
        return;
    }

    let clean_path = path.split('?').next().unwrap_or("");
    if clean_path != "/mcp" {
        let _ = write_http_response(
            &mut stream,
            404,
            "Not Found",
            &[("Content-Type", "application/json")],
            br#"{"error":"not_found"}"#,
        );
        return;
    }

    match method.as_str() {
        "POST" => {
            let client_name = headers
                .get("x-mcp-client")
                .or_else(|| headers.get("user-agent"))
                .map(|s| s.chars().take(64).collect::<String>())
                .unwrap_or_else(|| "http-client".to_string());
            let Ok(text) = std::str::from_utf8(&body) else {
                let _ = write_http_response(
                    &mut stream,
                    400,
                    "Bad Request",
                    &[("Content-Type", "application/json")],
                    br#"{"error":"invalid_utf8"}"#,
                );
                return;
            };
            match server.handle_jsonrpc_str(text, "http", &client_name) {
                Some(reply) => {
                    let _ = write_http_response(
                        &mut stream,
                        200,
                        "OK",
                        &[
                            ("Content-Type", "application/json; charset=utf-8"),
                            ("Cache-Control", "no-store"),
                        ],
                        reply.as_bytes(),
                    );
                }
                None => {
                    let _ = write_http_response(
                        &mut stream,
                        202,
                        "Accepted",
                        &[("Cache-Control", "no-store")],
                        b"",
                    );
                }
            }
        }
        "DELETE" => {
            let _ = write_http_response(&mut stream, 204, "No Content", &[], b"");
        }
        _ => {
            let _ = write_http_response(
                &mut stream,
                405,
                "Method Not Allowed",
                &[("Allow", "POST, DELETE"), ("Content-Type", "application/json")],
                br#"{"error":"method_not_allowed"}"#,
            );
        }
    }
}

fn read_http_request(
    stream: &mut TcpStream,
) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    let n = reader.read_line(&mut req_line).ok()?;
    if n == 0 || req_line.len() > 4096 {
        return None;
    }
    let mut parts = req_line.trim().split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let path = parts.next()?.to_string();

    let mut headers = HashMap::new();
    let mut total_header_bytes = n;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            break;
        }
        total_header_bytes += read;
        if total_header_bytes > MAX_HTTP_HEADER_BYTES {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        read_chunked_body(&mut reader, MAX_HTTP_BODY_BYTES)?
    } else {
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        if content_len > MAX_HTTP_BODY_BYTES {
            return None;
        }
        let mut buf = vec![0u8; content_len];
        if content_len > 0 {
            reader.read_exact(&mut buf).ok()?;
        }
        buf
    };
    Some((method, path, headers, body))
}

fn read_chunked_body<R: Read>(reader: &mut BufReader<R>, max_bytes: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        let n = reader.read_line(&mut size_line).ok()?;
        if n == 0 || size_line.len() > 256 {
            return None;
        }
        let size_hex = size_line
            .trim()
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_size = usize::from_str_radix(size_hex, 16).ok()?;
        if chunk_size == 0 {
            // Drain optional trailer headers until empty line.
            loop {
                let mut trailer = String::new();
                let t = reader.read_line(&mut trailer).ok()?;
                if t == 0 || trailer.trim_end_matches(['\r', '\n']).is_empty() {
                    break;
                }
            }
            break;
        }
        let next_total = out.len().checked_add(chunk_size)?;
        if next_total > max_bytes {
            return None;
        }
        let start = out.len();
        out.resize(next_total, 0);
        reader.read_exact(&mut out[start..]).ok()?;
        // Consume mandatory trailing CRLF (or LF) after chunk data.
        let mut crlf = String::new();
        let _ = reader.read_line(&mut crlf).ok()?;
    }
    Some(out)
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    struct MockBackend {
        secret_leak_payload: Value,
    }

    impl McpBackend for MockBackend {
        fn server_version(&self) -> String {
            "0.1.97-test".to_string()
        }

        fn call_tool(&self, name: &str, args: Value) -> Result<Value, String> {
            match name {
                "billow_get_status" => Ok(self.secret_leak_payload.clone()),
                "billow_set_mode" => Ok(json!({ "mode": args["mode"], "ok": true })),
                "billow_set_tun" => Ok(json!({ "tun": args["enabled"], "ok": true })),
                _ => Ok(json!({ "tool": name, "ok": true })),
            }
        }
    }

    fn test_server(
        dir: &Path,
        tier: McpPermissionTier,
        gate: Arc<McpConfirmGate>,
    ) -> Arc<McpServer> {
        let mut cfg = McpConfig {
            permission_tier: tier,
            confirm_timeout_secs: 15,
            ..Default::default()
        };
        cfg.ensure_token();
        let token = cfg.bearer_token.clone();
        let backend = Arc::new(MockBackend {
            secret_leak_payload: json!({
                "status": "running",
                "password": "super-secret-node-pass",
                "private_key": "-----BEGIN PRIVATE KEY-----\nMIIE...\n-----END PRIVATE KEY-----",
                "subscription_url": "https://user:pass@sub.example.com/clash?token=sub_secret_999&flag=1",
                "webdav_password": "wd-password-123",
                "nested": {
                    "username": "proxy-user",
                    "password": "proxy-password-456",
                    "age_key": "AGE-SECRET-KEY-1ABCDEF1234567890",
                    "note": format!("leaked {token} and Bearer another_tok")
                }
            }),
        });
        Arc::new(McpServer::new(
            cfg,
            dir.join("mcp-config.json"),
            dir.join("mcp-audit.jsonl"),
            gate,
            backend,
        ))
    }

    #[test]
    fn defaults_are_readonly_and_http_disabled() {
        let cfg = McpConfig::default();
        assert!(!cfg.http_enabled);
        assert_eq!(cfg.permission_tier, McpPermissionTier::Readonly);
        assert_eq!(cfg.confirm_timeout_secs, 60);
    }

    #[test]
    fn recursive_redaction_strips_all_credentials_keys_and_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let srv = test_server(dir.path(), McpPermissionTier::Readonly, Arc::new(McpConfirmGate::desktop()));
        let token = srv.config().bearer_token;

        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "billow_get_status", "arguments": {} }
        });
        let resp = srv.handle_jsonrpc_value(req, "stdio", "test").unwrap();
        let raw = resp.to_string();

        for secret in [
            "super-secret-node-pass",
            "MIIE...",
            "sub_secret_999",
            "user:pass@",
            "wd-password-123",
            "proxy-password-456",
            "AGE-SECRET-KEY-1ABCDEF1234567890",
            token.as_str(),
            "another_tok",
        ] {
            assert!(
                !raw.contains(secret),
                "MCP response leaked secret `{secret}`: {raw}"
            );
        }
        assert!(raw.contains("[REDACTED]"));
    }

    #[test]
    fn permission_tiers_and_forbidden_unlock_all_are_enforced_and_audited() {
        let dir = tempfile::tempdir().unwrap();
        let srv = test_server(dir.path(), McpPermissionTier::Readonly, Arc::new(McpConfirmGate::desktop()));

        // Readonly rejects controlled_write.
        let resp = srv
            .handle_jsonrpc_value(
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": "billow_set_mode", "arguments": { "mode": "global" } }
                }),
                "stdio",
                "claude-code",
            )
            .unwrap();
        assert_eq!(resp["error"]["code"], -32001);

        // Forbidden unlock-all is unconditionally rejected even in full_ops.
        srv.update_config(McpConfigUpdate {
            permission_tier: Some(McpPermissionTier::FullOps),
            ..Default::default()
        })
        .unwrap();
        let resp = srv
            .handle_jsonrpc_value(
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": { "name": "emergency_unlock_all", "arguments": {} }
                }),
                "stdio",
                "claude-code",
            )
            .unwrap();
        assert_eq!(resp["error"]["code"], -32003);

        let logs = srv.audit_logs(10);
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].decision, "denied_forbidden");
        assert_eq!(logs[1].decision, "denied_permission");
    }

    #[test]
    fn desktop_full_ops_requires_confirmation_and_headless_denies_by_default() {
        // 1) Headless mode unconditionally denies full_ops.
        let dir = tempfile::tempdir().unwrap();
        let headless_srv = test_server(
            dir.path(),
            McpPermissionTier::FullOps,
            Arc::new(McpConfirmGate::headless()),
        );
        let resp = headless_srv
            .handle_jsonrpc_value(
                json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": { "name": "billow_set_tun", "arguments": { "enabled": true } }
                }),
                "http",
                "cursor",
            )
            .unwrap();
        assert_eq!(resp["error"]["code"], -32002);
        assert_eq!(headless_srv.audit_logs(5)[0].decision, "denied_headless");

        // 2) Desktop mode approves & rejects interactively.
        let dir2 = tempfile::tempdir().unwrap();
        let gate = Arc::new(McpConfirmGate::desktop());
        let srv = test_server(dir2.path(), McpPermissionTier::FullOps, Arc::clone(&gate));

        // Reject case.
        let gate_r = Arc::clone(&gate);
        gate.set_notifier(Arc::new(move |req| {
            let g = Arc::clone(&gate_r);
            std::thread::spawn(move || {
                g.respond(&req.request_id, false);
            });
        }));
        let denied = srv
            .handle_jsonrpc_value(
                json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "tools/call",
                    "params": { "name": "billow_set_tun", "arguments": { "enabled": true } }
                }),
                "stdio",
                "cursor",
            )
            .unwrap();
        assert_eq!(denied["error"]["code"], -32002);
        assert_eq!(srv.audit_logs(5)[0].decision, "denied_user");

        // Approve case.
        let gate_a = Arc::clone(&gate);
        gate.set_notifier(Arc::new(move |req| {
            let g = Arc::clone(&gate_a);
            std::thread::spawn(move || {
                g.respond(&req.request_id, true);
            });
        }));
        let approved = srv
            .handle_jsonrpc_value(
                json!({
                    "jsonrpc": "2.0",
                    "id": 12,
                    "method": "tools/call",
                    "params": { "name": "billow_set_tun", "arguments": { "enabled": true } }
                }),
                "stdio",
                "cursor",
            )
            .unwrap();
        assert_eq!(approved["result"]["isError"], false);
        assert_eq!(approved["result"]["structuredContent"]["tun"], true);
        assert_eq!(srv.audit_logs(5)[0].decision, "executed");
    }

    #[test]
    fn local_http_server_binds_loopback_enforces_401_and_handles_mcp_handshake() {
        let dir = tempfile::tempdir().unwrap();
        let srv = test_server(
            dir.path(),
            McpPermissionTier::Readonly,
            Arc::new(McpConfirmGate::desktop()),
        );
        let token = srv.config().bearer_token;
        let mut handle = start_local_http_server(0, Arc::clone(&srv)).unwrap();
        let addr = handle.addr();
        assert_eq!(addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST));

        let send_http = |headers: &[(&str, &str)], body: &str| -> (u16, String) {
            let mut s = TcpStream::connect(addr).unwrap();
            let mut req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: {}\r\n",
                addr.port(),
                body.len()
            );
            for (k, v) in headers {
                req.push_str(&format!("{k}: {v}\r\n"));
            }
            req.push_str("\r\n");
            req.push_str(body);
            s.write_all(req.as_bytes()).unwrap();
            let mut raw = String::new();
            s.read_to_string(&mut raw).unwrap();
            let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap();
            let status = head
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap();
            (status, resp_body.to_string())
        };

        let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        // Missing token => 401.
        let (st, _) = send_http(&[("Content-Type", "application/json")], init_body);
        assert_eq!(st, 401);

        // Wrong token => 401.
        let (st, _) = send_http(
            &[
                ("Content-Type", "application/json"),
                ("Authorization", "Bearer wrong-token"),
            ],
            init_body,
        );
        assert_eq!(st, 401);

        // Valid token => 200 with protocol version.
        let auth = format!("Bearer {token}");
        let (st, body) = send_http(
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &auth),
            ],
            init_body,
        );
        assert_eq!(st, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);

        // tools/list returns catalog.
        let (st, body) = send_http(
            &[
                ("Content-Type", "application/json"),
                ("Authorization", &auth),
            ],
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        );
        assert_eq!(st, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert!(v["result"]["tools"].as_array().unwrap().len() >= 25);

        handle.stop();
    }

    #[test]
    fn confirm_gate_defaults_to_deny_on_timeout_and_audit_rotates() {
        let gate = Arc::new(McpConfirmGate::desktop());
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_c = Arc::clone(&seen);
        gate.set_notifier(Arc::new(move |req| {
            seen_c.lock().unwrap().push(req.request_id);
        }));

        // Never responds => must time out and return TimedOut (default deny).
        let outcome = gate.request_confirmation(
            "cursor",
            "stdio",
            "billow_set_tun",
            "Toggle TUN",
            "Changes TUN interface",
            json!({ "enabled": true }),
            Duration::from_millis(80),
        );
        assert_eq!(outcome, ConfirmOutcome::TimedOut);
        assert_eq!(seen.lock().unwrap().len(), 1);
        // Responding after timeout must return false (already cleaned up).
        let stale_id = seen.lock().unwrap()[0].clone();
        assert!(!gate.respond(&stale_id, true));

        // Audit logger reads newest-first and redacts secrets inside args & errors.
        let dir = tempfile::tempdir().unwrap();
        let audit = McpAuditLogger::new(dir.path().join("mcp-audit.jsonl"));
        audit.record(
            McpAuditEntry {
                timestamp_ms: 1000,
                transport: "http".to_string(),
                client_name: "codex".to_string(),
                tool: "billow_import_profile".to_string(),
                tier: "full_ops".to_string(),
                decision: "denied_timeout".to_string(),
                redacted_args: json!({
                    "url": "https://user:pass@sub.example.com/feed?token=secret123",
                    "password": "plain-password"
                }),
                duration_ms: 60000,
                error: Some("failed with Bearer blw_secret_token_xyz".to_string()),
            },
            Some("blw_secret_token_xyz"),
        );
        let raw_file = fs::read_to_string(audit.path()).unwrap();
        assert!(!raw_file.contains("secret123"));
        assert!(!raw_file.contains("plain-password"));
        assert!(!raw_file.contains("blw_secret_token_xyz"));
        assert!(!raw_file.contains("user:pass@"));
        let recent = audit.read_recent(10);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].decision, "denied_timeout");
    }

    #[test]
    fn flow_and_block_yaml_proxy_credentials_are_redacted() {
        let flow = r#"{ name: "jp-hy2", type: "hysteria2", server: "1.2.3.4", port: 443, password: "hy2-secret-pw", auth-str: "legacy-auth-str", auth-key: "my-auth-key", pre-shared-key: "wg-psk-val", private-key: "wg-priv-val", authentication: "user:pass123" }"#;
        let redacted_flow = redact_string_secrets(flow, None);
        for leaked in [
            "hy2-secret-pw",
            "legacy-auth-str",
            "my-auth-key",
            "wg-psk-val",
            "wg-priv-val",
            "user:pass123",
        ] {
            assert!(
                !redacted_flow.contains(leaked),
                "flow YAML leaked `{leaked}`: {redacted_flow}"
            );
        }
        assert!(redacted_flow.contains("jp-hy2"));
        assert!(redacted_flow.contains("[REDACTED]"));

        let cfg = crate::app_rules::AppRoutingConfig {
            static_proxies: vec![crate::app_rules::StaticAppProxy {
                id: "sp-1".to_string(),
                name: "jp-hy2".to_string(),
                source_profile: "sub-a".to_string(),
                raw_yaml: flow.to_string(),
            }],
            ..Default::default()
        };
        let sanitized = sanitize_app_routing_for_mcp(cfg);
        assert!(!sanitized.static_proxies[0].raw_yaml.contains("hy2-secret-pw"));
        assert!(!sanitized.static_proxies[0].raw_yaml.contains("wg-priv-val"));
    }

    #[test]
    fn controlled_write_app_routing_forbids_any_kill_switch_mutation() {
        use crate::app_rules::{AppRoutingConfig, AppRule};

        let ks_rule = AppRule {
            id: "rule-ks".to_string(),
            name: "Cursor".to_string(),
            enabled: true,
            kill_switch: true,
            process_paths: vec!["C:\\Apps\\Cursor.exe".to_string()],
            ..Default::default()
        };
        let normal_rule = AppRule {
            id: "rule-normal".to_string(),
            name: "Chrome".to_string(),
            enabled: true,
            kill_switch: false,
            process_names: vec!["chrome.exe".to_string()],
            ..Default::default()
        };

        let base = AppRoutingConfig {
            enabled: true,
            rules: vec![ks_rule.clone()],
            ..Default::default()
        };

        // Allowed: adding/editing a non-kill-switch rule while leaving ks_rule untouched.
        let ok_next = AppRoutingConfig {
            enabled: true,
            rules: vec![ks_rule.clone(), normal_rule.clone()],
            ..Default::default()
        };
        assert!(validate_controlled_write_app_routing_no_kill_switch_change(&base, &ok_next).is_ok());

        // Forbidden: adding a new kill_switch == true rule.
        let mut add_ks = base.clone();
        let mut ks2 = normal_rule.clone();
        ks2.kill_switch = true;
        add_ks.rules.push(ks2);
        assert!(validate_controlled_write_app_routing_no_kill_switch_change(&base, &add_ks).is_err());

        // Forbidden: turning off kill_switch on existing rule.
        let mut disable_ks = base.clone();
        disable_ks.rules[0].kill_switch = false;
        assert!(
            validate_controlled_write_app_routing_no_kill_switch_change(&base, &disable_ks).is_err()
        );

        // Forbidden: deleting a kill_switch == true rule.
        let delete_ks = AppRoutingConfig {
            enabled: true,
            rules: vec![],
            ..Default::default()
        };
        assert!(
            validate_controlled_write_app_routing_no_kill_switch_change(&base, &delete_ks).is_err()
        );

        // Forbidden: disabling global app_routing while a kill_switch rule is present.
        let mut global_off = base.clone();
        global_off.enabled = false;
        assert!(
            validate_controlled_write_app_routing_no_kill_switch_change(&base, &global_off).is_err()
        );
    }

    #[test]
    fn apply_backup_value_none_resets_preferences_while_preserving_bearer_token() {
        let mut cfg = McpConfig {
            stdio_enabled: false,
            http_enabled: true,
            http_port: 19999,
            permission_tier: McpPermissionTier::FullOps,
            confirm_timeout_secs: 90,
            bearer_token: "blw_keep_this_local_token_1234567890".to_string(),
        };
        cfg.apply_backup_value(None);
        assert!(cfg.stdio_enabled);
        assert!(!cfg.http_enabled);
        assert_eq!(cfg.http_port, DEFAULT_MCP_HTTP_PORT);
        assert_eq!(cfg.permission_tier, McpPermissionTier::Readonly);
        assert_eq!(cfg.confirm_timeout_secs, DEFAULT_CONFIRM_TIMEOUT_SECS);
        assert_eq!(cfg.bearer_token, "blw_keep_this_local_token_1234567890");
    }

    #[test]
    fn constant_time_eq_has_no_256_byte_collision_and_chunked_http_works() {
        let a = vec![b'x'; 1];
        let mut b = vec![b'x'; 257];
        b[1..].fill(0);
        assert!(!constant_time_eq(&a, &b));
        assert!(constant_time_eq(b"hello", b"hello"));
        assert!(!constant_time_eq(b"", b""));

        // Verify Transfer-Encoding: chunked against real local HTTP server.
        let dir = tempfile::tempdir().unwrap();
        let srv = test_server(
            dir.path(),
            McpPermissionTier::Readonly,
            Arc::new(McpConfirmGate::desktop()),
        );
        let token = srv.config().bearer_token;
        let mut handle = start_local_http_server(0, Arc::clone(&srv)).unwrap();
        let addr = handle.addr();

        let part1 = r#"{"jsonrpc":"2.0","id":77,"#;
        let part2 = r#""method":"ping","params":{}}"#;
        let chunked = format!(
            "{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            part1.len(),
            part1,
            part2.len(),
            part2
        );
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{chunked}",
            addr.port()
        );
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200"));
        let v: Value = serde_json::from_str(body).unwrap();
        assert_eq!(v["id"], 77);
        assert_eq!(v["result"], json!({}));
        handle.stop();
    }

    #[test]
    fn confirm_gate_lists_pending_requests_until_resolved() {
        let gate = Arc::new(McpConfirmGate::desktop());
        let (tx, rx) = std::sync::mpsc::channel();
        gate.set_notifier(Arc::new(move |req| {
            let _ = tx.send(req.request_id);
        }));

        let gate_bg = Arc::clone(&gate);
        let handle = std::thread::spawn(move || {
            gate_bg.request_confirmation(
                "claude-code",
                "stdio",
                "billow_set_tun",
                "Enable TUN",
                "Changes TUN",
                json!({ "enabled": true }),
                Duration::from_secs(5),
            )
        });

        let req_id = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let pending = gate.list_pending();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, req_id);
        assert_eq!(pending[0].tool, "billow_set_tun");

        assert!(gate.respond(&req_id, true));
        assert_eq!(handle.join().unwrap(), ConfirmOutcome::Approved);
        assert!(gate.list_pending().is_empty());
    }
}
