//! `billow-cli`: Cross-platform CLI for Billow session proxy (`run`), transparent command
//! hosting (`shim`), quick control (`status`/`mode`/`profile`/`inbound`/`group`), and
//! MCP JSON-RPC 2.0 stdio bridge (`mcp`) over current-user-only local IPC (R1, R6, R11).

pub mod cli;
pub mod control;
pub mod ipc;
pub mod mcp;
pub mod process;
pub mod run;
pub mod shim;

use std::io::{BufRead, Write};

use cli::{Command, ParsedCli, detect_shim_invocation, help_text, parse_args};
use ipc::{IpcClient, LiveIpcClient};
use run::{RunOrigin, execute_run};
use shim::{ShimEnv, dispatch_shim_invocation, execute_shim};

pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Dispatches a parsed CLI command against any `IpcClient` and `ShimEnv` (returns process exit code).
pub fn dispatch_parsed<C: IpcClient, R: BufRead, WOut: Write, WErr: Write>(
    parsed: &ParsedCli,
    ipc: &C,
    shim_env: Option<&ShimEnv>,
    stdin: R,
    out: &mut WOut,
    err: &mut WErr,
) -> Result<i32, String> {
    match &parsed.command {
        Command::Help => {
            write!(out, "{}", help_text()).map_err(|e| format!("输出失败: {e}"))?;
            Ok(0)
        }
        Command::Version => {
            writeln!(out, "billow-cli {CLI_VERSION}").map_err(|e| format!("输出失败: {e}"))?;
            Ok(0)
        }
        Command::Run(args) => execute_run(ipc, args, RunOrigin::Cli, None, out, err),
        Command::Shim(cmd) => {
            if let Some(env) = shim_env {
                execute_shim(ipc, env, cmd, out)
            } else {
                let env = ShimEnv::from_system(parsed.global.edition.as_deref())?;
                execute_shim(ipc, &env, cmd, out)
            }
        }
        Command::Status { json } => {
            control::cmd_status(ipc, *json, out)?;
            Ok(0)
        }
        Command::Mode { mode, json } => {
            control::cmd_mode(ipc, mode.as_deref(), *json, out)?;
            Ok(0)
        }
        Command::Profile(cmd) => {
            control::cmd_profile(ipc, cmd, out)?;
            Ok(0)
        }
        Command::Inbound(cmd) => {
            control::cmd_inbound(ipc, cmd, out)?;
            Ok(0)
        }
        Command::Group(cmd) => {
            control::cmd_group(ipc, cmd, out)?;
            Ok(0)
        }
        Command::Mcp => {
            mcp::run_mcp_bridge(ipc, stdin, out, err)?;
            Ok(0)
        }
    }
}

/// Top-level entry point handling both shim self-invocation and normal `billow` CLI invocation.
pub fn run_from_os_args<R: BufRead, WOut: Write, WErr: Write>(
    os_args: &[String],
    stdin: R,
    out: &mut WOut,
    err: &mut WErr,
) -> i32 {
    let argv0 = os_args.first().map(String::as_str).unwrap_or("billow");
    let rest = if os_args.len() > 1 {
        &os_args[1..]
    } else {
        &[]
    };

    if let Some(shim_name) = detect_shim_invocation(argv0) {
        let ipc = LiveIpcClient::new(None, None);
        let env = match ShimEnv::from_system(None) {
            Ok(e) => e,
            Err(msg) => {
                let _ = writeln!(err, "error: {msg}");
                return 1;
            }
        };
        return match dispatch_shim_invocation(&ipc, &env, &shim_name, rest, out, err) {
            Ok(code) => code,
            Err(msg) => {
                let _ = writeln!(err, "error: {msg}");
                1
            }
        };
    }

    let parsed = match parse_args(rest) {
        Ok(p) => p,
        Err(parse_err) => {
            let _ = writeln!(err, "error: {parse_err}");
            return 2;
        }
    };

    let ipc = LiveIpcClient::new(
        parsed.global.ipc_endpoint.clone(),
        parsed.global.edition.clone(),
    );
    match dispatch_parsed(&parsed, &ipc, None, stdin, out, err) {
        Ok(code) => code,
        Err(msg) => {
            let _ = writeln!(err, "error: {msg}");
            1
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod windows_ipc_integration_tests {
    use super::*;
    use serde_json::{Value, json};
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::{BufReader, Read};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const PIPE_ACCESS_DUPLEX: Dword = 0x0000_0003;
    const PIPE_TYPE_BYTE: Dword = 0x0000_0000;
    const PIPE_READMODE_BYTE: Dword = 0x0000_0000;
    const PIPE_WAIT: Dword = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: Dword = 0x0000_0008;
    const ERROR_PIPE_CONNECTED: Dword = 535;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: Dword,
            pipe_mode: Dword,
            max_instances: Dword,
            out_buf: Dword,
            in_buf: Dword,
            timeout: Dword,
            sa: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(pipe: Handle, overlapped: *mut c_void) -> Bool;
        fn GetLastError() -> Dword;
    }

    fn create_test_pipe(name: &str) -> Handle {
        let wide: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let h = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                4,
                65536,
                65536,
                5000,
                ptr::null_mut(),
            )
        };
        assert!(h != INVALID_HANDLE_VALUE && !h.is_null());
        h
    }

    #[test]
    fn windows_named_pipe_end_to_end_status_and_mcp_bridge() {
        let nonce = process::now_unix_ms();
        let pipe_name = format!(r"\\.\pipe\billow-cli-e2e-{}-{nonce}", std::process::id());
        let pipe_h = create_test_pipe(&pipe_name);
        let pipe_addr = pipe_h as usize;

        let server = std::thread::spawn(move || {
            let h = pipe_addr as Handle;
            let connected = unsafe {
                ConnectNamedPipe(h, ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED
            };
            assert!(connected);
            let mut file = unsafe { File::from_raw_handle(h as RawHandle) };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = match file.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
                    let line = std::str::from_utf8(&line_bytes).unwrap().trim();
                    if line.is_empty() {
                        continue;
                    }
                    let req: Value = serde_json::from_str(line).unwrap();
                    let method = req["method"].as_str().unwrap_or("");
                    if !req.as_object().unwrap().contains_key("id")
                        || method.starts_with("notifications/")
                    {
                        continue;
                    }
                    let result = match method {
                        "initialize" => json!({ "protocolVersion": "2025-03-26" }),
                        "tools/list" => json!({ "tools": [{ "name": "billow_status" }] }),
                        _ => json!({ "ok": true }),
                    };
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": result,
                    });
                    writeln!(file, "{resp}").unwrap();
                    file.flush().unwrap();
                }
            }
        });

        let stdin_data = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n"
        );
        let mut out = Vec::new();
        let mut err = Vec::new();
        let args = vec![
            "billow.com".to_string(),
            "--ipc".to_string(),
            pipe_name.clone(),
            "mcp".to_string(),
        ];
        let code = run_from_os_args(
            &args,
            BufReader::new(stdin_data.as_bytes()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, 0, "stderr: {}", String::from_utf8_lossy(&err));
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(lines[1]["result"]["tools"][0]["name"], "billow_status");

        server.join().unwrap();
    }
}
