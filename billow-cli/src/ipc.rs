//! User-level authenticated local IPC client matching `src-tauri/src/local_ipc.rs` (R6, R11).
//!
//! Connects to:
//! - Windows: `\\.\pipe\billow-control-<edition>-<USER_SID>`
//! - macOS / Linux: `<app_data_dir>/billow-ipc-<euid>/billow-control-<edition>.sock`
//!   (with `$XDG_RUNTIME_DIR` and temp-dir fallback).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

/// Hard cap on a single line-delimited JSON-RPC frame (matches `local_ipc.rs`).
pub const MAX_IPC_LINE_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcEndpoint {
    WindowsPipe { name: String },
    UnixSocket { path: PathBuf },
}

impl IpcEndpoint {
    pub fn from_override(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.starts_with(r"\\.\pipe\") || trimmed.starts_with(r"\\?\pipe\") {
            Self::WindowsPipe {
                name: trimmed.to_string(),
            }
        } else {
            #[cfg(target_os = "windows")]
            {
                if !trimmed.contains('\\') && !trimmed.contains('/') {
                    return Self::WindowsPipe {
                        name: format!(r"\\.\pipe\{trimmed}"),
                    };
                }
            }
            Self::UnixSocket {
                path: PathBuf::from(trimmed),
            }
        }
    }

    pub fn display(&self) -> String {
        match self {
            Self::WindowsPipe { name } => name.clone(),
            Self::UnixSocket { path } => path.display().to_string(),
        }
    }
}

/// Builds the canonical Windows pipe name `\\.\pipe\billow-control-<edition>-<sid>`.
pub fn format_windows_pipe_name(edition: &str, user_sid: &str) -> String {
    let ed = if edition.eq_ignore_ascii_case("mihomo") {
        "mihomo"
    } else {
        "rust"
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

/// Resolves ordered candidate IPC endpoints for the current user and edition preference.
pub fn candidate_endpoints(
    explicit_override: Option<&str>,
    preferred_edition: Option<&str>,
) -> Result<Vec<IpcEndpoint>, String> {
    if let Some(raw) = explicit_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var("BILLOW_IPC_ENDPOINT")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    {
        return Ok(vec![IpcEndpoint::from_override(&raw)]);
    }

    let pref = preferred_edition
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .or_else(|| {
            std::env::var("BILLOW_EDITION")
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| matches!(s.as_str(), "rust" | "mihomo"))
        })
        .or_else(detect_edition_from_exe_dir);

    let editions: Vec<&str> = match pref.as_deref() {
        Some("mihomo") => vec!["mihomo", "rust"],
        _ => vec!["rust", "mihomo"],
    };

    #[cfg(target_os = "windows")]
    {
        let sid = windows_ipc::current_user_sid()?;
        Ok(editions
            .into_iter()
            .map(|ed| IpcEndpoint::WindowsPipe {
                name: format_windows_pipe_name(ed, &sid),
            })
            .collect())
    }
    #[cfg(unix)]
    {
        let uid = unix_ipc::current_euid();
        let mut out = Vec::new();
        for ed in &editions {
            for base in unix_app_data_bases(ed) {
                let path = base
                    .join(format!("billow-ipc-{uid}"))
                    .join(format!("billow-control-{ed}.sock"));
                if !out.iter().any(|e| matches!(e, IpcEndpoint::UnixSocket { path: p } if p == &path)) {
                    out.push(IpcEndpoint::UnixSocket { path });
                }
            }
        }
        Ok(out)
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = editions;
        Err("local IPC is unsupported on this platform".to_string())
    }
}

fn detect_edition_from_exe_dir() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if dir.join("billow-kernel.exe").is_file()
        || dir.join("billow-kernel").is_file()
        || dir.join("rust-kernel.json").is_file()
    {
        return Some("rust".to_string());
    }
    if dir.join("kernel.br").is_file() || dir.join("kernel.json").is_file() {
        return Some("mihomo".to_string());
    }
    None
}

#[cfg(unix)]
fn unix_app_data_bases(edition: &str) -> Vec<PathBuf> {
    let app_id = if edition == "rust" {
        "app.billow.client.rust"
    } else {
        "app.billow.client"
    };
    let mut bases = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
            bases.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join(app_id),
            );
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
            bases.push(PathBuf::from(xdg_data).join(app_id));
        } else if let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
            bases.push(PathBuf::from(home).join(".local").join("share").join(app_id));
        }
    }
    if let Some(xdg_rt) = std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        bases.push(PathBuf::from(xdg_rt));
    }
    bases.push(std::env::temp_dir());
    bases
}

/// Persistent line-framed local IPC stream (used by both RPC calls and `billow mcp` stdio bridge).
pub struct IpcStream {
    endpoint: IpcEndpoint,
    inner: Box<dyn ReadWrite>,
    read_buf: Vec<u8>,
}

pub trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

impl IpcStream {
    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    pub fn from_io(endpoint: IpcEndpoint, io: Box<dyn ReadWrite>) -> Self {
        Self {
            endpoint,
            inner: io,
            read_buf: Vec::with_capacity(4096),
        }
    }

    pub fn write_line(&mut self, payload: &str) -> Result<(), String> {
        if payload.len() > MAX_IPC_LINE_BYTES {
            return Err("IPC request exceeds 4 MiB frame limit".to_string());
        }
        let clean = payload.replace(['\r', '\n'], " ");
        self.inner
            .write_all(clean.as_bytes())
            .and_then(|_| self.inner.write_all(b"\n"))
            .and_then(|_| self.inner.flush())
            .map_err(|e| format!("写入本地 IPC 失败 ({}): {e}", self.endpoint.display()))
    }

    pub fn read_line(&mut self) -> Result<Option<String>, String> {
        loop {
            if let Some(pos) = self.read_buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.read_buf.drain(..=pos).collect();
                let s = String::from_utf8(line)
                    .map_err(|e| format!("本地 IPC 返回非法 UTF-8: {e}"))?;
                return Ok(Some(s.trim().to_string()));
            }
            if self.read_buf.len() > MAX_IPC_LINE_BYTES {
                return Err("IPC response exceeds 4 MiB frame limit".to_string());
            }
            let mut chunk = [0u8; 4096];
            let n = match self.inner.read(&mut chunk) {
                Ok(0) => {
                    if self.read_buf.is_empty() {
                        return Ok(None);
                    }
                    let rest = std::mem::take(&mut self.read_buf);
                    let s = String::from_utf8(rest)
                        .map_err(|e| format!("本地 IPC 返回非法 UTF-8: {e}"))?;
                    return Ok(Some(s.trim().to_string()));
                }
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(format!("读取本地 IPC 失败 ({}): {e}", self.endpoint.display()));
                }
            };
            self.read_buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// Abstract IPC client so all CLI commands and tests can inject mock or live transports.
pub trait IpcClient {
    fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String>;
    fn open_stream(&self, timeout: Duration) -> Result<IpcStream, String>;
}

#[derive(Debug, Clone)]
pub struct LiveIpcClient {
    pub explicit_override: Option<String>,
    pub preferred_edition: Option<String>,
    pub timeout: Duration,
}

impl LiveIpcClient {
    pub fn new(explicit_override: Option<String>, preferred_edition: Option<String>) -> Self {
        Self {
            explicit_override,
            preferred_edition,
            timeout: DEFAULT_IPC_TIMEOUT,
        }
    }

    pub fn candidates(&self) -> Result<Vec<IpcEndpoint>, String> {
        candidate_endpoints(
            self.explicit_override.as_deref(),
            self.preferred_edition.as_deref(),
        )
    }

    fn connect_any(&self, timeout: Duration, allow_long_read: bool) -> Result<IpcStream, String> {
        let candidates = self.candidates()?;
        let mut last_err = String::new();
        let per_attempt = if candidates.len() > 1 {
            timeout.min(Duration::from_millis(800))
        } else {
            timeout
        };
        for ep in &candidates {
            match connect_endpoint(ep, per_attempt, allow_long_read) {
                Ok(stream) => return Ok(stream),
                Err(err) => last_err = err,
            }
        }
        Err(format!(
            "无法连接到运行中的 Billow 本地 IPC（请确认 Billow 桌面端已启动）：{last_err}"
        ))
    }
}

impl IpcClient for LiveIpcClient {
    fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let raw = serde_json::to_string(&req).map_err(|e| e.to_string())?;
        let mut stream = self.connect_any(self.timeout, false)?;
        stream.write_line(&raw)?;
        let resp_line = stream
            .read_line()?
            .ok_or_else(|| "Billow 本地 IPC 连接提前关闭，未收到响应".to_string())?;
        parse_rpc_response(&resp_line)
    }

    fn open_stream(&self, timeout: Duration) -> Result<IpcStream, String> {
        self.connect_any(timeout, true)
    }
}

pub fn parse_rpc_response(resp_line: &str) -> Result<Value, String> {
    let resp: Value =
        serde_json::from_str(resp_line).map_err(|e| format!("Billow 本地 IPC 返回无效 JSON: {e}"))?;
    if let Some(err) = resp.get("error") {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("IPC error");
        return Err(msg.to_string());
    }
    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
}

pub fn connect_endpoint(
    endpoint: &IpcEndpoint,
    timeout: Duration,
    allow_long_read: bool,
) -> Result<IpcStream, String> {
    match endpoint {
        #[cfg(target_os = "windows")]
        IpcEndpoint::WindowsPipe { name } => {
            let _ = allow_long_read;
            let file = windows_ipc::open_pipe(name, timeout)?;
            Ok(IpcStream::from_io(endpoint.clone(), Box::new(file)))
        }
        #[cfg(unix)]
        IpcEndpoint::UnixSocket { path } => {
            let stream = unix_ipc::open_socket(path, timeout, allow_long_read)?;
            Ok(IpcStream::from_io(endpoint.clone(), Box::new(stream)))
        }
        #[allow(unreachable_patterns)]
        _ => Err(format!(
            "当前平台不支持该 IPC 端点类型: {}",
            endpoint.display()
        )),
    }
}

/// Reads a single `\n`-terminated line up to `MAX_IPC_LINE_BYTES` from any `BufRead`.
pub fn read_bounded_line<R: BufRead>(reader: &mut R) -> Result<Option<String>, String> {
    let mut out = Vec::new();
    let mut total = 0usize;
    loop {
        let available = reader
            .fill_buf()
            .map_err(|e| format!("读取输入流失败: {e}"))?;
        if available.is_empty() {
            if out.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            total += pos;
            if total > MAX_IPC_LINE_BYTES {
                return Err("输入帧超过 4 MiB 上限".to_string());
            }
            out.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        let len = available.len();
        total += len;
        if total > MAX_IPC_LINE_BYTES {
            return Err("输入帧超过 4 MiB 上限".to_string());
        }
        out.extend_from_slice(available);
        reader.consume(len);
    }
    let s = String::from_utf8(out).map_err(|e| format!("无效 UTF-8 帧: {e}"))?;
    Ok(Some(s.trim_end_matches('\r').to_string()))
}

/// Convenience helper for reading one bounded line from a raw `Read`.
pub fn read_bounded_line_from<R: Read>(reader: R) -> Result<Option<String>, String> {
    let mut buf = BufReader::new(reader);
    read_bounded_line(&mut buf)
}

#[cfg(target_os = "windows")]
mod windows_ipc {
    use super::*;
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const TOKEN_QUERY: Dword = 0x0008;
    const TOKEN_USER_CLASS: Dword = 1;
    const ERROR_INSUFFICIENT_BUFFER: Dword = 122;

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
        fn CloseHandle(h: Handle) -> Bool;
        fn GetLastError() -> Dword;
        fn LocalFree(hmem: *mut c_void) -> *mut c_void;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: Dword) -> Bool;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: Dword,
            token_handle: *mut Handle,
        ) -> Bool;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: Dword,
            token_information: *mut c_void,
            token_information_length: Dword,
            return_length: *mut Dword,
        ) -> Bool;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> Bool;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(super) fn current_user_sid() -> Result<String, String> {
        unsafe {
            let mut token: Handle = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(format!("OpenProcessToken failed: {}", GetLastError()));
            }
            let res = (|| {
                let mut needed: Dword = 0;
                let _ = GetTokenInformation(token, TOKEN_USER_CLASS, ptr::null_mut(), 0, &mut needed);
                let err = GetLastError();
                if err != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
                    return Err(format!("GetTokenInformation(size) failed: {err}"));
                }
                let mut buf = vec![0u8; needed as usize];
                if GetTokenInformation(
                    token,
                    TOKEN_USER_CLASS,
                    buf.as_mut_ptr().cast(),
                    needed,
                    &mut needed,
                ) == 0
                {
                    return Err(format!("GetTokenInformation failed: {}", GetLastError()));
                }
                let tu = &*(buf.as_ptr() as *const TokenUser);
                let mut wide_sid: *mut u16 = ptr::null_mut();
                if ConvertSidToStringSidW(tu.user.sid, &mut wide_sid) == 0 || wide_sid.is_null() {
                    return Err(format!("ConvertSidToStringSidW failed: {}", GetLastError()));
                }
                let mut len = 0usize;
                while *wide_sid.add(len) != 0 {
                    len += 1;
                }
                let sid = String::from_utf16_lossy(std::slice::from_raw_parts(wide_sid, len));
                let _ = LocalFree(wide_sid.cast());
                Ok(sid)
            })();
            let _ = CloseHandle(token);
            res
        }
    }

    const ERROR_PIPE_BUSY: i32 = 231;

    pub(super) fn open_pipe(name: &str, timeout: Duration) -> Result<File, String> {
        let wide_name = to_wide_null(name);
        let wait_ms = timeout.as_millis().clamp(50, 5000) as Dword;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match OpenOptions::new().read(true).write(true).open(name) {
                Ok(f) => return Ok(f),
                Err(err) => {
                    // Fail fast when the pipe does not exist (Billow desktop is not running)
                    // or access is denied; only retry when the pipe exists and is busy.
                    let is_busy = err.raw_os_error() == Some(ERROR_PIPE_BUSY);
                    if !is_busy || std::time::Instant::now() >= deadline {
                        return Err(format!("无法打开命名管道 {name}: {err}"));
                    }
                    unsafe {
                        let _ = WaitNamedPipeW(wide_name.as_ptr(), wait_ms.min(200));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }
}

#[cfg(unix)]
mod unix_ipc {
    use super::*;
    use std::os::unix::net::UnixStream;

    pub(super) fn current_euid() -> u32 {
        unsafe { libc::geteuid() }
    }

    pub(super) fn open_socket(
        path: &std::path::Path,
        timeout: Duration,
        allow_long_read: bool,
    ) -> Result<UnixStream, String> {
        let stream = UnixStream::connect(path)
            .map_err(|e| format!("无法连接本地 Socket ({}): {e}", path.display()))?;
        let _ = stream.set_write_timeout(Some(timeout));
        if allow_long_read {
            let _ = stream.set_read_timeout(None);
        } else {
            let _ = stream.set_read_timeout(Some(timeout));
        }
        Ok(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_pipe_name_matches_desktop_convention() {
        assert_eq!(
            format_windows_pipe_name("rust", "S-1-5-21-1-2-3-1001"),
            r"\\.\pipe\billow-control-rust-S-1-5-21-1-2-3-1001"
        );
        assert_eq!(
            format_windows_pipe_name("mihomo", "S-1-5-21-1-2-3-1001"),
            r"\\.\pipe\billow-control-mihomo-S-1-5-21-1-2-3-1001"
        );
    }

    #[test]
    fn candidate_endpoints_respect_override_and_edition_order() {
        let eps = candidate_endpoints(Some(r"\\.\pipe\billow-custom"), None).unwrap();
        assert_eq!(
            eps,
            vec![IpcEndpoint::WindowsPipe {
                name: r"\\.\pipe\billow-custom".to_string()
            }]
        );

        let default_eps = candidate_endpoints(None, Some("mihomo")).unwrap();
        assert!(!default_eps.is_empty());
        assert!(default_eps[0].display().contains("mihomo"));
    }

    #[test]
    fn parse_rpc_response_extracts_result_or_error() {
        let ok = parse_rpc_response(r#"{"jsonrpc":"2.0","id":1,"result":{"mode":"rule"}}"#).unwrap();
        assert_eq!(ok["mode"], "rule");

        let err = parse_rpc_response(
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"denied"}}"#,
        )
        .unwrap_err();
        assert_eq!(err, "denied");
    }

    #[cfg(unix)]
    #[test]
    fn live_unix_socket_roundtrip_works() {
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("billow-test.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let line = read_bounded_line(&mut reader).unwrap().unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let resp = json!({
                "jsonrpc": "2.0",
                "id": req["id"],
                "result": { "method": req["method"], "ok": true }
            });
            writeln!(conn, "{resp}").unwrap();
        });

        let client = LiveIpcClient::new(Some(sock.display().to_string()), None);
        let res = client.call_rpc("billow.ping", json!({})).unwrap();
        assert_eq!(res["method"], "billow.ping");
        assert_eq!(res["ok"], true);
        handle.join().unwrap();
    }
}
