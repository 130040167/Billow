//! `billow run` session proxy runner (R6).
//!
//! - `--dry-run`: prints execution plan without spawning or registering; hides target command
//!   arguments by default unless `--show-args` is also passed.
//! - TUN + Billow Rust mode: registers a kernel session via `billow.session.register`
//!   (binding a Windows `KILL_ON_JOB_CLOSE` Job Object when `--strict` is set) so the child
//!   and its descendants route transparently even if they ignore proxy environment variables.
//! - Non-TUN / Mihomo fallback: allocates/reuses a controlled local proxy inbound via
//!   `billow.session.register` and injects `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY`.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::cli::RunArgs;
use crate::control::write_json;
use crate::ipc::IpcClient;
use crate::process::{
    ChildWaitJob, SuspendedChild, now_unix_ms, process_creation_time, resolve_command,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOrigin {
    Cli,
    Shim,
}

impl RunOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Shim => "shim",
        }
    }
}

pub fn validate_run_args(opts: &RunArgs) -> Result<(), String> {
    if opts.command.trim().is_empty() {
        return Err("缺少目标命令 `<COMMAND>`".to_string());
    }
    if opts.detach && opts.wait_children {
        return Err("`--detach` 与 `--wait-children` 不能同时使用".to_string());
    }
    if opts.strict
        && opts
            .target
            .as_deref()
            .map(str::trim)
            .is_some_and(|t| t.eq_ignore_ascii_case("DIRECT"))
    {
        return Err("严格模式（--strict）禁止绑定至 DIRECT 出站目标".to_string());
    }
    Ok(())
}

/// Executes `billow run` (or a managed shim invocation) and returns the process exit code.
pub fn execute_run<C: IpcClient, WOut: Write, WErr: Write>(
    ipc: &C,
    opts: &RunArgs,
    origin: RunOrigin,
    skip_dir: Option<&Path>,
    out: &mut WOut,
    err: &mut WErr,
) -> Result<i32, String> {
    validate_run_args(opts)?;

    if opts.dry_run {
        run_dry_run(ipc, opts, origin, skip_dir, out)?;
        return Ok(0);
    }

    let resolved_cmd = resolve_command(&opts.command, skip_dir)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| opts.command.clone());

    let session_id = format!("{}-{}-{}", origin.as_str(), std::process::id(), now_unix_ms());

    // Common case (`inherit_children && !detach`): register THIS `billow` process as `root_pid`
    // BEFORE spawning `<COMMAND>` so there is zero race window before the child's first packet,
    // and on Windows `--strict` the service Job Object is inherited automatically by the child.
    if opts.inherit_children && !opts.detach {
        let reg_params = build_session_register_params(
            &session_id,
            std::process::id(),
            process_creation_time(std::process::id()),
            origin,
            opts,
        );
        let reg_resp = ipc.call_rpc("billow.session.register", reg_params)?;
        let _guard = SessionGuard {
            ipc,
            session_id: session_id.clone(),
            active: true,
        };
        return spawn_and_wait(&resolved_cmd, opts, &reg_resp, err);
    }

    // Special case (`--no-children` or `--detach`): probe desktop status first to determine
    // whether we are in `tun_session` (register the child's exact PID) or `env_fallback`
    // (register before spawning to obtain proxy URLs for environment variable injection).
    let status = ipc.call_rpc("billow.status", json!({}))?;
    let is_rust_tun = is_status_rust_tun(&status);

    if !is_rust_tun {
        let reg_params = build_session_register_params(
            &session_id,
            std::process::id(),
            process_creation_time(std::process::id()),
            origin,
            opts,
        );
        let reg_resp = ipc.call_rpc("billow.session.register", reg_params)?;
        if opts.detach {
            let pid = spawn_detached(&resolved_cmd, opts, &reg_resp, err)?;
            if opts.verbose && !opts.quiet {
                let _ = writeln!(
                    err,
                    "[billow] detached pid={pid} session={session_id} mode=env_fallback"
                );
            }
            return Ok(0);
        }
        let _guard = SessionGuard {
            ipc,
            session_id: session_id.clone(),
            active: true,
        };
        return spawn_and_wait(&resolved_cmd, opts, &reg_resp, err);
    }

    // Rust + TUN with `--no-children` or `--detach`: spawn the child suspended / behind a
    // pre-exec barrier so `billow.session.register` (including Windows `KILL_ON_JOB_CLOSE` Job
    // binding and conflicting persistent rule checks) completes BEFORE the target executes any
    // instruction. If registration fails, abort/terminate immediately with zero leak window.
    let mut cmd = build_base_command(&resolved_cmd, opts)?;
    if opts.detach {
        cmd.stdin(Stdio::null());
    }
    let pending = SuspendedChild::spawn(cmd, opts.wait_children && !opts.detach)
        .map_err(|e| format!("无法启动命令「{}」: {e}", opts.command))?;
    let child_pid = pending.pid();
    let child_ct = pending.creation_time();

    let reg_params = build_session_register_params(&session_id, child_pid, child_ct, origin, opts);
    let reg_resp = match ipc.call_rpc("billow.session.register", reg_params) {
        Ok(resp) => resp,
        Err(reg_err) => {
            pending.abort();
            return Err(reg_err);
        }
    };

    let (mut child, wait_job) = match pending.resume() {
        Ok(pair) => pair,
        Err(resume_err) => {
            let _ = ipc.call_rpc(
                "billow.session.unregister",
                json!({ "session_id": session_id }),
            );
            return Err(format!("无法启动挂起的命令「{}」: {resume_err}", opts.command));
        }
    };

    if opts.verbose && !opts.quiet {
        let mode = reg_resp
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("tun_session");
        let job_bound = reg_resp
            .get("job_bound")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let _ = writeln!(
            err,
            "[billow] session={session_id} mode={mode} pid={child_pid} job_bound={job_bound}"
        );
    }

    if opts.detach {
        return Ok(0);
    }

    let _guard = SessionGuard {
        ipc,
        session_id: session_id.clone(),
        active: true,
    };
    let exit_status = child
        .wait()
        .map_err(|e| format!("等待子进程退出失败: {e}"))?;
    if opts.wait_children {
        wait_job.wait_until_empty();
    }
    Ok(exit_code_from_status(exit_status))
}

fn run_dry_run<C: IpcClient, W: Write>(
    ipc: &C,
    opts: &RunArgs,
    origin: RunOrigin,
    skip_dir: Option<&Path>,
    out: &mut W,
) -> Result<(), String> {
    let status = ipc.call_rpc("billow.status", json!({})).ok();
    let channel_mode = match status.as_ref() {
        Some(s) if is_status_rust_tun(s) => "tun_session",
        Some(_) => "env_fallback",
        None => "offline",
    };
    let resolved_cmd = resolve_command(&opts.command, skip_dir)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| opts.command.clone());

    let mut payload = json!({
        "dryRun": true,
        "origin": origin.as_str(),
        "channelMode": channel_mode,
        "command": opts.command,
        "resolvedCommand": resolved_cmd,
        "argsCount": opts.args.len(),
        "argsHidden": !opts.show_args,
        "target": opts.target,
        "strict": opts.strict,
        "failClosed": opts.strict,
        "inheritChildren": opts.inherit_children,
        "detach": opts.detach,
        "waitChildren": opts.wait_children,
        "allowQuic": opts.allow_quic,
        "bypassTailscale": opts.bypass_tailscale,
        "bypassLan": opts.bypass_lan,
        "cwd": opts.cwd,
    });
    if opts.show_args {
        payload["args"] = json!(opts.args);
    } else {
        payload["args"] = Value::Null;
    }

    if opts.json {
        return write_json(out, &payload);
    }

    writeln!(out, "Dry run (command NOT executed):").map_err(io_err)?;
    writeln!(out, "  Channel:          {channel_mode}").map_err(io_err)?;
    writeln!(out, "  Command:          {}", opts.command).map_err(io_err)?;
    if resolved_cmd != opts.command {
        writeln!(out, "  Resolved Binary:  {resolved_cmd}").map_err(io_err)?;
    }
    if opts.show_args {
        writeln!(out, "  Args ({}):        {:?}", opts.args.len(), opts.args).map_err(io_err)?;
    } else if opts.args.is_empty() {
        writeln!(out, "  Args:             (none)").map_err(io_err)?;
    } else {
        writeln!(
            out,
            "  Args:             <{} arg(s) hidden; pass --show-args to display>",
            opts.args.len()
        )
        .map_err(io_err)?;
    }
    writeln!(
        out,
        "  Target:           {}",
        opts.target.as_deref().unwrap_or("(default routing)")
    )
    .map_err(io_err)?;
    writeln!(
        out,
        "  Strict/FailClose: {}",
        if opts.strict { "yes" } else { "no" }
    )
    .map_err(io_err)?;
    writeln!(
        out,
        "  Inherit Children: {}",
        if opts.inherit_children { "yes" } else { "no" }
    )
    .map_err(io_err)?;
    if let Some(ref cwd) = opts.cwd {
        writeln!(out, "  Working Dir:      {cwd}").map_err(io_err)?;
    }
    writeln!(
        out,
        "  Flags:            allow_quic={} bypass_tailscale={} bypass_lan={} detach={} wait_children={}",
        opts.allow_quic, opts.bypass_tailscale, opts.bypass_lan, opts.detach, opts.wait_children
    )
    .map_err(io_err)?;
    Ok(())
}

fn build_session_register_params(
    session_id: &str,
    root_pid: u32,
    root_creation_time: u64,
    origin: RunOrigin,
    opts: &RunArgs,
) -> Value {
    json!({
        "session_id": session_id,
        "root_pid": root_pid,
        "root_creation_time": root_creation_time,
        "origin": origin.as_str(),
        "target": opts.target,
        "strict": opts.strict,
        "fail_closed": opts.strict,
        "allow_quic": opts.allow_quic,
        "inherit_children": opts.inherit_children,
        "bypass_tailscale": opts.bypass_tailscale,
        "bypass_lan": opts.bypass_lan,
    })
}

fn is_status_rust_tun(status: &Value) -> bool {
    let connected = status
        .get("connected")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kernel_running = status
        .get("kernelRunning")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let tun = status.get("tun").and_then(Value::as_bool).unwrap_or(false);
    let engine = status
        .get("runningEngine")
        .or_else(|| status.get("engine"))
        .and_then(Value::as_str)
        .unwrap_or("");
    connected && kernel_running && tun && engine.eq_ignore_ascii_case("rust")
}

fn build_base_command(resolved_cmd: &str, opts: &RunArgs) -> Result<Command, String> {
    let mut cmd = Command::new(resolved_cmd);
    cmd.args(&opts.args);
    if let Some(ref cwd) = opts.cwd {
        let cwd_path = Path::new(cwd);
        if !cwd_path.is_dir() {
            return Err(format!("工作目录不存在或不是目录：{cwd}"));
        }
        cmd.current_dir(cwd_path);
    }
    Ok(cmd)
}

/// Computes `NO_PROXY` list for `env_fallback` mode.
pub fn build_no_proxy_value(
    bypass_lan: bool,
    bypass_tailscale: bool,
    strict: bool,
    existing: Option<&str>,
) -> String {
    let mut entries: Vec<String> = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    if bypass_lan {
        for item in [
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "169.254.0.0/16",
            ".local",
        ] {
            entries.push(item.to_string());
        }
    }
    if bypass_tailscale {
        for item in ["100.64.0.0/10", "fd7a:115c:a1e0::/48", ".ts.net"] {
            entries.push(item.to_string());
        }
    }
    // In non-strict mode preserve caller's existing NO_PROXY entries; in strict mode ignore
    // pre-existing ambient NO_PROXY (e.g. `*`) that would bypass proxy enforcement.
    if !strict {
        if let Some(prev) = existing {
            for part in prev.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if !entries.iter().any(|e| e.eq_ignore_ascii_case(part)) {
                    entries.push(part.to_string());
                }
            }
        }
    }
    entries.join(",")
}

fn apply_env_fallback<WErr: Write>(
    cmd: &mut Command,
    opts: &RunArgs,
    reg_resp: &Value,
    err: &mut WErr,
) {
    let mode = reg_resp
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("tun_session");
    if mode != "env_fallback" {
        return;
    }
    if let Some(warn) = reg_resp
        .get("strict_warning")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        if !opts.quiet {
            let _ = writeln!(err, "[billow] warning: {warn}");
        }
    }
    if let Some(proxy_url) = reg_resp.get("proxy_url").and_then(Value::as_str) {
        cmd.env("http_proxy", proxy_url)
            .env("HTTP_PROXY", proxy_url)
            .env("https_proxy", proxy_url)
            .env("HTTPS_PROXY", proxy_url);
    }
    if let Some(socks_url) = reg_resp.get("socks_url").and_then(Value::as_str) {
        cmd.env("all_proxy", socks_url)
            .env("ALL_PROXY", socks_url);
    }
    let existing = std::env::var("NO_PROXY")
        .ok()
        .or_else(|| std::env::var("no_proxy").ok());
    let no_proxy = build_no_proxy_value(
        opts.bypass_lan,
        opts.bypass_tailscale,
        opts.strict,
        existing.as_deref(),
    );
    cmd.env("no_proxy", &no_proxy).env("NO_PROXY", &no_proxy);
}

fn spawn_and_wait<WErr: Write>(
    resolved_cmd: &str,
    opts: &RunArgs,
    reg_resp: &Value,
    err: &mut WErr,
) -> Result<i32, String> {
    let mut cmd = build_base_command(resolved_cmd, opts)?;
    apply_env_fallback(&mut cmd, opts, reg_resp, err);

    if opts.verbose && !opts.quiet {
        let mode = reg_resp
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("tun_session");
        let sid = reg_resp
            .get("session_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let job_bound = reg_resp
            .get("job_bound")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let _ = writeln!(
            err,
            "[billow] session={sid} mode={mode} job_bound={job_bound} target={}",
            opts.target.as_deref().unwrap_or("default")
        );
    }

    let (mut child, wait_job) = if opts.wait_children && cfg!(target_os = "windows") {
        let pending = SuspendedChild::spawn(cmd, true)
            .map_err(|e| format!("无法启动命令「{}」: {e}", opts.command))?;
        pending
            .resume()
            .map_err(|e| format!("无法恢复启动命令「{}」: {e}", opts.command))?
    } else {
        let wait_job = ChildWaitJob::create(opts.wait_children);
        wait_job.configure_command(&mut cmd);
        let child = cmd
            .spawn()
            .map_err(|e| format!("无法启动命令「{}」: {e}", opts.command))?;
        if opts.wait_children {
            wait_job.assign_pid(child.id());
        }
        (child, wait_job)
    };
    let status = child
        .wait()
        .map_err(|e| format!("等待子进程退出失败: {e}"))?;
    if opts.wait_children {
        wait_job.wait_until_empty();
    }
    Ok(exit_code_from_status(status))
}

fn spawn_detached<WErr: Write>(
    resolved_cmd: &str,
    opts: &RunArgs,
    reg_resp: &Value,
    err: &mut WErr,
) -> Result<u32, String> {
    let mut cmd = build_base_command(resolved_cmd, opts)?;
    apply_env_fallback(&mut cmd, opts, reg_resp, err);
    cmd.stdin(Stdio::null());
    let child = cmd
        .spawn()
        .map_err(|e| format!("无法后台启动命令「{}」: {e}", opts.command))?;
    Ok(child.id())
}

fn exit_code_from_status(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    1
}

struct SessionGuard<'a, C: IpcClient> {
    ipc: &'a C,
    session_id: String,
    active: bool,
}

impl<C: IpcClient> Drop for SessionGuard<'_, C> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.ipc.call_rpc(
                "billow.session.unregister",
                json!({ "session_id": self.session_id }),
            );
        }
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

    struct RecordingIpc {
        calls: RefCell<Vec<(String, Value)>>,
        status_resp: Value,
        register_resp: Value,
    }

    impl IpcClient for RecordingIpc {
        fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.borrow_mut().push((method.to_string(), params));
            match method {
                "billow.status" => Ok(self.status_resp.clone()),
                "billow.session.register" => Ok(self.register_resp.clone()),
                "billow.session.unregister" => Ok(json!({ "ok": true })),
                other => Err(format!("unexpected {other}")),
            }
        }

        fn open_stream(&self, _timeout: Duration) -> Result<IpcStream, String> {
            Err("unused".to_string())
        }
    }

    #[test]
    fn dry_run_redacts_target_args_by_default_and_reveals_with_show_args() {
        let ipc = RecordingIpc {
            calls: RefCell::new(Vec::new()),
            status_resp: json!({
                "connected": true,
                "kernelRunning": true,
                "runningEngine": "rust",
                "tun": true,
            }),
            register_resp: json!({}),
        };
        let secret = "sk-super-secret-api-key-99999";
        let mut opts = RunArgs {
            target: Some("US-AI".to_string()),
            strict: true,
            dry_run: true,
            show_args: false,
            command: "curl".to_string(),
            args: vec!["-H".to_string(), format!("Authorization: Bearer {secret}")],
            ..Default::default()
        };

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out, &mut err).unwrap();
        assert_eq!(code, 0);
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains(secret),
            "dry-run without --show-args MUST NOT leak target arguments: {text}"
        );
        assert!(text.contains("hidden"));
        assert!(text.contains("tun_session"));
        // Verify no session registration occurred during dry-run.
        assert!(
            ipc.calls
                .borrow()
                .iter()
                .all(|(m, _)| m != "billow.session.register")
        );

        // JSON dry-run without --show-args must also omit args.
        opts.json = true;
        let mut out_json = Vec::new();
        execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out_json, &mut err).unwrap();
        let json_str = String::from_utf8(out_json).unwrap();
        assert!(!json_str.contains(secret));
        let parsed: Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["argsHidden"], true);
        assert_eq!(parsed["argsCount"], 2);
        assert!(parsed["args"].is_null());

        // With --show-args, args are explicitly shown.
        opts.show_args = true;
        let mut out_shown = Vec::new();
        execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out_shown, &mut err).unwrap();
        let shown_str = String::from_utf8(out_shown).unwrap();
        assert!(shown_str.contains(secret));
    }

    #[test]
    fn strict_direct_target_is_rejected_before_ipc() {
        let ipc = RecordingIpc {
            calls: RefCell::new(Vec::new()),
            status_resp: json!({}),
            register_resp: json!({}),
        };
        let opts = RunArgs {
            target: Some("DIRECT".to_string()),
            strict: true,
            command: "echo".to_string(),
            args: vec!["hi".to_string()],
            ..Default::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let res = execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out, &mut err);
        assert!(res.is_err());
        assert!(ipc.calls.borrow().is_empty());
    }

    #[test]
    fn env_fallback_registers_injects_proxy_env_and_unregisters_on_exit() {
        let ipc = RecordingIpc {
            calls: RefCell::new(Vec::new()),
            status_resp: json!({ "connected": true, "kernelRunning": true, "runningEngine": "mihomo", "tun": false }),
            register_resp: json!({
                "mode": "env_fallback",
                "session_id": "cli-test-1",
                "proxy_url": "http://127.0.0.1:18990",
                "socks_url": "socks5h://127.0.0.1:18990",
                "strict_warning": "fallback warning"
            }),
        };

        #[cfg(target_os = "windows")]
        let (cmd, args) = (
            "cmd".to_string(),
            vec![
                "/C".to_string(),
                "if \"%HTTP_PROXY%\"==\"http://127.0.0.1:18990\" (exit /b 0) else (exit /b 42)"
                    .to_string(),
            ],
        );
        #[cfg(not(target_os = "windows"))]
        let (cmd, args) = (
            "sh".to_string(),
            vec![
                "-c".to_string(),
                "[ \"$HTTP_PROXY\" = \"http://127.0.0.1:18990\" ] && [ \"$ALL_PROXY\" = \"socks5h://127.0.0.1:18990\" ]"
                    .to_string(),
            ],
        );

        let opts = RunArgs {
            target: Some("JP-Group".to_string()),
            strict: true,
            bypass_lan: true,
            command: cmd,
            args,
            ..Default::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out, &mut err).unwrap();
        assert_eq!(code, 0);
        let stderr_text = String::from_utf8(err).unwrap();
        assert!(stderr_text.contains("fallback warning"));

        let calls = ipc.calls.borrow();
        assert_eq!(calls[0].0, "billow.session.register");
        assert_eq!(calls[0].1["strict"], true);
        assert_eq!(calls[0].1["fail_closed"], true);
        assert_eq!(calls[0].1["target"], "JP-Group");
        assert_eq!(calls[1].0, "billow.session.unregister");
    }

    #[test]
    fn tun_session_does_not_inject_proxy_env_and_no_children_binds_child_pid() {
        let ipc = RecordingIpc {
            calls: RefCell::new(Vec::new()),
            status_resp: json!({
                "connected": true,
                "kernelRunning": true,
                "runningEngine": "rust",
                "tun": true,
            }),
            register_resp: json!({
                "mode": "tun_session",
                "session_id": "cli-tun-1",
                "job_bound": true,
            }),
        };

        #[cfg(target_os = "windows")]
        let (cmd, args) = ("cmd".to_string(), vec!["/C".to_string(), "exit /b 0".to_string()]);
        #[cfg(not(target_os = "windows"))]
        let (cmd, args) = ("sh".to_string(), vec!["-c".to_string(), "exit 0".to_string()]);

        let opts = RunArgs {
            target: Some("US-AI".to_string()),
            strict: true,
            inherit_children: false,
            allow_quic: true,
            bypass_tailscale: true,
            command: cmd,
            args,
            ..Default::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out, &mut err).unwrap();
        assert_eq!(code, 0);

        let calls = ipc.calls.borrow();
        assert_eq!(calls[0].0, "billow.status");
        assert_eq!(calls[1].0, "billow.session.register");
        assert_eq!(calls[1].1["inherit_children"], false);
        assert_eq!(calls[1].1["allow_quic"], true);
        assert_eq!(calls[1].1["bypass_tailscale"], true);
        assert_ne!(
            calls[1].1["root_pid"].as_u64().unwrap(),
            std::process::id() as u64,
            "--no-children in TUN mode must bind the spawned child PID"
        );
        assert_eq!(calls[2].0, "billow.session.unregister");
    }

    #[test]
    fn no_proxy_builder_ignores_ambient_wildcards_in_strict_mode() {
        let strict_val = build_no_proxy_value(false, false, true, Some("*,corp.internal"));
        assert!(!strict_val.contains('*'));
        assert!(!strict_val.contains("corp.internal"));
        assert!(strict_val.contains("127.0.0.1"));

        let normal_val = build_no_proxy_value(true, true, false, Some("corp.internal"));
        assert!(normal_val.contains("192.168.0.0/16"));
        assert!(normal_val.contains("100.64.0.0/10"));
        assert!(normal_val.contains("corp.internal"));
    }

    struct CallbackRegisterIpc<F> {
        status_resp: Value,
        on_register: F,
        calls: RefCell<Vec<String>>,
    }

    impl<F: Fn(&Value) -> Result<Value, String>> IpcClient for CallbackRegisterIpc<F> {
        fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.borrow_mut().push(method.to_string());
            match method {
                "billow.status" => Ok(self.status_resp.clone()),
                "billow.session.register" => (self.on_register)(&params),
                "billow.session.unregister" => Ok(json!({ "ok": true })),
                other => Err(format!("unexpected {other}")),
            }
        }

        fn open_stream(&self, _timeout: Duration) -> Result<IpcStream, String> {
            Err("unused".to_string())
        }
    }

    #[test]
    fn rust_tun_strict_no_children_and_detach_never_execute_target_on_register_rejection() {
        let tmp = tempfile::tempdir().unwrap();
        let status_resp = json!({
            "connected": true,
            "kernelRunning": true,
            "runningEngine": "rust",
            "tun": true,
        });

        for (label, inherit_children, detach) in [
            ("no-children", false, false),
            ("detach", true, true),
            ("no-children+detach", false, true),
        ] {
            let marker = tmp.path().join(format!("leaked-{label}.txt"));
            #[cfg(target_os = "windows")]
            let (cmd, args) = {
                let script = tmp.path().join(format!("leak-{label}.cmd"));
                std::fs::write(
                    &script,
                    format!("@echo off\r\necho leaked > \"{}\"\r\n", marker.display()),
                )
                .unwrap();
                (
                    "cmd".to_string(),
                    vec!["/C".to_string(), script.to_string_lossy().into_owned()],
                )
            };
            #[cfg(not(target_os = "windows"))]
            let (cmd, args) = (
                "sh".to_string(),
                vec![
                    "-c".to_string(),
                    format!("echo leaked > \"{}\"", marker.display()),
                ],
            );

            let ipc = CallbackRegisterIpc {
                status_resp: status_resp.clone(),
                on_register: |_: &Value| {
                    std::thread::sleep(Duration::from_millis(80));
                    Err("存在冲突的持久化应用规则，严格模式已拒绝启动".to_string())
                },
                calls: RefCell::new(Vec::new()),
            };

            let opts = RunArgs {
                target: Some("US-AI".to_string()),
                strict: true,
                inherit_children,
                detach,
                command: cmd,
                args,
                ..Default::default()
            };
            let mut out = Vec::new();
            let mut err = Vec::new();
            let res = execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out, &mut err);
            assert!(res.is_err(), "{label}: register rejection must fail execute_run");
            std::thread::sleep(Duration::from_millis(50));
            assert!(
                !marker.exists(),
                "{label}: target process MUST NOT execute any instruction when register rejects"
            );
        }
    }

    #[test]
    fn rust_tun_no_children_holds_child_paused_until_session_registered() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("after-register.txt");
        let marker_for_cb = marker.clone();

        #[cfg(target_os = "windows")]
        let (cmd, args) = {
            let script = tmp.path().join("after-register.cmd");
            std::fs::write(
                &script,
                format!("@echo off\r\necho ok > \"{}\"\r\n", marker.display()),
            )
            .unwrap();
            (
                "cmd".to_string(),
                vec!["/C".to_string(), script.to_string_lossy().into_owned()],
            )
        };
        #[cfg(not(target_os = "windows"))]
        let (cmd, args) = (
            "sh".to_string(),
            vec![
                "-c".to_string(),
                format!("echo ok > \"{}\"", marker.display()),
            ],
        );

        let saw_marker_during_register = std::cell::Cell::new(false);
        let ipc = CallbackRegisterIpc {
            status_resp: json!({
                "connected": true,
                "kernelRunning": true,
                "runningEngine": "rust",
                "tun": true,
            }),
            on_register: |params: &Value| {
                assert!(params["root_pid"].as_u64().unwrap_or(0) > 0);
                // Sleep while registration is in flight: suspended/barrier child must NOT run yet.
                std::thread::sleep(Duration::from_millis(120));
                if marker_for_cb.exists() {
                    saw_marker_during_register.set(true);
                }
                Ok(json!({
                    "mode": "tun_session",
                    "session_id": params["session_id"],
                    "job_bound": true,
                }))
            },
            calls: RefCell::new(Vec::new()),
        };

        let opts = RunArgs {
            target: Some("US-AI".to_string()),
            strict: true,
            inherit_children: false,
            command: cmd,
            args,
            ..Default::default()
        };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute_run(&ipc, &opts, RunOrigin::Cli, None, &mut out, &mut err).unwrap();
        assert_eq!(code, 0);
        assert!(
            !saw_marker_during_register.get(),
            "target process ran BEFORE billow.session.register completed"
        );
        assert!(
            marker.is_file(),
            "target process must run AFTER billow.session.register succeeds"
        );
        let calls = ipc.calls.borrow();
        assert_eq!(
            calls.as_slice(),
            &[
                "billow.status",
                "billow.session.register",
                "billow.session.unregister"
            ]
        );
    }
}
