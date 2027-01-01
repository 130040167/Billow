//! User-level authenticated local IPC server/client and shared CLI shim persistence (R6, R11).
//!
//! Security boundary:
//! - Windows: Named Pipe `\\.\pipe\billow-control-<edition>-<sid>` protected by an explicit
//!   protected DACL (`D:P(A;;GA;;;<USER_SID>)`) granting access ONLY to the current user's SID.
//! - macOS / Linux: Unix Domain Socket with `0600` file permissions inside a `0700` directory,
//!   plus per-connection peer UID verification (`SO_PEERCRED` / `getpeereid`).
//!
//! Both `billow` CLI control commands (`billow.*`) and `billow mcp` (stdio bridge) share this
//! single authenticated local IPC channel without opening any network port.

#![allow(dead_code)]

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::engine::Engine;

/// Hard cap on a single line-delimited JSON-RPC frame over local IPC (4 MiB).
pub const MAX_IPC_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum simultaneous IPC client connections served by the desktop process.
const MAX_CONCURRENT_CLIENTS: usize = 32;
/// Maximum persisted CLI shim entries.
pub const MAX_CLI_SHIMS: usize = 128;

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

// ---------------------------------------------------------------------------
// Shared CLI Shim Persistence (R6, R11, R12)
// ---------------------------------------------------------------------------

/// One transparent CLI command shim definition shared by `billow-cli` and desktop UI (R6).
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
        if name.contains('/') || name.contains('\\') || name.contains("..") || name.contains(char::is_whitespace) {
            return Err(format!("命令托管名称「{name}」包含非法字符"));
        }
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(format!("命令托管名称「{name}」仅支持字母、数字及 - _ ."));
        }
        let lower = name.to_ascii_lowercase();
        let stem = canonical_shim_key(name);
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

/// Canonical deduplication key matching `billow-cli`: trims whitespace, strips a single
/// trailing Windows executable extension (`.exe`/`.com`/`.cmd`/`.bat`), and lowercases.
pub fn canonical_shim_key(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    let stem = lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .or_else(|| lower.strip_suffix(".com"))
        .unwrap_or(&lower);
    stem.to_string()
}

/// Persisted CLI shim configuration (`cli-shims.json`).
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
                return Err(format!("存在重复的命令托管名称「{}」", entry.name));
            }
        }
        Ok(())
    }

    pub fn to_backup_value(&self) -> Option<Value> {
        if !self.path_enabled && self.shims.is_empty() {
            return None;
        }
        serde_json::to_value(self).ok()
    }

    pub fn from_backup_value(value: Option<&Value>) -> Self {
        value
            .and_then(|v| serde_json::from_value::<Self>(v.clone()).ok())
            .map(Self::normalized)
            .unwrap_or_default()
    }
}

pub fn load_cli_shims(path: &Path) -> CliShimsConfig {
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

pub fn save_cli_shims(path: &Path, config: &CliShimsConfig) -> Result<(), String> {
    let normalized = config.clone().normalized();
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

// ---------------------------------------------------------------------------
// Authenticated Local IPC Transport (Windows SID DACL Pipe / Unix 0600 Socket)
// ---------------------------------------------------------------------------

/// Concrete local IPC endpoint address for the current platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IpcEndpoint {
    WindowsPipe { name: String },
    UnixSocket { path: PathBuf },
}

impl IpcEndpoint {
    pub fn display(&self) -> String {
        match self {
            Self::WindowsPipe { name } => name.clone(),
            Self::UnixSocket { path } => path.display().to_string(),
        }
    }
}

/// Builds the canonical Windows pipe name `\\.\pipe\billow-control-<edition>-<sid>`.
pub fn format_windows_pipe_name(edition: Engine, user_sid: &str) -> String {
    let ed = match edition {
        Engine::Mihomo => "mihomo",
        Engine::Rust => "rust",
    };
    let clean_sid: String = user_sid
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(96)
        .collect();
    let suffix = if clean_sid.is_empty() {
        "user".to_string()
    } else {
        clean_sid
    };
    format!(r"\\.\pipe\billow-control-{ed}-{suffix}")
}

/// Builds the strict Windows SDDL granting Generic All ONLY to `user_sid`.
/// `D:P` = Protected DACL (no inherited ACEs), `(A;;GA;;;<sid>)` = Allow Generic All to `<sid>`.
pub fn build_current_user_only_sddl(user_sid: &str) -> Result<String, String> {
    let sid = user_sid.trim();
    if !sid.starts_with("S-1-")
        || !sid
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'S' | '-'))
    {
        return Err(format!("invalid Windows user SID: {sid}"));
    }
    Ok(format!("D:P(A;;GA;;;{sid})"))
}

/// Computes the canonical user-only local IPC endpoint for the active edition.
pub fn default_endpoint(edition: Engine, runtime_dir: Option<&Path>) -> Result<IpcEndpoint, String> {
    #[cfg(target_os = "windows")]
    {
        let _ = runtime_dir;
        let sid = windows_impl::current_user_sid()?;
        Ok(IpcEndpoint::WindowsPipe {
            name: format_windows_pipe_name(edition, &sid),
        })
    }
    #[cfg(unix)]
    {
        let ed = match edition {
            Engine::Mihomo => "mihomo",
            Engine::Rust => "rust",
        };
        let base = runtime_dir
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_RUNTIME_DIR")
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(std::env::temp_dir);
        let uid = unix_impl::current_euid();
        Ok(IpcEndpoint::UnixSocket {
            path: base
                .join(format!("billow-ipc-{uid}"))
                .join(format!("billow-control-{ed}.sock")),
        })
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = (edition, runtime_dir);
        Err("local IPC is unsupported on this platform".to_string())
    }
}

/// Handler callback processing one raw JSON-RPC 2.0 request string and returning
/// `Some(response_json)` for requests or `None` for notifications.
pub type IpcRequestHandler = Arc<dyn Fn(&str) -> Option<String> + Send + Sync + 'static>;

/// Running local IPC server handle; stopping or dropping signals clean shutdown.
pub struct IpcServerHandle {
    endpoint: IpcEndpoint,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl IpcServerHandle {
    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Poke the listener once so a blocking accept wakes immediately.
        let _ = poke_endpoint(&self.endpoint);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        #[cfg(unix)]
        if let IpcEndpoint::UnixSocket { ref path } = self.endpoint {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the user-only local IPC server bound to `endpoint`.
pub fn start_server(
    endpoint: IpcEndpoint,
    handler: IpcRequestHandler,
) -> Result<IpcServerHandle, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let active_clients = Arc::new(AtomicUsize::new(0));

    match &endpoint {
        #[cfg(target_os = "windows")]
        IpcEndpoint::WindowsPipe { name } => {
            let sid = windows_impl::current_user_sid()?;
            let sddl = build_current_user_only_sddl(&sid)?;
            let first_pipe = windows_impl::create_pipe_instance(name, &sddl, true)?;
            let pipe_name = name.clone();
            let stop_flag = Arc::clone(&stop);
            let join = std::thread::Builder::new()
                .name("billow-local-ipc".to_string())
                .spawn(move || {
                    windows_impl::serve_loop(
                        pipe_name,
                        sddl,
                        sid,
                        first_pipe,
                        stop_flag,
                        active_clients,
                        handler,
                    );
                })
                .map_err(|e| format!("failed to spawn local IPC thread: {e}"))?;
            Ok(IpcServerHandle {
                endpoint,
                stop,
                join: Some(join),
            })
        }
        #[cfg(unix)]
        IpcEndpoint::UnixSocket { path } => {
            let listener = unix_impl::bind_socket(path)?;
            let stop_flag = Arc::clone(&stop);
            let join = std::thread::Builder::new()
                .name("billow-local-ipc".to_string())
                .spawn(move || {
                    unix_impl::serve_loop(listener, stop_flag, active_clients, handler);
                })
                .map_err(|e| format!("failed to spawn local IPC thread: {e}"))?;
            Ok(IpcServerHandle {
                endpoint,
                stop,
                join: Some(join),
            })
        }
        #[allow(unreachable_patterns)]
        _ => Err("unsupported IPC endpoint on this platform".to_string()),
    }
}

/// Sends one JSON-RPC 2.0 request line over `endpoint` and reads one response line.
pub fn send_request_line(
    endpoint: &IpcEndpoint,
    request_line: &str,
    timeout: Duration,
) -> Result<String, String> {
    if request_line.len() > MAX_IPC_LINE_BYTES {
        return Err("IPC request exceeds maximum frame size".to_string());
    }
    match endpoint {
        #[cfg(target_os = "windows")]
        IpcEndpoint::WindowsPipe { name } => {
            windows_impl::client_roundtrip(name, request_line, timeout)
        }
        #[cfg(unix)]
        IpcEndpoint::UnixSocket { path } => {
            unix_impl::client_roundtrip(path, request_line, timeout)
        }
        #[allow(unreachable_patterns)]
        _ => Err("unsupported IPC endpoint on this platform".to_string()),
    }
}

/// Convenience helper for structured JSON-RPC 2.0 invocation over local IPC.
pub fn call_rpc(
    endpoint: &IpcEndpoint,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params,
    });
    let raw = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    let resp_line = send_request_line(endpoint, &raw, timeout)?;
    let resp: Value = serde_json::from_str(&resp_line)
        .map_err(|e| format!("invalid IPC JSON response: {e}"))?;
    if let Some(err) = resp.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("IPC error");
        return Err(msg.to_string());
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

fn poke_endpoint(endpoint: &IpcEndpoint) -> Result<(), String> {
    match endpoint {
        #[cfg(target_os = "windows")]
        IpcEndpoint::WindowsPipe { name } => windows_impl::poke_pipe(name),
        #[cfg(unix)]
        IpcEndpoint::UnixSocket { path } => {
            let _ = std::os::unix::net::UnixStream::connect(path);
            Ok(())
        }
        #[allow(unreachable_patterns)]
        _ => Ok(()),
    }
}

/// Shared framed JSON-RPC line loop for any bidirectional stream.
fn serve_stream<S: Read + Write>(
    stream: S,
    stop: &AtomicBool,
    handler: &IpcRequestHandler,
) {
    // We split read/write via a tiny buffered reader over `&mut S` using a cloned handle
    // or manual line accumulation so we never require `try_clone()` on pipe handles.
    let mut stream = stream;
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    while !stop.load(Ordering::Acquire) {
        let n = match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_IPC_LINE_BYTES {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "request frame exceeds 4 MiB limit" }
            });
            let _ = write_json_line(&mut stream, &err.to_string());
            break;
        }
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = match std::str::from_utf8(&line_bytes) {
                Ok(s) => s.trim(),
                Err(_) => {
                    let err = json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": "invalid UTF-8 frame" }
                    });
                    if write_json_line(&mut stream, &err.to_string()).is_err() {
                        return;
                    }
                    continue;
                }
            };
            if line.is_empty() {
                continue;
            }
            if let Some(reply) = handler(line) {
                if write_json_line(&mut stream, &reply).is_err() {
                    return;
                }
            }
        }
    }
}

fn write_json_line<W: Write>(w: &mut W, payload: &str) -> std::io::Result<()> {
    let clean = payload.replace(['\r', '\n'], " ");
    w.write_all(clean.as_bytes())?;
    w.write_all(b"\n")?;
    w.flush()
}

/// Reads a single `\n`-terminated line up to `MAX_IPC_LINE_BYTES`.
fn read_bounded_line<R: Read>(reader: &mut BufReader<R>) -> Result<String, String> {
    let mut out = Vec::new();
    let mut total = 0usize;
    loop {
        let available = reader
            .fill_buf()
            .map_err(|e| format!("IPC read failed: {e}"))?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            total += pos;
            if total > MAX_IPC_LINE_BYTES {
                return Err("IPC response exceeds maximum frame size".to_string());
            }
            out.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        let len = available.len();
        total += len;
        if total > MAX_IPC_LINE_BYTES {
            return Err("IPC response exceeds maximum frame size".to_string());
        }
        out.extend_from_slice(available);
        reader.consume(len);
    }
    String::from_utf8(out)
        .map(|s| s.trim().to_string())
        .map_err(|e| format!("invalid UTF-8 in IPC response: {e}"))
}

// ---------------------------------------------------------------------------
// Windows Implementation: Named Pipe with Current-User-Only SID DACL
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
#[allow(clashing_extern_declarations)]
mod windows_impl {
    use super::*;
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const PROCESS_QUERY_LIMITED_INFORMATION: Dword = 0x1000;
    const TOKEN_QUERY: Dword = 0x0008;
    const TOKEN_USER_CLASS: Dword = 1;
    const SDDL_REVISION_1: Dword = 1;
    const PIPE_ACCESS_DUPLEX: Dword = 0x0000_0003;
    const FILE_FLAG_FIRST_PIPE_INSTANCE: Dword = 0x0008_0000;
    const PIPE_TYPE_BYTE: Dword = 0x0000_0000;
    const PIPE_READMODE_BYTE: Dword = 0x0000_0000;
    const PIPE_WAIT: Dword = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: Dword = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: Dword = 255;
    const ERROR_PIPE_CONNECTED: Dword = 535;
    const ERROR_INSUFFICIENT_BUFFER: Dword = 122;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: Dword,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: Bool,
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: Dword,
    }

    #[repr(C)]
    struct TokenUser {
        user: SidAndAttributes,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentThread() -> Handle;
        fn OpenProcess(
            desired_access: Dword,
            inherit_handle: Bool,
            process_id: Dword,
        ) -> Handle;
        fn GetNamedPipeClientProcessId(pipe: Handle, client_process_id: *mut Dword) -> Bool;
        fn CloseHandle(h: Handle) -> Bool;
        fn GetLastError() -> Dword;
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: Dword,
            dw_pipe_mode: Dword,
            n_max_instances: Dword,
            n_out_buffer_size: Dword,
            n_in_buffer_size: Dword,
            n_default_time_out: Dword,
            lp_security_attributes: *const SecurityAttributes,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut c_void) -> Bool;
        fn DisconnectNamedPipe(h_named_pipe: Handle) -> Bool;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: Dword) -> Bool;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: Dword,
            token_handle: *mut Handle,
        ) -> Bool;
        fn OpenThreadToken(
            thread_handle: Handle,
            desired_access: Dword,
            open_as_self: Bool,
            token_handle: *mut Handle,
        ) -> Bool;
        fn ImpersonateNamedPipeClient(h_named_pipe: Handle) -> Bool;
        fn RevertToSelf() -> Bool;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: Dword,
            token_information: *mut c_void,
            token_information_length: Dword,
            return_length: *mut Dword,
        ) -> Bool;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> Bool;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: Dword,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut Dword,
        ) -> Bool;
    }

    pub(super) struct PipeHandle(Handle);

    // SAFETY: Windows named pipe HANDLEs can be transferred across threads.
    unsafe impl Send for PipeHandle {}

    impl Drop for PipeHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = DisconnectNamedPipe(self.0);
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    unsafe fn token_user_sid(token: Handle) -> Result<String, String> {
        unsafe {
            let mut needed: Dword = 0;
            let _ = GetTokenInformation(
                token,
                TOKEN_USER_CLASS,
                ptr::null_mut(),
                0,
                &mut needed,
            );
            let err = GetLastError();
            if err != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
                return Err(format!("GetTokenInformation(size) failed: {err}"));
            }
            let mut buffer = vec![0u8; needed as usize];
            let ok = GetTokenInformation(
                token,
                TOKEN_USER_CLASS,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut needed,
            );
            if ok == 0 {
                return Err(format!("GetTokenInformation failed: {}", GetLastError()));
            }
            let token_user = &*(buffer.as_ptr() as *const TokenUser);
            let mut wide_sid: *mut u16 = ptr::null_mut();
            if ConvertSidToStringSidW(token_user.user.sid, &mut wide_sid) == 0 || wide_sid.is_null() {
                return Err(format!("ConvertSidToStringSidW failed: {}", GetLastError()));
            }
            let mut len = 0usize;
            while *wide_sid.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(wide_sid, len);
            let sid = String::from_utf16_lossy(slice);
            let _ = LocalFree(wide_sid as *mut c_void);
            Ok(sid)
        }
    }

    pub(super) fn current_user_sid() -> Result<String, String> {
        unsafe {
            let mut token: Handle = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(format!("OpenProcessToken failed: {}", GetLastError()));
            }
            let res = token_user_sid(token);
            let _ = CloseHandle(token);
            res
        }
    }

    /// Verifies the connected client's user SID via its process token (works before
    /// reading any bytes). Returns `Some(true)` on match, `Some(false)` on definite
    /// SID mismatch, or `None` if opening the client process was denied (e.g. elevated
    /// client talking to a medium-integrity server), in which case we fall back to
    /// `ImpersonateNamedPipeClient` after the first byte is read.
    fn verify_client_pid_sid(pipe: Handle, expected_sid: &str) -> Option<bool> {
        unsafe {
            let mut pid: Dword = 0;
            if GetNamedPipeClientProcessId(pipe, &mut pid) == 0 || pid == 0 {
                return None;
            }
            let proc_handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc_handle.is_null() {
                return None;
            }
            let mut token: Handle = ptr::null_mut();
            let opened = OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token);
            let _ = CloseHandle(proc_handle);
            if opened == 0 {
                return None;
            }
            let res = token_user_sid(token);
            let _ = CloseHandle(token);
            res.ok().map(|sid| sid.eq_ignore_ascii_case(expected_sid))
        }
    }

    /// Fallback SID verification using `ImpersonateNamedPipeClient` (requires at least
    /// one byte to have been read from the pipe on Windows).
    fn verify_client_impersonated_sid(pipe: Handle, expected_sid: &str) -> bool {
        unsafe {
            if ImpersonateNamedPipeClient(pipe) == 0 {
                return false;
            }
            let matched = (|| {
                let mut token: Handle = ptr::null_mut();
                if OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) == 0 {
                    return false;
                }
                let res = token_user_sid(token);
                let _ = CloseHandle(token);
                res.is_ok_and(|sid| sid.eq_ignore_ascii_case(expected_sid))
            })();
            let _ = RevertToSelf();
            matched
        }
    }

    struct VerifiedPipeStream {
        file: fs::File,
        raw_handle: Handle,
        expected_sid: String,
        verified: bool,
    }

    impl Read for VerifiedPipeStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.file.read(buf)?;
            if n > 0 && !self.verified {
                if !verify_client_impersonated_sid(self.raw_handle, &self.expected_sid) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "IPC client user SID mismatch",
                    ));
                }
                self.verified = true;
            }
            Ok(n)
        }
    }

    impl Write for VerifiedPipeStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.file.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.file.flush()
        }
    }

    pub(super) fn create_pipe_instance(
        name: &str,
        sddl: &str,
        first_instance: bool,
    ) -> Result<PipeHandle, String> {
        let wide_name = to_wide_null(name);
        let wide_sddl = to_wide_null(sddl);
        let open_mode = if first_instance {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            PIPE_ACCESS_DUPLEX
        };
        unsafe {
            let mut sd: *mut c_void = ptr::null_mut();
            let mut sd_size: Dword = 0;
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                &mut sd_size,
            ) == 0
                || sd.is_null()
            {
                return Err(format!(
                    "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {}",
                    GetLastError()
                ));
            }
            let sa = SecurityAttributes {
                n_length: std::mem::size_of::<SecurityAttributes>() as Dword,
                lp_security_descriptor: sd,
                b_inherit_handle: 0,
            };
            let handle = CreateNamedPipeW(
                wide_name.as_ptr(),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                5000,
                &sa,
            );
            let last_err = GetLastError();
            let _ = LocalFree(sd);
            if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                return Err(format!("CreateNamedPipeW({name}) failed: {last_err}"));
            }
            Ok(PipeHandle(handle))
        }
    }

    pub(super) fn serve_loop(
        pipe_name: String,
        sddl: String,
        expected_sid: String,
        mut pending: PipeHandle,
        stop: Arc<AtomicBool>,
        active_clients: Arc<AtomicUsize>,
        handler: IpcRequestHandler,
    ) {
        while !stop.load(Ordering::Acquire) {
            let connected = unsafe {
                if ConnectNamedPipe(pending.0, ptr::null_mut()) != 0 {
                    true
                } else {
                    GetLastError() == ERROR_PIPE_CONNECTED
                }
            };
            if stop.load(Ordering::Acquire) {
                break;
            }
            let next_pipe = match create_pipe_instance(&pipe_name, &sddl, false) {
                Ok(h) => h,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            };
            let current = std::mem::replace(&mut pending, next_pipe);
            if !connected {
                continue;
            }
            let pre_verified = match verify_client_pid_sid(current.0, &expected_sid) {
                Some(true) => true,
                Some(false) => {
                    drop(current);
                    continue;
                }
                None => false,
            };
            if active_clients.load(Ordering::Acquire) >= MAX_CONCURRENT_CLIENTS {
                drop(current);
                continue;
            }
            let stop_c = Arc::clone(&stop);
            let handler_c = Arc::clone(&handler);
            let active_c = Arc::clone(&active_clients);
            let expected_sid_c = expected_sid.clone();
            active_c.fetch_add(1, Ordering::AcqRel);
            let _ = std::thread::Builder::new()
                .name("billow-ipc-client".to_string())
                .spawn(move || {
                    let raw = current.0;
                    std::mem::forget(current);
                    // SAFETY: `raw` is a connected named pipe handle exclusively owned here.
                    let file = unsafe { fs::File::from_raw_handle(raw as RawHandle) };
                    let stream = VerifiedPipeStream {
                        file,
                        raw_handle: raw,
                        expected_sid: expected_sid_c,
                        verified: pre_verified,
                    };
                    serve_stream(stream, &stop_c, &handler_c);
                    active_c.fetch_sub(1, Ordering::AcqRel);
                });
        }
    }

    pub(super) fn poke_pipe(name: &str) -> Result<(), String> {
        let _ = OpenOptions::new().read(true).write(true).open(name);
        Ok(())
    }

    pub(super) fn client_roundtrip(
        name: &str,
        request_line: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        let wide_name = to_wide_null(name);
        let wait_ms = timeout.as_millis().clamp(100, 30_000) as Dword;
        let deadline = std::time::Instant::now() + timeout;
        let mut file = loop {
            match OpenOptions::new().read(true).write(true).open(name) {
                Ok(f) => break f,
                Err(err) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(format!("无法连接 Billow 本地 IPC ({name}): {err}"));
                    }
                    unsafe {
                        let _ = WaitNamedPipeW(wide_name.as_ptr(), wait_ms.min(250));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        };
        write_json_line(&mut file, request_line)
            .map_err(|e| format!("写入本地 IPC 失败: {e}"))?;
        let mut reader = BufReader::new(file);
        read_bounded_line(&mut reader)
    }
}

// ---------------------------------------------------------------------------
// Unix Implementation: 0600 Domain Socket + Peer UID Verification
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod unix_impl {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub(super) fn current_euid() -> u32 {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
        {
            unsafe { libc::geteuid() }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "android")))]
        {
            0
        }
    }

    pub(super) fn bind_socket(path: &Path) -> Result<UnixListener, String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create IPC socket dir: {e}"))?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        let listener =
            UnixListener::bind(path).map_err(|e| format!("failed to bind IPC socket: {e}"))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to chmod 0600 on IPC socket: {e}"))?;
        Ok(listener)
    }

    fn verify_peer_uid(stream: &UnixStream) -> bool {
        let expected = current_euid();
        #[cfg(target_os = "linux")]
        unsafe {
            let mut cred = libc::ucred {
                pid: 0,
                uid: u32::MAX,
                gid: u32::MAX,
            };
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            let rc = libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            );
            rc == 0 && cred.uid == expected
        }
        #[cfg(target_os = "macos")]
        unsafe {
            let mut euid: libc::uid_t = u32::MAX;
            let mut egid: libc::gid_t = u32::MAX;
            let rc = libc::getpeereid(stream.as_raw_fd(), &mut euid, &mut egid);
            rc == 0 && euid == expected
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = (stream, expected);
            true
        }
    }

    pub(super) fn serve_loop(
        listener: UnixListener,
        stop: Arc<AtomicBool>,
        active_clients: Arc<AtomicUsize>,
        handler: IpcRequestHandler,
    ) {
        for incoming in listener.incoming() {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let Ok(stream) = incoming else {
                continue;
            };
            if !verify_peer_uid(&stream) {
                continue;
            }
            if active_clients.load(Ordering::Acquire) >= MAX_CONCURRENT_CLIENTS {
                continue;
            }
            // Do not set a short idle read timeout on long-lived `billow mcp` stdio bridges.
            let _ = stream.set_read_timeout(None);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
            let stop_c = Arc::clone(&stop);
            let handler_c = Arc::clone(&handler);
            let active_c = Arc::clone(&active_clients);
            active_c.fetch_add(1, Ordering::AcqRel);
            let _ = std::thread::Builder::new()
                .name("billow-ipc-client".to_string())
                .spawn(move || {
                    serve_stream(stream, &stop_c, &handler_c);
                    active_c.fetch_sub(1, Ordering::AcqRel);
                });
        }
    }

    pub(super) fn client_roundtrip(
        path: &Path,
        request_line: &str,
        timeout: Duration,
    ) -> Result<String, String> {
        let mut stream = UnixStream::connect(path)
            .map_err(|e| format!("无法连接 Billow 本地 IPC ({}): {e}", path.display()))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        write_json_line(&mut stream, request_line)
            .map_err(|e| format!("写入本地 IPC 失败: {e}"))?;
        let mut reader = BufReader::new(stream);
        read_bounded_line(&mut reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_pipe_name_and_sddl_enforce_current_user_only_dacl() {
        let name = format_windows_pipe_name(Engine::Rust, "S-1-5-21-100-200-300-1001");
        assert_eq!(name, r"\\.\pipe\billow-control-rust-S-1-5-21-100-200-300-1001");

        let sddl = build_current_user_only_sddl("S-1-5-21-100-200-300-1001").unwrap();
        assert_eq!(sddl, "D:P(A;;GA;;;S-1-5-21-100-200-300-1001)");
        assert!(!sddl.contains("WD")); // No Everyone
        assert!(!sddl.contains("AU")); // No Authenticated Users
        assert!(build_current_user_only_sddl("invalid-sid").is_err());
        assert!(build_current_user_only_sddl("S-1-5-21;inject").is_err());
    }

    #[test]
    fn cli_shim_validation_rejects_reserved_traversal_and_strict_direct() {
        let mut bad_reserved = CliShimEntry {
            name: "billow".to_string(),
            ..Default::default()
        };
        assert!(bad_reserved.validate().is_err());

        bad_reserved.name = "billow.exe".to_string();
        assert!(bad_reserved.validate().is_err());

        let bad_strict = CliShimEntry {
            name: "claude".to_string(),
            strict: true,
            target: Some("DIRECT".to_string()),
            ..Default::default()
        };
        assert!(bad_strict.validate().is_err());

        let bad_cwd = CliShimEntry {
            name: "claude".to_string(),
            cwd: Some("/tmp/../etc".to_string()),
            ..Default::default()
        };
        assert!(bad_cwd.validate().is_err());

        let ok = CliShimEntry {
            name: "claude".to_string(),
            strict: true,
            target: Some("AI-Group".to_string()),
            cwd: Some("/workspace/repo".to_string()),
            ..Default::default()
        };
        assert!(ok.validate().is_ok());
    }

    #[test]
    fn cli_shims_persist_and_backup_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cli-shims.json");
        let cfg = CliShimsConfig {
            version: 1,
            path_enabled: true,
            shims: vec![CliShimEntry {
                name: "codex".to_string(),
                enabled: true,
                target: Some("US-AI".to_string()),
                strict: true,
                inherit_children: true,
                prepend_args: vec!["--model".to_string(), "gpt-5".to_string()],
                ..Default::default()
            }],
        };
        save_cli_shims(&path, &cfg).unwrap();
        let loaded = load_cli_shims(&path);
        assert_eq!(loaded, cfg);

        let backup_val = loaded.to_backup_value();
        assert!(backup_val.is_some());
        let restored = CliShimsConfig::from_backup_value(backup_val.as_ref());
        assert_eq!(restored, cfg);
    }

    #[test]
    fn local_ipc_server_and_client_roundtrip() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        #[cfg(target_os = "windows")]
        let endpoint = IpcEndpoint::WindowsPipe {
            name: format!(r"\\.\pipe\billow-test-ipc-{}-{}", std::process::id(), nonce),
        };
        #[cfg(unix)]
        let _tmp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let endpoint = IpcEndpoint::UnixSocket {
            path: _tmp.path().join(format!("ipc-{nonce}.sock")),
        };

        let handler: IpcRequestHandler = Arc::new(|line: &str| {
            let v: Value = serde_json::from_str(line).ok()?;
            let id = v.get("id").cloned().unwrap_or(Value::Null);
            let method = v.get("method").and_then(Value::as_str).unwrap_or("");
            Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "echo": method, "ok": true }
                })
                .to_string(),
            )
        });

        let mut server = start_server(endpoint.clone(), handler).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let IpcEndpoint::UnixSocket { ref path } = endpoint {
                let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }

        let res = call_rpc(&endpoint, "billow.ping", json!({}), Duration::from_secs(3)).unwrap();
        assert_eq!(res["echo"], "billow.ping");
        assert_eq!(res["ok"], true);
        server.stop();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_first_pipe_instance_rejects_duplicate_squatter() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = IpcEndpoint::WindowsPipe {
            name: format!(r"\\.\pipe\billow-test-first-{}-{}", std::process::id(), nonce),
        };
        let handler: IpcRequestHandler = Arc::new(|line: &str| {
            let v: Value = serde_json::from_str(line).ok()?;
            let id = v.get("id").cloned().unwrap_or(Value::Null);
            Some(json!({ "jsonrpc": "2.0", "id": id, "result": { "ok": true } }).to_string())
        });

        let mut first = start_server(endpoint.clone(), Arc::clone(&handler)).unwrap();
        // A second bind on the same pipe name must fail because FILE_FLAG_FIRST_PIPE_INSTANCE is set.
        let dup = start_server(endpoint.clone(), Arc::clone(&handler));
        assert!(
            dup.is_err(),
            "second server must be rejected when pipe already exists (CWE-421 protection)"
        );

        // Existing server still accepts authenticated current-user clients.
        let res = call_rpc(&endpoint, "billow.ping", json!({}), Duration::from_secs(3)).unwrap();
        assert_eq!(res["ok"], true);

        first.stop();
        // Once released, a fresh server can cleanly bind again.
        let mut rebound = start_server(endpoint, handler).unwrap();
        rebound.stop();
    }

    #[test]
    fn cli_shims_reject_bare_exec_ext_and_stem_collision() {
        let bare = CliShimEntry {
            name: ".exe".into(),
            ..CliShimEntry::default()
        };
        assert!(bare.validate().is_err());

        let cfg = CliShimsConfig {
            version: 1,
            path_enabled: false,
            shims: vec![
                CliShimEntry {
                    name: "claude".into(),
                    ..CliShimEntry::default()
                },
                CliShimEntry {
                    name: "claude.exe".into(),
                    ..CliShimEntry::default()
                },
            ],
        };
        assert!(cfg.validate().is_err());
        assert_eq!(cfg.normalized().shims.len(), 1);
    }
}
