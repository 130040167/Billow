//! Quick control subcommands: `status`, `mode`, `profile`, `inbound`, `group` (R6).

use std::io::Write;

use serde_json::{Value, json};

use crate::cli::{GroupCommand, InboundCommand, ProfileCommand};
use crate::ipc::IpcClient;

pub fn cmd_status<C: IpcClient, W: Write>(
    ipc: &C,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let val = ipc.call_rpc("billow.status", json!({}))?;
    if as_json {
        write_json(out, &val)?;
        return Ok(());
    }
    let connected = val.get("connected").and_then(Value::as_bool).unwrap_or(false);
    let kernel_running = val
        .get("kernelRunning")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let engine = val
        .get("runningEngine")
        .or_else(|| val.get("engine"))
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let mode = val.get("mode").and_then(Value::as_str).unwrap_or("rule");
    let tun = val.get("tun").and_then(Value::as_bool).unwrap_or(false);
    let sys_proxy = val
        .get("systemProxy")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let port = val.get("mixedPort").and_then(Value::as_u64);
    let lan_narrowed = val
        .get("lanGuardNarrowed")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    writeln!(
        out,
        "Connected:   {}",
        if connected { "yes" } else { "no" }
    )
    .map_err(io_err)?;
    writeln!(
        out,
        "Kernel:      {} ({})",
        engine,
        if kernel_running { "running" } else { "stopped" }
    )
    .map_err(io_err)?;
    writeln!(out, "Mode:        {mode}").map_err(io_err)?;
    writeln!(
        out,
        "Takeover:    TUN={}  SystemProxy={}",
        if tun { "on" } else { "off" },
        if sys_proxy { "on" } else { "off" }
    )
    .map_err(io_err)?;
    if let Some(p) = port {
        writeln!(out, "Mixed Port:  127.0.0.1:{p}").map_err(io_err)?;
    }
    if lan_narrowed {
        writeln!(out, "LAN Guard:   narrowed to 127.0.0.1").map_err(io_err)?;
    }
    Ok(())
}

pub fn cmd_mode<C: IpcClient, W: Write>(
    ipc: &C,
    mode: Option<&str>,
    as_json: bool,
    out: &mut W,
) -> Result<(), String> {
    let params = match mode {
        Some(m) => json!({ "mode": m }),
        None => json!({}),
    };
    let val = ipc.call_rpc("billow.mode", params)?;
    if as_json {
        write_json(out, &val)?;
        return Ok(());
    }
    let current = val.get("mode").and_then(Value::as_str).unwrap_or("unknown");
    writeln!(out, "{current}").map_err(io_err)
}

pub fn cmd_profile<C: IpcClient, W: Write>(
    ipc: &C,
    cmd: &ProfileCommand,
    out: &mut W,
) -> Result<(), String> {
    match cmd {
        ProfileCommand::List { json } => {
            let val = ipc.call_rpc("billow.profile.list", json!({}))?;
            if *json {
                write_json(out, &val)?;
                return Ok(());
            }
            let items = val
                .get("profiles")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if items.is_empty() {
                writeln!(out, "(no profiles)").map_err(io_err)?;
                return Ok(());
            }
            for p in items {
                let active = p.get("active").and_then(Value::as_bool).unwrap_or(false);
                let marker = if active { "*" } else { " " };
                let id = p.get("id").and_then(Value::as_str).unwrap_or("");
                let name = p.get("name").and_then(Value::as_str).unwrap_or("");
                let kind = p.get("kind").and_then(Value::as_str).unwrap_or("");
                writeln!(out, "{marker} {name}\t[{kind}]\t({id})").map_err(io_err)?;
            }
            Ok(())
        }
        ProfileCommand::Use { target, json } => {
            let val = ipc.call_rpc("billow.profile.use", json!({ "target": target }))?;
            if *json {
                write_json(out, &val)?;
                return Ok(());
            }
            if let Some(failure) = val.get("failure").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return Err(format!("切换配置失败：{failure}"));
            }
            let active_id = val
                .get("activeId")
                .and_then(Value::as_str)
                .unwrap_or(target.as_str());
            writeln!(out, "Active profile: {active_id}").map_err(io_err)
        }
    }
}

pub fn cmd_inbound<C: IpcClient, W: Write>(
    ipc: &C,
    cmd: &InboundCommand,
    out: &mut W,
) -> Result<(), String> {
    match cmd {
        InboundCommand::List { json } => {
            let val = ipc.call_rpc("billow.inbound.list", json!({}))?;
            if *json {
                write_json(out, &val)?;
                return Ok(());
            }
            let items = val
                .get("inbounds")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if items.is_empty() {
                writeln!(out, "(no custom inbounds)").map_err(io_err)?;
                return Ok(());
            }
            for item in items {
                let id = item.get("id").and_then(Value::as_str).unwrap_or("");
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                let proto = item
                    .get("protocol")
                    .and_then(Value::as_str)
                    .unwrap_or("mixed");
                let url = item
                    .get("proxyUrl")
                    .or_else(|| item.get("proxy_url"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let enabled = item
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let state = if enabled { "enabled" } else { "disabled" };
                writeln!(out, "{name}\t{proto}\t{url}\t[{state}]\t({id})").map_err(io_err)?;
            }
            Ok(())
        }
        InboundCommand::Url { target, json } => {
            let params = match target {
                Some(t) => json!({ "target": t }),
                None => json!({}),
            };
            let val = ipc.call_rpc("billow.inbound.url", params)?;
            if *json {
                write_json(out, &val)?;
                return Ok(());
            }
            let url = val
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "IPC 未返回入口 URL".to_string())?;
            writeln!(out, "{url}").map_err(io_err)
        }
    }
}

pub fn cmd_group<C: IpcClient, W: Write>(
    ipc: &C,
    cmd: &GroupCommand,
    out: &mut W,
) -> Result<(), String> {
    match cmd {
        GroupCommand::List { json } => {
            let val = ipc.call_rpc("billow.group.list", json!({}))?;
            if *json {
                write_json(out, &val)?;
                return Ok(());
            }
            let groups = val
                .get("groups")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if groups.is_empty() {
                writeln!(out, "(no proxy groups)").map_err(io_err)?;
                return Ok(());
            }
            for g in groups {
                let name = g.get("name").and_then(Value::as_str).unwrap_or("");
                let kind = g.get("kind").and_then(Value::as_str).unwrap_or("");
                let now = g.get("now").and_then(Value::as_str).unwrap_or("-");
                let count = g
                    .get("nodes")
                    .and_then(Value::as_array)
                    .map(Vec::len)
                    .unwrap_or(0);
                writeln!(out, "{name}\t[{kind}]\tnow={now}\t({count} nodes)").map_err(io_err)?;
            }
            Ok(())
        }
        GroupCommand::Use { group, node, json } => {
            let val = ipc.call_rpc("billow.group.use", json!({ "group": group, "node": node }))?;
            if *json {
                write_json(out, &val)?;
                return Ok(());
            }
            writeln!(out, "{group} -> {node}").map_err(io_err)
        }
    }
}

pub fn write_json<W: Write>(out: &mut W, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    writeln!(out, "{text}").map_err(io_err)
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

    struct MockIpc {
        calls: RefCell<Vec<(String, Value)>>,
        responder: Box<dyn Fn(&str, &Value) -> Result<Value, String>>,
    }

    impl IpcClient for MockIpc {
        fn call_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
            self.calls.borrow_mut().push((method.to_string(), params.clone()));
            (self.responder)(method, &params)
        }

        fn open_stream(&self, _timeout: Duration) -> Result<IpcStream, String> {
            Err("not used".to_string())
        }
    }

    #[test]
    fn quick_control_commands_format_text_and_json_cleanly() {
        let ipc = MockIpc {
            calls: RefCell::new(Vec::new()),
            responder: Box::new(|method, params| match method {
                "billow.status" => Ok(json!({
                    "connected": true,
                    "kernelRunning": true,
                    "runningEngine": "rust",
                    "mode": "rule",
                    "tun": true,
                    "systemProxy": false,
                    "mixedPort": 7890,
                    "lanGuardNarrowed": false,
                })),
                "billow.mode" => Ok(json!({
                    "mode": params.get("mode").and_then(Value::as_str).unwrap_or("rule")
                })),
                "billow.profile.list" => Ok(json!({
                    "activeId": "p1",
                    "profiles": [
                        { "id": "p1", "name": "Main", "kind": "remote", "active": true }
                    ]
                })),
                "billow.profile.use" => Ok(json!({ "ok": true, "activeId": "p1", "failure": null })),
                "billow.inbound.url" => Ok(json!({ "name": "jp", "url": "http://127.0.0.1:7895" })),
                "billow.group.use" => Ok(json!({
                    "ok": true,
                    "group": params["group"],
                    "node": params["node"],
                })),
                other => Err(format!("unexpected method {other}")),
            }),
        };

        let mut buf = Vec::new();
        cmd_status(&ipc, false, &mut buf).unwrap();
        let status_text = String::from_utf8(buf).unwrap();
        assert!(status_text.contains("rust (running)"));
        assert!(status_text.contains("TUN=on"));

        let mut buf = Vec::new();
        cmd_mode(&ipc, Some("global"), true, &mut buf).unwrap();
        let mode_json: Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(mode_json["mode"], "global");

        let mut buf = Vec::new();
        cmd_inbound(
            &ipc,
            &InboundCommand::Url {
                target: Some("jp".to_string()),
                json: false,
            },
            &mut buf,
        )
        .unwrap();
        assert_eq!(String::from_utf8(buf).unwrap().trim(), "http://127.0.0.1:7895");

        let mut buf = Vec::new();
        cmd_profile(
            &ipc,
            &ProfileCommand::Use {
                target: "Main".to_string(),
                json: true,
            },
            &mut buf,
        )
        .unwrap();
        let prof_json: Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(prof_json["activeId"], "p1");

        let mut buf = Vec::new();
        cmd_group(
            &ipc,
            &GroupCommand::Use {
                group: "Proxy".to_string(),
                node: "JP-01".to_string(),
                json: false,
            },
            &mut buf,
        )
        .unwrap();
        assert_eq!(String::from_utf8(buf).unwrap().trim(), "Proxy -> JP-01");
    }
}
