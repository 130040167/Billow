//! Transparent CLI command shims (`billow shim ...`) and shim self-dispatch (R6).
//!
//! Persistence schema (`CliShimEntry` / `CliShimsConfig`) mirrors `src-tauri/src/local_ipc.rs`
//! so `billow-cli` and the Billow desktop UI stay in lockstep via `billow.shim.list` /
//! `billow.shim.save` (with local `cli-shims.json` fallback when desktop is offline).

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{
    PathAction, RunArgs, ShimAddArgs, ShimCommand, ShimEditArgs, strip_windows_exec_ext,
};
use crate::control::write_json;
use crate::ipc::IpcClient;
use crate::process::{
    is_in_dir, paths_equal, resolve_command_in_dirs, sha256_file, split_path_var,
};
use crate::run::{RunOrigin, execute_run};

pub const MAX_CLI_SHIMS: usize = 128;
const MANIFEST_FILENAME: &str = ".billow-shims-manifest.json";
const UNIX_RC_START: &str = "# >>> billow shims >>>";
const UNIX_RC_END: &str = "# <<< billow shims <<<";

/// Reserved executable stems that must never be shimmed to avoid control-plane recursion.
const RESERVED_SHIM_NAMES: &[&str] = &[
    "billow",
    "billow.com",
    "billow.exe",
    "billow-cli",
    "billow-service",
    "billow-kernel",
    "billow-rust",
    "mihomo",
    "sudo",
    "su",
    "cmd",
    "powershell",
    "pwsh",
];

/// Canonical lookup/deduplication key for a shim name: trims whitespace, strips a single
/// trailing Windows executable extension (`.exe`/`.com`/`.cmd`/`.bat`), and lowercases.
pub fn canonical_shim_key(name: &str) -> String {
    strip_windows_exec_ext(name.trim()).to_ascii_lowercase()
}

/// Returns true when two shim names refer to the same canonical command stem
/// (e.g. `claude` and `claude.exe` on Windows).
pub fn shim_names_match(a: &str, b: &str) -> bool {
    let ka = canonical_shim_key(a);
    !ka.is_empty() && ka == canonical_shim_key(b)
}

fn find_shim_index(shims: &[CliShimEntry], query: &str) -> Option<usize> {
    let trimmed = query.trim();
    shims
        .iter()
        .position(|s| s.name.eq_ignore_ascii_case(trimmed))
        .or_else(|| shims.iter().position(|s| shim_names_match(&s.name, trimmed)))
}

// ---------------------------------------------------------------------------
// Shared Persistence Schema (matches `src-tauri/src/local_ipc.rs`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CliShimEntry {
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default)]
    pub strict: bool,
    #[serde(default = "default_true")]
    pub inherit_children: bool,
    #[serde(default)]
    pub allow_quic: bool,
    #[serde(default)]
    pub bypass_tailscale: bool,
    #[serde(default)]
    pub bypass_lan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub prepend_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_binary: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

fn default_true() -> bool {
    true
}

impl Default for CliShimEntry {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            target: None,
            strict: false,
            inherit_children: true,
            allow_quic: false,
            bypass_tailscale: false,
            bypass_lan: false,
            cwd: None,
            prepend_args: Vec::new(),
            target_binary: None,
            notes: String::new(),
        }
    }
}

impl CliShimEntry {
    pub fn normalized(mut self) -> Self {
        self.name = self
            .name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        self.target = self
            .target
            .map(|t| t.trim().chars().filter(|c| !c.is_control()).take(128).collect::<String>())
            .filter(|t| !t.is_empty());
        self.cwd = self
            .cwd
            .map(|c| c.trim().chars().filter(|ch| !ch.is_control()).take(512).collect::<String>())
            .filter(|c| !c.is_empty());
        self.target_binary = self
            .target_binary
            .map(|p| p.trim().chars().filter(|ch| !ch.is_control()).take(512).collect::<String>())
            .filter(|p| !p.is_empty());
        self.prepend_args = self
            .prepend_args
            .into_iter()
            .map(|a| a.chars().filter(|c| !c.is_control()).take(512).collect::<String>())
            .filter(|a| !a.is_empty())
            .take(32)
            .collect();
        self.notes = self
            .notes
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(256)
            .collect();
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("命令托管名称不能为空".to_string());
        }
        if name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || name.contains(char::is_whitespace)
        {
            return Err(format!("命令托管名称「{name}」包含非法字符"));
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(format!("命令托管名称「{name}」仅支持字母、数字及 - _ ."));
        }
        let lower = name.to_ascii_lowercase();
        let stem = strip_windows_exec_ext(&lower);
        if stem.is_empty() {
            return Err(format!("命令托管名称「{name}」缺少有效命令名"));
        }
        if RESERVED_SHIM_NAMES.iter().any(|r| *r == lower || *r == stem) {
            return Err(format!("「{name}」为系统或 Billow 保留命令，禁止托管"));
        }
        if self.strict
            && self
                .target
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("DIRECT"))
        {
            return Err("严格模式（--strict）禁止绑定至 DIRECT 出站目标".to_string());
        }
        if let Some(cwd) = self.cwd.as_deref() {
            if cwd.split(['/', '\\']).any(|seg| seg == "..") {
                return Err("默认工作目录不允许包含路径穿越段 (..)".to_string());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CliShimsConfig {
    pub version: u32,
    #[serde(default)]
    pub path_enabled: bool,
    #[serde(default)]
    pub shims: Vec<CliShimEntry>,
}

impl Default for CliShimsConfig {
    fn default() -> Self {
        Self {
            version: 1,
            path_enabled: false,
            shims: Vec::new(),
        }
    }
}

impl CliShimsConfig {
    pub fn normalized(mut self) -> Self {
        self.version = 1;
        let mut seen = BTreeSet::new();
        self.shims = self
            .shims
            .into_iter()
            .map(CliShimEntry::normalized)
            .filter(|entry| {
                let key = canonical_shim_key(&entry.name);
                !key.is_empty() && seen.insert(key)
            })
            .take(MAX_CLI_SHIMS)
            .collect();
        self
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.shims.len() > MAX_CLI_SHIMS {
            return Err(format!("CLI 命令托管数量不能超过 {MAX_CLI_SHIMS} 条"));
        }
        let mut seen = BTreeSet::new();
        for entry in &self.shims {
            entry.validate()?;
            let key = canonical_shim_key(&entry.name);
            if !seen.insert(key) {
                return Err(format!("存在重复或冲突的命令托管名称「{}」", entry.name));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ShimManifest {
    version: u32,
    billow_source: String,
    billow_sha256: String,
    managed_files: Vec<String>,
}

// ---------------------------------------------------------------------------
// Platform Paths & Testable Environment Abstraction
// ---------------------------------------------------------------------------

pub struct ShimEnv {
    pub shims_dir: PathBuf,
    pub config_path: PathBuf,
    pub billow_exe: PathBuf,
    pub process_path: Vec<PathBuf>,
    pub system_path: Vec<PathBuf>,
    /// Optional mock file path for persistent User PATH storage (used in unit tests).
    pub mock_user_path_file: Option<PathBuf>,
}

impl ShimEnv {
    pub fn from_system(preferred_edition: Option<&str>) -> Result<Self, String> {
        let shims_dir = default_shims_dir()?;
        let config_path = default_shims_config_path(preferred_edition)?;
        let billow_exe = std::env::current_exe()
            .map_err(|e| format!("无法获取当前 billow 可执行文件路径: {e}"))?;
        let process_path = std::env::var_os("PATH")
            .map(|v| std::env::split_paths(&v).filter(|p| !p.as_os_str().is_empty()).collect())
            .unwrap_or_default();
        let system_path = platform_path::read_system_path();
        let mock_user_path_file = std::env::var_os("BILLOW_SHIMS_PATH_FILE")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Ok(Self {
            shims_dir,
            config_path,
            billow_exe,
            process_path,
            system_path,
            mock_user_path_file,
        })
    }
}

pub fn default_shims_dir() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("BILLOW_SHIMS_DIR").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app) = std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
            return Ok(PathBuf::from(local_app).join("Billow").join("shims"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE").filter(|s| !s.is_empty()) {
            return Ok(PathBuf::from(profile).join(".billow").join("shims"));
        }
        Err("无法定位用户目录（LOCALAPPDATA / USERPROFILE 未设置）".to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "HOME 环境变量未设置".to_string())?;
        Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Billow")
            .join("shims"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
            return Ok(PathBuf::from(xdg).join("billow").join("shims"));
        }
        let home = std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "HOME 环境变量未设置".to_string())?;
        Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("billow")
            .join("shims"))
    }
}

/// Resolves the Linux config base directory matching Tauri's `app_config_dir()`
/// (`$XDG_CONFIG_HOME` when non-empty, otherwise `$HOME/.config`).
pub fn linux_shims_config_base(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, String> {
    xdg_config_home
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })
        .ok_or_else(|| "HOME 环境变量未设置".to_string())
}

/// Resolves `<base>/<edition-id>/cli-shims.json`, preferring an existing file in edition order.
pub fn resolve_shims_config_path_in_base(base: &Path, preferred_edition: Option<&str>) -> PathBuf {
    let editions = match preferred_edition {
        Some(e) if e.eq_ignore_ascii_case("mihomo") => ["app.billow.client", "app.billow.client.rust"],
        _ => ["app.billow.client.rust", "app.billow.client"],
    };
    for id in &editions {
        let candidate = base.join(id).join("cli-shims.json");
        if candidate.is_file() {
            return candidate;
        }
    }
    base.join(editions[0]).join("cli-shims.json")
}

pub fn default_shims_config_path(preferred_edition: Option<&str>) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("BILLOW_SHIMS_CONFIG").filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(path));
    }

    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "APPDATA 环境变量未设置".to_string())?;

    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        .ok_or_else(|| "HOME 环境变量未设置".to_string())?;

    #[cfg(all(unix, not(target_os = "macos")))]
    let base = linux_shims_config_base(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )?;

    Ok(resolve_shims_config_path_in_base(&base, preferred_edition))
}

pub fn shim_filename(name: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".exe") || lower.ends_with(".com") {
            name.to_string()
        } else if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            format!("{}.exe", strip_windows_exec_ext(name))
        } else {
            format!("{name}.exe")
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        name.to_string()
    }
}

pub fn self_cli_filename() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "billow.com"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "billow"
    }
}

fn load_local_config(path: &Path) -> CliShimsConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return CliShimsConfig::default();
    };
    if text.trim().is_empty() {
        return CliShimsConfig::default();
    }
    serde_json::from_str::<CliShimsConfig>(&text)
        .map(CliShimsConfig::normalized)
        .unwrap_or_default()
}

fn save_local_config(path: &Path, cfg: &CliShimsConfig) -> Result<(), String> {
    let normalized = cfg.clone().normalized();
    normalized.validate()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建 CLI 配置目录：{e}"))?;
    }
    let text = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("无法序列化 CLI 托管配置：{e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| format!("无法写入 CLI 托管临时文件：{e}"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("无法保存 CLI 托管配置：{e}")
    })
}

fn load_config<C: IpcClient>(ipc: &C, env: &ShimEnv) -> (CliShimsConfig, bool) {
    if let Ok(val) = ipc.call_rpc("billow.shim.list", json!({})) {
        if let Ok(cfg) = serde_json::from_value::<CliShimsConfig>(val) {
            return (cfg.normalized(), true);
        }
    }
    (load_local_config(&env.config_path), false)
}

fn save_config<C: IpcClient>(
    ipc: &C,
    env: &ShimEnv,
    cfg: &CliShimsConfig,
) -> Result<(CliShimsConfig, bool), String> {
    let normalized = cfg.clone().normalized();
    normalized.validate()?;
    let payload = serde_json::to_value(&normalized).map_err(|e| e.to_string())?;
    if let Ok(saved_val) = ipc.call_rpc("billow.shim.save", payload) {
        let saved = serde_json::from_value::<CliShimsConfig>(saved_val)
            .map(CliShimsConfig::normalized)
            .unwrap_or(normalized.clone());
        let _ = save_local_config(&env.config_path, &saved);
        return Ok((saved, true));
    }
    save_local_config(&env.config_path, &normalized)?;
    Ok((normalized, false))
}

// ---------------------------------------------------------------------------
// Shim File Materialization & Checksum Manifest
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncReport {
    pub shims_dir: String,
    pub billow_sha256: String,
    pub created: Vec<String>,
    pub updated: Vec<String>,
    pub unchanged: Vec<String>,
    pub removed: Vec<String>,
}

pub fn sync_shim_files(env: &ShimEnv, cfg: &CliShimsConfig) -> Result<SyncReport, String> {
    fs::create_dir_all(&env.shims_dir)
        .map_err(|e| format!("无法创建 shims 目录 ({}): {e}", env.shims_dir.display()))?;

    let billow_sha = sha256_file(&env.billow_exe)
        .map_err(|e| format!("无法计算 billow 二进制校验和: {e}"))?;

    let manifest_path = env.shims_dir.join(MANIFEST_FILENAME);
    let prev_manifest: ShimManifest = fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let mut created = Vec::new();
    let mut updated = Vec::new();
    let mut unchanged = Vec::new();
    let mut removed = Vec::new();
    let mut expected_files = BTreeSet::new();

    // Ensure `billow.com` / `billow` itself is present in `shims_dir` unless `billow_exe`
    // is ALREADY that exact file.
    let self_name = self_cli_filename().to_string();
    let self_dest = env.shims_dir.join(&self_name);
    if !paths_equal(&env.billow_exe, &self_dest) {
        let _ = sync_one_binary(&env.billow_exe, &self_dest, &billow_sha)?;
    }

    for entry in &cfg.shims {
        let fname = shim_filename(&entry.name);
        expected_files.insert(fname.clone());
        let dest = env.shims_dir.join(&fname);
        match sync_one_binary(&env.billow_exe, &dest, &billow_sha)? {
            FileSyncOutcome::Created => created.push(entry.name.clone()),
            FileSyncOutcome::Updated => updated.push(entry.name.clone()),
            FileSyncOutcome::Unchanged => unchanged.push(entry.name.clone()),
        }
    }

    for old_file in &prev_manifest.managed_files {
        if !expected_files.contains(old_file) {
            let stale = env.shims_dir.join(old_file);
            if stale.exists() && fs::remove_file(&stale).is_ok() {
                removed.push(old_file.clone());
            }
        }
    }

    let next_manifest = ShimManifest {
        version: 1,
        billow_source: env.billow_exe.display().to_string(),
        billow_sha256: billow_sha.clone(),
        managed_files: expected_files.into_iter().collect(),
    };
    let manifest_text = serde_json::to_string_pretty(&next_manifest).map_err(|e| e.to_string())?;
    fs::write(&manifest_path, manifest_text)
        .map_err(|e| format!("无法写入 shim 清单文件: {e}"))?;

    Ok(SyncReport {
        shims_dir: env.shims_dir.display().to_string(),
        billow_sha256: billow_sha,
        created,
        updated,
        unchanged,
        removed,
    })
}

enum FileSyncOutcome {
    Created,
    Updated,
    Unchanged,
}

fn sync_one_binary(src: &Path, dest: &Path, expected_sha: &str) -> Result<FileSyncOutcome, String> {
    if dest.is_file() {
        if let Ok(cur_sha) = sha256_file(dest) {
            if cur_sha == expected_sha {
                return Ok(FileSyncOutcome::Unchanged);
            }
        }
        atomic_copy_executable(src, dest)?;
        return Ok(FileSyncOutcome::Updated);
    }
    atomic_copy_executable(src, dest)?;
    Ok(FileSyncOutcome::Created)
}

fn atomic_copy_executable(src: &Path, dest: &Path) -> Result<(), String> {
    let tmp = dest.with_extension(format!("tmp-{}", std::process::id()));
    fs::copy(src, &tmp).map_err(|e| format!("复制 shim 文件失败 ({}): {e}", dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
    }
    if let Err(err) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入 shim 文件失败 ({}): {err}", dest.display()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Subcommand Execution (`billow shim ...`)
// ---------------------------------------------------------------------------

pub fn execute_shim<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    cmd: &ShimCommand,
    out: &mut W,
) -> Result<i32, String> {
    match cmd {
        ShimCommand::Add(args) => {
            cmd_shim_add(ipc, env, args, out)?;
            Ok(0)
        }
        ShimCommand::Edit(args) => {
            cmd_shim_edit(ipc, env, args, out)?;
            Ok(0)
        }
        ShimCommand::Enable { name, json } => {
            cmd_shim_toggle(ipc, env, name, true, *json, out)?;
            Ok(0)
        }
        ShimCommand::Disable { name, json } => {
            cmd_shim_toggle(ipc, env, name, false, *json, out)?;
            Ok(0)
        }
        ShimCommand::Remove { name, json } => {
            cmd_shim_remove(ipc, env, name, *json, out)?;
            Ok(0)
        }
        ShimCommand::List { json } => {
            cmd_shim_list(ipc, env, *json, out)?;
            Ok(0)
        }
        ShimCommand::Path { action, json } => {
            cmd_shim_path(ipc, env, *action, *json, out)?;
            Ok(0)
        }
        ShimCommand::Sync { json } => {
            cmd_shim_sync(ipc, env, *json, out)?;
            Ok(0)
        }
        ShimCommand::Doctor { json } => cmd_shim_doctor(ipc, env, *json, out),
    }
}

fn cmd_shim_add<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    args: &ShimAddArgs,
    out: &mut W,
) -> Result<(), String> {
    let (mut cfg, _) = load_config(ipc, env);
    if let Some(existing_idx) = find_shim_index(&cfg.shims, &args.name) {
        let existing_name = &cfg.shims[existing_idx].name;
        if existing_name.eq_ignore_ascii_case(args.name.trim()) {
            return Err(format!(
                "命令托管「{}」已存在，请使用 `billow shim edit` 修改",
                args.name
            ));
        }
        return Err(format!(
            "命令托管「{}」与已存在的「{}」同属同一可执行文件名，存在冲突；请使用 `billow shim edit {}` 修改",
            args.name, existing_name, existing_name
        ));
    }
    let entry = CliShimEntry {
        name: args.name.clone(),
        enabled: args.enabled,
        target: args.target.clone(),
        strict: args.strict,
        inherit_children: args.inherit_children,
        allow_quic: args.allow_quic,
        bypass_tailscale: args.bypass_tailscale,
        bypass_lan: args.bypass_lan,
        cwd: args.cwd.clone(),
        prepend_args: args.prepend_args.clone(),
        target_binary: args.target_binary.clone(),
        notes: args.notes.clone(),
    }
    .normalized();
    entry.validate()?;

    cfg.shims.push(entry.clone());
    let (saved, synced_ipc) = save_config(ipc, env, &cfg)?;
    let sync = sync_shim_files(env, &saved)?;

    if args.json {
        write_json(
            out,
            &json!({
                "ok": true,
                "ipcSynced": synced_ipc,
                "shim": entry,
                "sync": sync,
            }),
        )?;
    } else {
        writeln!(
            out,
            "Added shim `{}` (status={}, target={}, strict={})",
            entry.name,
            if entry.enabled { "proxying" } else { "passthrough" },
            entry.target.as_deref().unwrap_or("default"),
            entry.strict
        )
        .map_err(io_err)?;
    }
    Ok(())
}

fn cmd_shim_edit<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    args: &ShimEditArgs,
    out: &mut W,
) -> Result<(), String> {
    let (mut cfg, _) = load_config(ipc, env);
    let idx = find_shim_index(&cfg.shims, &args.name)
        .ok_or_else(|| format!("未找到命令托管「{}」", args.name))?;

    let mut entry = cfg.shims[idx].clone();
    if let Some(ref target) = args.target {
        entry.target = target.clone();
    }
    if let Some(strict) = args.strict {
        entry.strict = strict;
    }
    if let Some(ic) = args.inherit_children {
        entry.inherit_children = ic;
    }
    if let Some(aq) = args.allow_quic {
        entry.allow_quic = aq;
    }
    if let Some(bt) = args.bypass_tailscale {
        entry.bypass_tailscale = bt;
    }
    if let Some(bl) = args.bypass_lan {
        entry.bypass_lan = bl;
    }
    if let Some(ref cwd) = args.cwd {
        entry.cwd = cwd.clone();
    }
    if let Some(ref prepend) = args.prepend_args {
        entry.prepend_args = prepend.clone();
    }
    if let Some(ref tb) = args.target_binary {
        entry.target_binary = tb.clone();
    }
    if let Some(ref notes) = args.notes {
        entry.notes = notes.clone();
    }
    if let Some(enabled) = args.enabled {
        entry.enabled = enabled;
    }
    entry = entry.normalized();
    entry.validate()?;

    cfg.shims[idx] = entry.clone();
    let (saved, synced_ipc) = save_config(ipc, env, &cfg)?;
    let sync = sync_shim_files(env, &saved)?;

    if args.json {
        write_json(
            out,
            &json!({
                "ok": true,
                "ipcSynced": synced_ipc,
                "shim": entry,
                "sync": sync,
            }),
        )?;
    } else {
        writeln!(
            out,
            "Updated shim `{}` (status={}, target={}, strict={})",
            entry.name,
            if entry.enabled { "proxying" } else { "passthrough" },
            entry.target.as_deref().unwrap_or("default"),
            entry.strict
        )
        .map_err(io_err)?;
    }
    Ok(())
}

fn cmd_shim_toggle<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    name: &str,
    enabled: bool,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let (mut cfg, _) = load_config(ipc, env);
    let idx = find_shim_index(&cfg.shims, name)
        .ok_or_else(|| format!("未找到命令托管「{name}」"))?;
    let entry = &mut cfg.shims[idx];
    entry.enabled = enabled;
    let updated = entry.clone();
    let (saved, synced_ipc) = save_config(ipc, env, &cfg)?;
    let _ = sync_shim_files(env, &saved)?;

    if as_json {
        write_json(
            out,
            &json!({
                "ok": true,
                "ipcSynced": synced_ipc,
                "shim": updated,
            }),
        )?;
    } else {
        writeln!(
            out,
            "Shim `{}` -> {}",
            updated.name,
            if enabled { "enabled (proxying)" } else { "disabled (passthrough)" }
        )
        .map_err(io_err)?;
    }
    Ok(())
}

fn cmd_shim_remove<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    name: &str,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let (mut cfg, _) = load_config(ipc, env);
    let idx = find_shim_index(&cfg.shims, name)
        .ok_or_else(|| format!("未找到命令托管「{name}」"))?;
    let removed_name = cfg.shims.remove(idx).name;
    let (saved, synced_ipc) = save_config(ipc, env, &cfg)?;
    let shim_file = env.shims_dir.join(shim_filename(&removed_name));
    if shim_file.exists() {
        let _ = fs::remove_file(&shim_file);
    }
    let sync = sync_shim_files(env, &saved)?;

    if as_json {
        write_json(
            out,
            &json!({
                "ok": true,
                "ipcSynced": synced_ipc,
                "removed": removed_name,
                "sync": sync,
            }),
        )?;
    } else {
        writeln!(out, "Removed shim `{removed_name}`").map_err(io_err)?;
    }
    Ok(())
}

fn cmd_shim_list<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let (cfg, ipc_synced) = load_config(ipc, env);
    if as_json {
        let items: Vec<Value> = cfg
            .shims
            .iter()
            .map(|entry| {
                let resolved = resolve_shim_target(entry, env)
                    .map(|p| p.display().to_string());
                let mut obj = serde_json::to_value(entry).unwrap_or_else(|_| json!({}));
                if let Some(m) = obj.as_object_mut() {
                    m.insert("resolvedTarget".to_string(), json!(resolved));
                }
                obj
            })
            .collect();
        return write_json(
            out,
            &json!({
                "version": cfg.version,
                "pathEnabled": cfg.path_enabled,
                "shimsDir": env.shims_dir.display().to_string(),
                "ipcSynced": ipc_synced,
                "shims": items,
            }),
        );
    }

    if cfg.shims.is_empty() {
        writeln!(out, "(no shims configured; shims dir: {})", env.shims_dir.display())
            .map_err(io_err)?;
        return Ok(());
    }
    for entry in &cfg.shims {
        let state = if entry.enabled { "proxying" } else { "passthrough" };
        let target = entry.target.as_deref().unwrap_or("default");
        let strict = if entry.strict { " strict" } else { "" };
        writeln!(out, "{}\t[{state}{strict}]\ttarget={target}", entry.name).map_err(io_err)?;
    }
    Ok(())
}

fn cmd_shim_path<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    action: PathAction,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let (mut cfg, _) = load_config(ipc, env);
    match action {
        PathAction::Status => {
            let status = inspect_path_status(env, cfg.path_enabled);
            if as_json {
                write_json(out, &status)?;
            } else {
                writeln!(out, "Shims Dir:        {}", status["shimsDir"].as_str().unwrap_or(""))
                    .map_err(io_err)?;
                writeln!(out, "Config Enabled:   {}", status["pathEnabled"])
                    .map_err(io_err)?;
                writeln!(out, "In User PATH:     {}", status["inUserPath"])
                    .map_err(io_err)?;
                writeln!(out, "First in User:    {}", status["firstInUserPath"])
                    .map_err(io_err)?;
                writeln!(out, "In Current PATH:  {}", status["inProcessPath"])
                    .map_err(io_err)?;
            }
            Ok(())
        }
        PathAction::Enable => {
            fs::create_dir_all(&env.shims_dir)
                .map_err(|e| format!("无法创建 shims 目录: {e}"))?;
            write_user_path_entry(env, true)?;
            cfg.path_enabled = true;
            let (saved, ipc_synced) = save_config(ipc, env, &cfg)?;
            let _ = sync_shim_files(env, &saved)?;
            let status = inspect_path_status(env, saved.path_enabled);
            if as_json {
                write_json(
                    out,
                    &json!({
                        "ok": true,
                        "action": "enable",
                        "ipcSynced": ipc_synced,
                        "status": status,
                    }),
                )?;
            } else {
                writeln!(
                    out,
                    "Enabled shims directory in user PATH: {}\nOpen a new terminal for PATH changes to take effect.",
                    env.shims_dir.display()
                )
                .map_err(io_err)?;
            }
            Ok(())
        }
        PathAction::Disable => {
            write_user_path_entry(env, false)?;
            cfg.path_enabled = false;
            let (saved, ipc_synced) = save_config(ipc, env, &cfg)?;
            let status = inspect_path_status(env, saved.path_enabled);
            if as_json {
                write_json(
                    out,
                    &json!({
                        "ok": true,
                        "action": "disable",
                        "ipcSynced": ipc_synced,
                        "status": status,
                    }),
                )?;
            } else {
                writeln!(
                    out,
                    "Removed shims directory from user PATH: {}",
                    env.shims_dir.display()
                )
                .map_err(io_err)?;
            }
            Ok(())
        }
    }
}

fn cmd_shim_sync<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let (cfg, ipc_synced) = load_config(ipc, env);
    let report = sync_shim_files(env, &cfg)?;
    if as_json {
        write_json(
            out,
            &json!({
                "ok": true,
                "ipcSynced": ipc_synced,
                "report": report,
            }),
        )?;
    } else {
        writeln!(
            out,
            "Synced shims in {} (created={}, updated={}, unchanged={}, removed={})",
            report.shims_dir,
            report.created.len(),
            report.updated.len(),
            report.unchanged.len(),
            report.removed.len()
        )
        .map_err(io_err)?;
    }
    Ok(())
}

/// Runs comprehensive shim diagnostics (`billow shim doctor [--json]`).
/// Checks user PATH order, system PATH shadowing, target resolution, binary SHA-256 checksums,
/// and IPC connectivity. Returns exit code 0 if healthy, 1 if critical issues are found.
fn cmd_shim_doctor<C: IpcClient, W: Write>(
    ipc: &C,
    env: &ShimEnv,
    as_json: bool,
    out: &mut W,
) -> Result<i32, String> {
    let ipc_reachable = ipc.call_rpc("billow.ping", json!({})).is_ok();
    let (cfg, _) = load_config(ipc, env);
    let billow_sha = sha256_file(&env.billow_exe).unwrap_or_default();
    let path_status = inspect_path_status(env, cfg.path_enabled);

    let mut issues: Vec<Value> = Vec::new();
    let mut shim_reports: Vec<Value> = Vec::new();

    let in_user_path = path_status["inUserPath"].as_bool().unwrap_or(false);
    let first_in_user_path = path_status["firstInUserPath"].as_bool().unwrap_or(false);
    let in_process_path = path_status["inProcessPath"].as_bool().unwrap_or(false);
    let shims_dir_index = env
        .process_path
        .iter()
        .position(|p| paths_equal(p, &env.shims_dir));

    if !cfg.shims.is_empty() && !in_user_path {
        issues.push(json!({
            "severity": "error",
            "code": "path_not_enabled",
            "message": format!("shims 目录 {} 未加入用户 PATH，请运行 `billow shim path enable`", env.shims_dir.display()),
        }));
    } else if in_user_path && !first_in_user_path {
        issues.push(json!({
            "severity": "warning",
            "code": "user_path_order",
            "message": "shims 目录不在用户 PATH 首位，其他用户目录中的同名程序可能遮蔽托管命令",
        }));
    }

    if in_user_path && !in_process_path {
        issues.push(json!({
            "severity": "warning",
            "code": "process_path_stale",
            "message": "用户 PATH 已包含 shims 目录，但当前终端进程 PATH 尚未刷新，请新开终端",
        }));
    }

    if !ipc_reachable {
        issues.push(json!({
            "severity": "warning",
            "code": "ipc_offline",
            "message": "Billow 桌面端未运行或本地 IPC 不可达；启用状态的 shim 需运行 Billow 才可代理",
        }));
    }

    for entry in &cfg.shims {
        let fname = shim_filename(&entry.name);
        let shim_path = env.shims_dir.join(&fname);
        let file_exists = shim_path.is_file();
        let file_sha = if file_exists {
            sha256_file(&shim_path).ok()
        } else {
            None
        };
        let checksum_ok = file_exists
            && !billow_sha.is_empty()
            && file_sha.as_deref() == Some(billow_sha.as_str());

        if !file_exists {
            issues.push(json!({
                "severity": "error",
                "code": "shim_missing",
                "shim": entry.name,
                "message": format!("缺少托管可执行文件 {}，请运行 `billow shim sync`", shim_path.display()),
            }));
        } else if !checksum_ok {
            issues.push(json!({
                "severity": "error",
                "code": "checksum_mismatch",
                "shim": entry.name,
                "message": format!("托管文件 {} 校验和与当前 billow 不一致，请运行 `billow shim sync` 更新", shim_path.display()),
            }));
        }

        // Target binary resolution (excluding shims_dir).
        let resolved_target = resolve_shim_target(entry, env);
        let target_ok = resolved_target
            .as_ref()
            .is_some_and(|p| !is_in_dir(p, &env.shims_dir) && !paths_equal(p, &env.billow_exe));
        if !target_ok {
            issues.push(json!({
                "severity": "error",
                "code": "target_unresolved",
                "shim": entry.name,
                "message": format!("无法解析「{}」的真实目标可执行文件，请检查安装或指定 --target-binary", entry.name),
            }));
        }

        // System PATH shadowing (Windows searches HKLM System PATH before HKCU User PATH).
        let system_shadow = resolve_command_in_dirs_for_shim(&entry.name, &env.system_path, Some(&env.shims_dir));
        if let Some(ref shadowed_by) = system_shadow {
            issues.push(json!({
                "severity": "error",
                "code": "system_path_shadow",
                "shim": entry.name,
                "shadowedBy": shadowed_by.display().to_string(),
                "message": format!("系统 PATH 中的 {} 优先级高于用户 PATH，会遮蔽托管命令「{}」", shadowed_by.display(), entry.name),
            }));
        }

        // Current process PATH shadowing (any directory before shims_dir containing `<name>`).
        let process_shadow = if let Some(idx) = shims_dir_index {
            resolve_command_in_dirs_for_shim(&entry.name, &env.process_path[..idx], Some(&env.shims_dir))
        } else {
            None
        };
        if let Some(ref shadowed_by) = process_shadow {
            if system_shadow
                .as_ref()
                .is_none_or(|s| !paths_equal(s, shadowed_by))
            {
                issues.push(json!({
                    "severity": "error",
                    "code": "path_order_shadow",
                    "shim": entry.name,
                    "shadowedBy": shadowed_by.display().to_string(),
                    "message": format!("当前 PATH 中位于 shims 目录之前的 {} 会遮蔽托管命令「{}」", shadowed_by.display(), entry.name),
                }));
            }
        }

        shim_reports.push(json!({
            "name": entry.name,
            "enabled": entry.enabled,
            "shimPath": shim_path.display().to_string(),
            "fileExists": file_exists,
            "checksumOk": checksum_ok,
            "sha256": file_sha,
            "targetResolved": target_ok,
            "resolvedTarget": resolved_target.map(|p| p.display().to_string()),
            "systemPathShadow": system_shadow.map(|p| p.display().to_string()),
            "processPathShadow": process_shadow.map(|p| p.display().to_string()),
        }));
    }

    let has_errors = issues
        .iter()
        .any(|i| i.get("severity").and_then(Value::as_str) == Some("error"));

    let report = json!({
        "ok": !has_errors,
        "shimsDir": env.shims_dir.display().to_string(),
        "billowBinary": env.billow_exe.display().to_string(),
        "billowSha256": billow_sha,
        "ipcReachable": ipc_reachable,
        "pathStatus": path_status,
        "shims": shim_reports,
        "issues": issues,
    });

    if as_json {
        write_json(out, &report)?;
    } else {
        writeln!(
            out,
            "Billow Shim Doctor: {}",
            if !has_errors { "OK" } else { "ISSUES FOUND" }
        )
        .map_err(io_err)?;
        writeln!(out, "  Shims Dir:     {}", env.shims_dir.display()).map_err(io_err)?;
        writeln!(out, "  Billow SHA256: {billow_sha}").map_err(io_err)?;
        writeln!(
            out,
            "  Desktop IPC:   {}",
            if ipc_reachable { "connected" } else { "offline" }
        )
        .map_err(io_err)?;
        writeln!(
            out,
            "  User PATH:     in_user={} first_in_user={} in_current={}",
            in_user_path, first_in_user_path, in_process_path
        )
        .map_err(io_err)?;
        if issues.is_empty() {
            writeln!(out, "  Checks:        all {} shim(s) healthy", cfg.shims.len())
                .map_err(io_err)?;
        } else {
            writeln!(out, "  Issues ({}):", issues.len()).map_err(io_err)?;
            for issue in &issues {
                let sev = issue["severity"].as_str().unwrap_or("info");
                let code = issue["code"].as_str().unwrap_or("");
                let msg = issue["message"].as_str().unwrap_or("");
                writeln!(out, "    [{sev}] ({code}) {msg}").map_err(io_err)?;
            }
        }
    }

    Ok(if has_errors { 1 } else { 0 })
}

// ---------------------------------------------------------------------------
// Shim Self-Invocation Dispatch (when invoked via `shims/<name>`)
// ---------------------------------------------------------------------------

pub fn dispatch_shim_invocation<C: IpcClient, WOut: Write, WErr: Write>(
    ipc: &C,
    env: &ShimEnv,
    shim_name: &str,
    user_args: &[String],
    out: &mut WOut,
    err: &mut WErr,
) -> Result<i32, String> {
    let (cfg, _) = load_config(ipc, env);
    let entry = find_shim_index(&cfg.shims, shim_name).map(|idx| &cfg.shims[idx]);

    let Some(entry) = entry else {
        // Fallback passthrough if a shim file exists without a config entry.
        return passthrough_spawn(shim_name, None, user_args, env);
    };

    let target_bin = resolve_shim_target(entry, env).ok_or_else(|| {
        format!(
            "Billow shim 无法解析「{}」的真实目标程序，请运行 `billow shim doctor` 检查",
            entry.name
        )
    })?;

    if !entry.enabled {
        // Passthrough mode: directly invoke the underlying executable without proxy session.
        return passthrough_spawn(
            &target_bin.to_string_lossy(),
            entry.cwd.as_deref(),
            user_args,
            env,
        );
    }

    let mut combined_args = entry.prepend_args.clone();
    combined_args.extend_from_slice(user_args);
    let run_opts = RunArgs {
        target: entry.target.clone(),
        inherit_children: entry.inherit_children,
        detach: false,
        wait_children: false,
        strict: entry.strict,
        allow_quic: entry.allow_quic,
        bypass_tailscale: entry.bypass_tailscale,
        bypass_lan: entry.bypass_lan,
        cwd: entry.cwd.clone(),
        verbose: false,
        quiet: false,
        dry_run: false,
        show_args: false,
        json: false,
        command: target_bin.to_string_lossy().into_owned(),
        args: combined_args,
    };
    execute_run(ipc, &run_opts, RunOrigin::Shim, Some(&env.shims_dir), out, err)
}

fn passthrough_spawn(
    command: &str,
    cwd: Option<&str>,
    args: &[String],
    env: &ShimEnv,
) -> Result<i32, String> {
    let resolved = resolve_command_in_dirs(command, &env.process_path, Some(&env.shims_dir))
        .unwrap_or_else(|| PathBuf::from(command));
    let mut cmd = Command::new(&resolved);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("直通启动「{}」失败: {e}", resolved.display()))?;
    Ok(status.code().unwrap_or(1))
}

fn resolve_command_in_dirs_for_shim(
    name: &str,
    dirs: &[PathBuf],
    skip_dir: Option<&Path>,
) -> Option<PathBuf> {
    resolve_command_in_dirs(name, dirs, skip_dir).or_else(|| {
        let stem = strip_windows_exec_ext(name.trim());
        if !stem.is_empty() && !stem.eq_ignore_ascii_case(name.trim()) {
            resolve_command_in_dirs(stem, dirs, skip_dir)
        } else {
            None
        }
    })
}

fn resolve_shim_target(entry: &CliShimEntry, env: &ShimEnv) -> Option<PathBuf> {
    if let Some(ref explicit) = entry.target_binary {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    resolve_command_in_dirs_for_shim(&entry.name, &env.process_path, Some(&env.shims_dir))
}

// ---------------------------------------------------------------------------
// Persistent User PATH Management (Windows Registry / Unix Shell RC / Test Mock)
// ---------------------------------------------------------------------------

fn inspect_path_status(env: &ShimEnv, config_flag: bool) -> Value {
    let user_entries = read_user_path_entries(env);
    let in_user_path = user_entries
        .iter()
        .any(|p| paths_equal(p, &env.shims_dir));
    let first_in_user_path = user_entries
        .first()
        .is_some_and(|p| paths_equal(p, &env.shims_dir));
    let in_process_path = env
        .process_path
        .iter()
        .any(|p| paths_equal(p, &env.shims_dir));
    let first_in_process_path = env
        .process_path
        .first()
        .is_some_and(|p| paths_equal(p, &env.shims_dir));

    json!({
        "shimsDir": env.shims_dir.display().to_string(),
        "pathEnabled": config_flag,
        "inUserPath": in_user_path,
        "firstInUserPath": first_in_user_path,
        "inProcessPath": in_process_path,
        "firstInProcessPath": first_in_process_path,
    })
}

fn read_user_path_entries(env: &ShimEnv) -> Vec<PathBuf> {
    if let Some(ref mock_file) = env.mock_user_path_file {
        let raw = fs::read_to_string(mock_file).unwrap_or_default();
        return split_path_var(raw.trim());
    }
    platform_path::read_user_path()
}

fn write_user_path_entry(env: &ShimEnv, enable: bool) -> Result<(), String> {
    if let Some(ref mock_file) = env.mock_user_path_file {
        let existing = fs::read_to_string(mock_file).unwrap_or_default();
        let updated = update_path_list(existing.trim(), &env.shims_dir, enable);
        if let Some(parent) = mock_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        return fs::write(mock_file, updated)
            .map_err(|e| format!("无法更新模拟 PATH 文件: {e}"));
    }
    platform_path::set_user_path(&env.shims_dir, enable)
}

pub fn update_path_list(existing_raw: &str, shims_dir: &Path, enable: bool) -> String {
    let mut entries: Vec<PathBuf> = split_path_var(existing_raw)
        .into_iter()
        .filter(|p| !paths_equal(p, shims_dir))
        .collect();
    if enable {
        entries.insert(0, shims_dir.to_path_buf());
    }
    std::env::join_paths(entries)
        .map(|os| os.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Updates an idempotent fenced shell RC block (Unix helper, also unit-tested cross-platform).
pub fn update_unix_rc_content(existing: &str, shims_dir: &Path, enable: bool) -> String {
    let mut kept_lines = Vec::new();
    let mut inside_block = false;
    for line in existing.lines() {
        if line.trim() == UNIX_RC_START {
            inside_block = true;
            continue;
        }
        if inside_block {
            if line.trim() == UNIX_RC_END {
                inside_block = false;
            }
            continue;
        }
        kept_lines.push(line);
    }
    let mut out = kept_lines.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if enable {
        let escaped = shims_dir.display().to_string().replace('"', "\\\"");
        out.push_str(UNIX_RC_START);
        out.push('\n');
        out.push_str(&format!("export PATH=\"{escaped}:$PATH\"\n"));
        out.push_str(UNIX_RC_END);
        out.push('\n');
    }
    out
}

#[cfg(target_os = "windows")]
mod platform_path {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type Hkey = *mut c_void;
    type Dword = u32;
    type Long = i32;

    const HKEY_CURRENT_USER: Hkey = 0x8000_0001usize as Hkey;
    const HKEY_LOCAL_MACHINE: Hkey = 0x8000_0002usize as Hkey;
    const KEY_READ: Dword = 0x20019;
    const KEY_SET_VALUE: Dword = 0x0002;
    const REG_EXPAND_SZ: Dword = 2;
    const ERROR_SUCCESS: Long = 0;
    const HWND_BROADCAST: *mut c_void = 0xffffusize as *mut c_void;
    const WM_SETTINGCHANGE: Dword = 0x001A;
    const SMTO_ABORTIFHUNG: Dword = 0x0002;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            options: Dword,
            sam_desired: Dword,
            result: *mut Hkey,
        ) -> Long;
        fn RegCreateKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            reserved: Dword,
            class: *mut u16,
            options: Dword,
            sam_desired: Dword,
            security_attributes: *mut c_void,
            result: *mut Hkey,
            disposition: *mut Dword,
        ) -> Long;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *mut Dword,
            value_type: *mut Dword,
            data: *mut u8,
            data_len: *mut Dword,
        ) -> Long;
        fn RegSetValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: Dword,
            value_type: Dword,
            data: *const u8,
            data_len: Dword,
        ) -> Long;
        fn RegCloseKey(hkey: Hkey) -> Long;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageTimeoutW(
            hwnd: *mut c_void,
            msg: Dword,
            wparam: usize,
            lparam: isize,
            flags: Dword,
            timeout: Dword,
            result: *mut usize,
        ) -> isize;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn read_reg_string(root: Hkey, subkey: &str, value: &str) -> Option<String> {
        let wide_sub = to_wide(subkey);
        let wide_val = to_wide(value);
        unsafe {
            let mut key: Hkey = ptr::null_mut();
            if RegOpenKeyExW(root, wide_sub.as_ptr(), 0, KEY_READ, &mut key) != ERROR_SUCCESS {
                return None;
            }
            let res = (|| {
                let mut reg_type: Dword = 0;
                let mut byte_len: Dword = 0;
                let rc = RegQueryValueExW(
                    key,
                    wide_val.as_ptr(),
                    ptr::null_mut(),
                    &mut reg_type,
                    ptr::null_mut(),
                    &mut byte_len,
                );
                if rc != ERROR_SUCCESS || byte_len == 0 {
                    return None;
                }
                let mut buf = vec![0u8; byte_len as usize];
                let rc2 = RegQueryValueExW(
                    key,
                    wide_val.as_ptr(),
                    ptr::null_mut(),
                    &mut reg_type,
                    buf.as_mut_ptr(),
                    &mut byte_len,
                );
                if rc2 != ERROR_SUCCESS {
                    return None;
                }
                let words: Vec<u16> = buf
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .take_while(|&w| w != 0)
                    .collect();
                Some(String::from_utf16_lossy(&words))
            })();
            let _ = RegCloseKey(key);
            res
        }
    }

    pub(super) fn read_user_path() -> Vec<PathBuf> {
        read_reg_string(HKEY_CURRENT_USER, "Environment", "Path")
            .map(|s| split_path_var(&s))
            .unwrap_or_default()
    }

    pub(super) fn read_system_path() -> Vec<PathBuf> {
        read_reg_string(
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            "Path",
        )
        .map(|s| split_path_var(&s))
        .unwrap_or_default()
    }

    pub(super) fn set_user_path(shims_dir: &Path, enable: bool) -> Result<(), String> {
        let wide_sub = to_wide("Environment");
        let wide_val = to_wide("Path");
        let existing = read_reg_string(HKEY_CURRENT_USER, "Environment", "Path").unwrap_or_default();
        let next = update_path_list(&existing, shims_dir, enable);
        let wide_next = to_wide(&next);
        let byte_len = (wide_next.len() * 2) as Dword;
        unsafe {
            let mut key: Hkey = ptr::null_mut();
            let mut disposition: Dword = 0;
            let create_rc = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide_sub.as_ptr(),
                0,
                ptr::null_mut(),
                0,
                KEY_READ | KEY_SET_VALUE,
                ptr::null_mut(),
                &mut key,
                &mut disposition,
            );
            if create_rc != ERROR_SUCCESS || key.is_null() {
                return Err(format!("无法打开或创建用户环境变量注册表键: {create_rc}"));
            }
            let set_rc = RegSetValueExW(
                key,
                wide_val.as_ptr(),
                0,
                REG_EXPAND_SZ,
                wide_next.as_ptr().cast(),
                byte_len,
            );
            let _ = RegCloseKey(key);
            if set_rc != ERROR_SUCCESS {
                return Err(format!("无法写入用户 PATH 环境变量: {set_rc}"));
            }
            let env_str = to_wide("Environment");
            let mut result: usize = 0;
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                env_str.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                1000,
                &mut result,
            );
        }
        Ok(())
    }
}

#[cfg(unix)]
mod platform_path {
    use super::*;

    fn target_rc_files() -> Vec<PathBuf> {
        let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        let home = PathBuf::from(home);
        let shell = std::env::var("SHELL").unwrap_or_default();
        let mut files = Vec::new();
        if shell.ends_with("zsh") || cfg!(target_os = "macos") {
            files.push(home.join(".zshrc"));
        }
        if shell.ends_with("bash") || home.join(".bashrc").exists() {
            files.push(home.join(".bashrc"));
        }
        if files.is_empty() {
            files.push(home.join(".profile"));
        }
        files
    }

    pub(super) fn read_user_path() -> Vec<PathBuf> {
        for rc in target_rc_files() {
            if let Ok(text) = fs::read_to_string(&rc) {
                if let Some(dir) = extract_shims_from_rc(&text) {
                    let mut out = vec![PathBuf::from(dir)];
                    if let Ok(cur) = std::env::var("PATH") {
                        out.extend(split_path_var(&cur));
                    }
                    return out;
                }
            }
        }
        std::env::var("PATH")
            .map(|s| split_path_var(&s))
            .unwrap_or_default()
    }

    fn extract_shims_from_rc(text: &str) -> Option<String> {
        let mut inside = false;
        for line in text.lines() {
            if line.trim() == UNIX_RC_START {
                inside = true;
                continue;
            }
            if line.trim() == UNIX_RC_END {
                inside = false;
                continue;
            }
            if inside {
                if let Some(rest) = line.trim().strip_prefix("export PATH=\"") {
                    if let Some(dir) = rest.split(":$PATH").next() {
                        return Some(dir.to_string());
                    }
                }
            }
        }
        None
    }

    pub(super) fn read_system_path() -> Vec<PathBuf> {
        // On Unix, PATH order is controlled directly by shell profile prepend order;
        // process_path shadowing check handles any earlier entry shadowing shims_dir.
        Vec::new()
    }

    pub(super) fn set_user_path(shims_dir: &Path, enable: bool) -> Result<(), String> {
        let files = target_rc_files();
        if files.is_empty() {
            return Err("无法定位 shell 配置文件（HOME 未设置）".to_string());
        }
        for rc in files {
            let existing = fs::read_to_string(&rc).unwrap_or_default();
            let updated = update_unix_rc_content(&existing, shims_dir, enable);
            fs::write(&rc, updated)
                .map_err(|e| format!("无法更新 {} 中的 PATH 配置: {e}", rc.display()))?;
        }
        Ok(())
    }
}

fn io_err(e: std::io::Error) -> String {
    format!("输出写入失败: {e}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::IpcStream;
    use std::cell::RefCell;
    use std::time::Duration;

    struct MockShimIpc {
        online: bool,
        stored: RefCell<CliShimsConfig>,
        registered_sessions: RefCell<Vec<Value>>,
    }

    impl MockShimIpc {
        fn online() -> Self {
            Self {
                online: true,
                stored: RefCell::new(CliShimsConfig::default()),
                registered_sessions: RefCell::new(Vec::new()),
            }
        }
    }

    impl IpcClient for MockShimIpc {
        fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
            if !self.online {
                return Err("desktop offline".to_string());
            }
            match method {
                "billow.ping" => Ok(json!({ "ok": true })),
                "billow.shim.list" => Ok(serde_json::to_value(&*self.stored.borrow()).unwrap()),
                "billow.shim.save" => {
                    let cfg: CliShimsConfig = serde_json::from_value(params).unwrap();
                    let norm = cfg.normalized();
                    *self.stored.borrow_mut() = norm.clone();
                    Ok(serde_json::to_value(norm).unwrap())
                }
                "billow.session.register" => {
                    self.registered_sessions.borrow_mut().push(params);
                    Ok(json!({
                        "mode": "env_fallback",
                        "session_id": "shim-test-1",
                        "proxy_url": "http://127.0.0.1:17899",
                        "socks_url": "socks5h://127.0.0.1:17899",
                    }))
                }
                "billow.session.unregister" => Ok(json!({ "ok": true })),
                other => Err(format!("unexpected {other}")),
            }
        }

        fn open_stream(&self, _timeout: Duration) -> Result<IpcStream, String> {
            Err("unused".to_string())
        }
    }

    fn make_fake_exec(dir: &Path, name: &str, body: &[u8]) -> PathBuf {
        #[cfg(target_os = "windows")]
        let path = dir.join(format!("{name}.cmd"));
        #[cfg(not(target_os = "windows"))]
        let path = dir.join(name);
        fs::write(&path, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn shim_lifecycle_add_edit_toggle_sync_doctor_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let shims_dir = tmp.path().join("shims");
        let real_bin_dir = tmp.path().join("real-bin");
        let sys_bin_dir = tmp.path().join("sys-bin");
        fs::create_dir_all(&real_bin_dir).unwrap();
        fs::create_dir_all(&sys_bin_dir).unwrap();

        let fake_billow = tmp.path().join("billow-bin");
        fs::write(&fake_billow, b"billow-cli-v1").unwrap();
        make_fake_exec(&real_bin_dir, "claude", b"echo real claude");

        let mock_path_file = tmp.path().join("user-path.txt");
        fs::write(&mock_path_file, real_bin_dir.display().to_string()).unwrap();

        let mut env = ShimEnv {
            shims_dir: shims_dir.clone(),
            config_path: tmp.path().join("cli-shims.json"),
            billow_exe: fake_billow.clone(),
            process_path: vec![shims_dir.clone(), real_bin_dir.clone()],
            system_path: Vec::new(),
            mock_user_path_file: Some(mock_path_file.clone()),
        };

        let ipc = MockShimIpc::online();

        // 1. Enable PATH
        let mut out = Vec::new();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Path {
                action: PathAction::Enable,
                json: true,
            },
            &mut out,
        )
        .unwrap();
        let path_res: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(path_res["status"]["inUserPath"], true);
        assert_eq!(path_res["status"]["firstInUserPath"], true);

        // 2. Add shim
        out.clear();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Add(ShimAddArgs {
                name: "claude".to_string(),
                target: Some("AI-Group".to_string()),
                strict: true,
                inherit_children: true,
                allow_quic: false,
                bypass_tailscale: false,
                bypass_lan: false,
                cwd: None,
                prepend_args: vec!["--model".to_string(), "sonnet".to_string()],
                target_binary: None,
                notes: "coding agent".to_string(),
                enabled: true,
                json: true,
            }),
            &mut out,
        )
        .unwrap();
        let shim_file = shims_dir.join(shim_filename("claude"));
        assert!(shim_file.is_file());

        // 3. Doctor should report healthy (exit 0)
        out.clear();
        let code = execute_shim(&ipc, &env, &ShimCommand::Doctor { json: true }, &mut out).unwrap();
        let doc: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(code, 0, "expected healthy doctor: {doc}");
        assert_eq!(doc["ok"], true);
        assert_eq!(doc["shims"][0]["checksumOk"], true);
        assert_eq!(doc["shims"][0]["targetResolved"], true);

        // 4. Corrupt shim file -> doctor detects checksum_mismatch -> sync repairs it!
        fs::write(&shim_file, b"tampered-old-binary").unwrap();
        out.clear();
        let bad_code =
            execute_shim(&ipc, &env, &ShimCommand::Doctor { json: true }, &mut out).unwrap();
        let bad_doc: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(bad_code, 1);
        assert!(
            bad_doc["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "checksum_mismatch")
        );

        out.clear();
        execute_shim(&ipc, &env, &ShimCommand::Sync { json: true }, &mut out).unwrap();
        let sync_res: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(sync_res["report"]["updated"], json!(["claude"]));

        // 5. System PATH shadow detection
        make_fake_exec(&sys_bin_dir, "claude", b"system shadow");
        env.system_path = vec![sys_bin_dir.clone()];
        out.clear();
        let shadow_code =
            execute_shim(&ipc, &env, &ShimCommand::Doctor { json: true }, &mut out).unwrap();
        let shadow_doc: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(shadow_code, 1);
        assert!(
            shadow_doc["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["code"] == "system_path_shadow")
        );
        env.system_path.clear();

        // 6. Edit & Disable & Remove
        out.clear();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Edit(ShimEditArgs {
                name: "claude".to_string(),
                target: Some(Some("JP-AI".to_string())),
                strict: Some(false),
                json: true,
                ..Default::default()
            }),
            &mut out,
        )
        .unwrap();
        let edit_res: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(edit_res["shim"]["target"], "JP-AI");
        assert_eq!(edit_res["shim"]["strict"], false);

        out.clear();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Disable {
                name: "claude".to_string(),
                json: true,
            },
            &mut out,
        )
        .unwrap();
        assert!(!ipc.stored.borrow().shims[0].enabled);

        out.clear();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Remove {
                name: "claude".to_string(),
                json: true,
            },
            &mut out,
        )
        .unwrap();
        assert!(!shim_file.exists());
        assert!(ipc.stored.borrow().shims.is_empty());
    }

    #[test]
    fn disabled_shim_passes_through_without_session_registration() {
        let tmp = tempfile::tempdir().unwrap();
        let shims_dir = tmp.path().join("shims");
        let real_dir = tmp.path().join("real");
        fs::create_dir_all(&shims_dir).unwrap();
        fs::create_dir_all(&real_dir).unwrap();

        #[cfg(target_os = "windows")]
        let script = b"@echo off\r\nexit /b 0\r\n";
        #[cfg(not(target_os = "windows"))]
        let script = b"#!/bin/sh\nexit 0\n";
        make_fake_exec(&real_dir, "demo", script);

        let ipc = MockShimIpc::online();
        ipc.stored.borrow_mut().shims.push(CliShimEntry {
            name: "demo".to_string(),
            enabled: false,
            target: Some("AI".to_string()),
            ..Default::default()
        });

        let env = ShimEnv {
            shims_dir: shims_dir.clone(),
            config_path: tmp.path().join("cli-shims.json"),
            billow_exe: tmp.path().join("billow"),
            process_path: vec![shims_dir, real_dir],
            system_path: Vec::new(),
            mock_user_path_file: None,
        };

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = dispatch_shim_invocation(&ipc, &env, "demo", &[], &mut out, &mut err).unwrap();
        assert_eq!(code, 0);
        assert!(
            ipc.registered_sessions.borrow().is_empty(),
            "disabled shim must pass through directly without registering a proxy session"
        );
    }

    #[test]
    fn enabled_shim_registers_shim_origin_and_prepends_args() {
        let tmp = tempfile::tempdir().unwrap();
        let shims_dir = tmp.path().join("shims");
        let real_dir = tmp.path().join("real");
        fs::create_dir_all(&shims_dir).unwrap();
        fs::create_dir_all(&real_dir).unwrap();

        let marker = tmp.path().join("args.txt");
        #[cfg(target_os = "windows")]
        let script = format!("@echo off\r\necho %* > \"{}\"\r\n", marker.display());
        #[cfg(not(target_os = "windows"))]
        let script = format!("#!/bin/sh\nprintf '%s' \"$*\" > \"{}\"\n", marker.display());
        make_fake_exec(&real_dir, "demo", script.as_bytes());

        let ipc = MockShimIpc::online();
        ipc.stored.borrow_mut().shims.push(CliShimEntry {
            name: "demo".to_string(),
            enabled: true,
            target: Some("AI-Group".to_string()),
            strict: true,
            prepend_args: vec!["--first".to_string()],
            ..Default::default()
        });

        let env = ShimEnv {
            shims_dir: shims_dir.clone(),
            config_path: tmp.path().join("cli-shims.json"),
            billow_exe: tmp.path().join("billow"),
            process_path: vec![shims_dir, real_dir],
            system_path: Vec::new(),
            mock_user_path_file: None,
        };

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = dispatch_shim_invocation(
            &ipc,
            &env,
            "demo",
            &["--second".to_string()],
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, 0);
        let sessions = ipc.registered_sessions.borrow();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0]["origin"], "shim");
        assert_eq!(sessions[0]["target"], "AI-Group");
        assert_eq!(sessions[0]["strict"], true);

        let recorded = fs::read_to_string(&marker).unwrap();
        assert!(recorded.contains("--first"));
        assert!(recorded.contains("--second"));
    }

    #[test]
    fn unix_rc_block_update_is_idempotent_and_cleanly_removable() {
        let dir = PathBuf::from("/home/dev/.local/share/billow/shims");
        let base = "export EDITOR=vim\n";
        let enabled = update_unix_rc_content(base, &dir, true);
        assert!(enabled.contains(UNIX_RC_START));
        assert!(enabled.contains("/home/dev/.local/share/billow/shims:$PATH"));
        // Calling enable twice does not duplicate the block.
        let enabled_twice = update_unix_rc_content(&enabled, &dir, true);
        assert_eq!(enabled, enabled_twice);
        // Disabling removes the block cleanly while preserving user lines.
        let disabled = update_unix_rc_content(&enabled, &dir, false);
        assert_eq!(disabled, base);
    }

    #[test]
    fn shim_validation_rejects_reserved_names_and_strict_direct() {
        let reserved = CliShimEntry {
            name: "billow.com".to_string(),
            ..Default::default()
        };
        assert!(reserved.validate().is_err());

        let strict_direct = CliShimEntry {
            name: "codex".to_string(),
            strict: true,
            target: Some("DIRECT".to_string()),
            ..Default::default()
        };
        assert!(strict_direct.validate().is_err());

        let traversal = CliShimEntry {
            name: "codex".to_string(),
            cwd: Some("/workspace/../etc".to_string()),
            ..Default::default()
        };
        assert!(traversal.validate().is_err());

        let bare_ext = CliShimEntry {
            name: ".exe".to_string(),
            ..Default::default()
        };
        assert!(bare_ext.validate().is_err());
    }

    #[test]
    fn linux_config_path_uses_xdg_config_home_or_home_dot_config() {
        let tmp = tempfile::tempdir().unwrap();
        let xdg_cfg = tmp.path().join("custom-xdg-config");
        let fake_home = tmp.path().join("fake-home");

        // 1. XDG_CONFIG_HOME takes precedence over HOME/.config (matching Tauri app_config_dir()).
        let base_xdg = linux_shims_config_base(
            Some(xdg_cfg.as_os_str()),
            Some(fake_home.as_os_str()),
        )
        .unwrap();
        assert_eq!(base_xdg, xdg_cfg);
        assert_eq!(
            resolve_shims_config_path_in_base(&base_xdg, None),
            xdg_cfg.join("app.billow.client.rust").join("cli-shims.json")
        );

        // 2. Empty or unset XDG_CONFIG_HOME falls back to $HOME/.config (never ~/.local/share).
        let base_empty = linux_shims_config_base(
            Some(OsStr::new("")),
            Some(fake_home.as_os_str()),
        )
        .unwrap();
        assert_eq!(base_empty, fake_home.join(".config"));
        let base_unset = linux_shims_config_base(None, Some(fake_home.as_os_str())).unwrap();
        assert_eq!(base_unset, fake_home.join(".config"));

        // 3. Prefers an existing edition config file under the config base.
        let mihomo_cfg = base_unset.join("app.billow.client").join("cli-shims.json");
        fs::create_dir_all(mihomo_cfg.parent().unwrap()).unwrap();
        fs::write(&mihomo_cfg, "{}").unwrap();
        assert_eq!(resolve_shims_config_path_in_base(&base_unset, None), mihomo_cfg);

        // 4. Missing both XDG_CONFIG_HOME and HOME returns an error.
        assert!(linux_shims_config_base(None, None).is_err());
    }

    #[test]
    fn windows_extension_shim_matches_stripped_invocation_and_blocks_collision() {
        let tmp = tempfile::tempdir().unwrap();
        let shims_dir = tmp.path().join("shims");
        let real_dir = tmp.path().join("real");
        fs::create_dir_all(&shims_dir).unwrap();
        fs::create_dir_all(&real_dir).unwrap();

        let fake_billow = tmp.path().join("billow-bin");
        fs::write(&fake_billow, b"billow-cli-v1").unwrap();

        let marker = tmp.path().join("ran.txt");
        #[cfg(target_os = "windows")]
        let script = format!("@echo off\r\necho ran > \"{}\"\r\n", marker.display());
        #[cfg(not(target_os = "windows"))]
        let script = format!("#!/bin/sh\necho ran > \"{}\"\n", marker.display());
        make_fake_exec(&real_dir, "claude", script.as_bytes());

        let env = ShimEnv {
            shims_dir: shims_dir.clone(),
            config_path: tmp.path().join("cli-shims.json"),
            billow_exe: fake_billow,
            process_path: vec![shims_dir.clone(), real_dir],
            system_path: Vec::new(),
            mock_user_path_file: None,
        };

        let ipc = MockShimIpc::online();
        let mut out = Vec::new();
        let mut err = Vec::new();

        // 1. Add `claude.exe` with `--strict`
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Add(ShimAddArgs {
                name: "claude.exe".to_string(),
                target: Some("AI-Group".to_string()),
                strict: true,
                inherit_children: true,
                allow_quic: false,
                bypass_tailscale: false,
                bypass_lan: false,
                cwd: None,
                prepend_args: Vec::new(),
                target_binary: None,
                notes: String::new(),
                enabled: true,
                json: true,
            }),
            &mut out,
        )
        .unwrap();

        // 2. Adding `claude` must be rejected due to executable stem collision!
        let dup_err = execute_shim(
            &ipc,
            &env,
            &ShimCommand::Add(ShimAddArgs {
                name: "claude".to_string(),
                target: Some("AI-Group".to_string()),
                strict: false,
                inherit_children: true,
                allow_quic: false,
                bypass_tailscale: false,
                bypass_lan: false,
                cwd: None,
                prepend_args: Vec::new(),
                target_binary: None,
                notes: String::new(),
                enabled: true,
                json: false,
            }),
            &mut out,
        )
        .unwrap_err();
        assert!(dup_err.contains("冲突"), "unexpected error: {dup_err}");

        // Config validation also rejects both `claude` and `claude.exe` coexisting.
        let bad_cfg = CliShimsConfig {
            version: 1,
            path_enabled: false,
            shims: vec![
                CliShimEntry {
                    name: "claude".to_string(),
                    ..Default::default()
                },
                CliShimEntry {
                    name: "claude.exe".to_string(),
                    ..Default::default()
                },
            ],
        };
        assert!(bad_cfg.validate().is_err());

        // 3. Running `shims/claude.exe`: detect_shim_invocation strips `.exe` -> "claude".
        // dispatch_shim_invocation MUST match `claude.exe` and register strict session (NOT passthrough).
        let detected =
            crate::cli::detect_shim_invocation(r"C:\Users\dev\AppData\Local\Billow\shims\claude.exe")
                .unwrap();
        assert_eq!(detected, "claude");
        let code =
            dispatch_shim_invocation(&ipc, &env, &detected, &[], &mut out, &mut err).unwrap();
        assert_eq!(code, 0);
        let sessions = ipc.registered_sessions.borrow();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0]["strict"], true);
        assert_eq!(sessions[0]["target"], "AI-Group");
        assert!(marker.is_file());
        let _ = fs::remove_file(&marker);

        // 4. Offline desktop IPC + strict `claude.exe`: MUST fail closed and MUST NOT run real binary!
        let offline_ipc = MockShimIpc {
            online: false,
            stored: RefCell::new(CliShimsConfig::default()),
            registered_sessions: RefCell::new(Vec::new()),
        };
        let offline_res =
            dispatch_shim_invocation(&offline_ipc, &env, &detected, &[], &mut out, &mut err);
        assert!(
            offline_res.is_err(),
            "offline strict shim must fail closed instead of falling back to passthrough"
        );
        assert!(
            !marker.exists(),
            "real binary must NOT execute when strict shim fails closed offline"
        );

        // 5. Managing the `claude.exe` entry using stem `claude` (disable & remove) works consistently.
        out.clear();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Disable {
                name: "claude".to_string(),
                json: true,
            },
            &mut out,
        )
        .unwrap();
        assert!(!ipc.stored.borrow().shims[0].enabled);

        out.clear();
        execute_shim(
            &ipc,
            &env,
            &ShimCommand::Remove {
                name: "claude".to_string(),
                json: true,
            },
            &mut out,
        )
        .unwrap();
        assert!(ipc.stored.borrow().shims.is_empty());
        assert!(!shims_dir.join(shim_filename("claude.exe")).exists());
    }
}
