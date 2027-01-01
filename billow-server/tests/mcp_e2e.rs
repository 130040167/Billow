use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct ServerChild(Child);

impl Drop for ServerChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_server_with_mcp(
    extra_args: &[&str],
) -> (ServerChild, SocketAddr, Option<SocketAddr>) {
    let bin = env!("CARGO_BIN_EXE_billow-server");
    let mut cmd = Command::new(bin);
    cmd.args(["--listen", "127.0.0.1:0"])
        .args(extra_args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut attempts = 0;
    let child = loop {
        match cmd.spawn() {
            Ok(c) => break c,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 10 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("spawn billow-server: {e:?}"),
        }
    };
    let mut guard = ServerChild(child);
    let output = BufReader::new(guard.0.stderr.take().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut web_addr: Option<SocketAddr> = None;
    let mut mcp_addr: Option<SocketAddr> = None;
    let mut banner_closed = false;
    let mut seen = Vec::new();
    while let Ok(line) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let Some((_, addr)) = line.split_once("Listen   : http://") {
            web_addr = Some(addr.trim().parse().expect("parse web addr"));
        } else if let Some((_, rest)) = line.split_once("MCP HTTP : http://") {
            let host_port = rest.trim().strip_suffix("/mcp").unwrap_or(rest.trim());
            mcp_addr = Some(host_port.parse().expect("parse mcp addr"));
        } else if line.starts_with("====") && web_addr.is_some() {
            banner_closed = true;
            break;
        }
        seen.push(line);
    }
    assert!(
        web_addr.is_some() && banner_closed,
        "billow-server banner incomplete: {seen:?}"
    );
    (guard, web_addr.unwrap(), mcp_addr)
}

fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    let has_host = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host"));
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !has_host {
        req.push_str(&format!("Host: 127.0.0.1:{}\r\n", addr.port()));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");
    let split = raw
        .windows(4)
        .position(|p| p == b"\r\n\r\n")
        .expect("split http response");
    let head = std::str::from_utf8(&raw[..split]).unwrap();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .expect("parse status");
    (
        status,
        head.to_string(),
        String::from_utf8_lossy(&raw[split + 4..]).to_string(),
    )
}

#[test]
fn billow_server_mcp_default_off_and_headless_security_boundaries() {
    let dir = std::env::temp_dir().join(format!(
        "billow-server-mcp-e2e-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Default startup: MCP HTTP is OFF by default.
    {
        let (_guard, web_addr, mcp_addr) = spawn_server_with_mcp(&[
            "--data-dir",
            dir.to_str().unwrap(),
            "--secret",
            "panel-secret-2027",
        ]);
        assert!(
            mcp_addr.is_none(),
            "MCP HTTP must be OFF by default on fresh billow-server"
        );
        let (status, _, body) = http_request(
            web_addr,
            "POST",
            "/api/rpc/mcp_status",
            &[
                ("Authorization", "Bearer panel-secret-2027"),
                ("Content-Type", "application/json"),
            ],
            "{}",
        );
        assert_eq!(status, 200);
        let st: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(st["httpEnabled"], false);
        assert_eq!(st["httpRunning"], false);
        assert_eq!(st["permissionTier"], "readonly");
        assert_eq!(st["headless"], true);
    }

    // 2. Explicitly enable MCP HTTP on ephemeral loopback port (`--mcp-port 0`).
    let (_guard, web_addr, mcp_addr) = spawn_server_with_mcp(&[
        "--data-dir",
        dir.to_str().unwrap(),
        "--secret",
        "panel-secret-2027",
        "--mcp-port",
        "0",
    ]);
    let mcp_addr = mcp_addr.expect("MCP HTTP should listen when --mcp-port is specified");
    assert_eq!(
        mcp_addr.ip(),
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        "MCP HTTP must bind strictly to 127.0.0.1"
    );

    // Fetch a freshly rotated Bearer token via authenticated Web RPC.
    let (status, _, body) = http_request(
        web_addr,
        "POST",
        "/api/rpc/mcp_reset_token",
        &[
            ("Authorization", "Bearer panel-secret-2027"),
            ("Content-Type", "application/json"),
        ],
        "{}",
    );
    assert_eq!(status, 200);
    let reset: Value = serde_json::from_str(&body).unwrap();
    let token = reset["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("blw_"));

    let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;

    // 3. Missing / wrong Bearer token => 401 Unauthorized.
    let (st, _, _) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[("Content-Type", "application/json")],
        init_req,
    );
    assert_eq!(st, 401);

    let (st, _, _) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", "Bearer blw_wrong_token"),
        ],
        init_req,
    );
    assert_eq!(st, 401);

    // 4. DNS rebinding Host header => 403 Forbidden.
    let auth_header = format!("Bearer {token}");
    let (st, _, _) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Host", "evil.example.com"),
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        init_req,
    );
    assert_eq!(st, 403);

    // 5. Valid Bearer token => 200 OK initialize, tools/list, and readonly billow_get_status.
    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        init_req,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["result"]["serverInfo"]["name"], "billow-mcp");

    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"billow_get_status","arguments":{}}}"#,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["result"]["isError"], false);
    assert_eq!(v["result"]["structuredContent"]["headless"], true);
    assert!(!body.contains(&token));

    // 6. Readonly tier rejects controlled_write (`billow_set_mode`).
    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"billow_set_mode","arguments":{"mode":"global"}}}"#,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], -32001);

    // 7. Elevate to full_ops via Web RPC: headless server MUST STILL deny full_ops & unlock-all.
    let (st, _, _) = http_request(
        web_addr,
        "POST",
        "/api/rpc/set_mcp_config",
        &[
            ("Authorization", "Bearer panel-secret-2027"),
            ("Content-Type", "application/json"),
        ],
        &json!({ "config": { "permissionTier": "full_ops" } }).to_string(),
    );
    assert_eq!(st, 200);

    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"billow_set_tun","arguments":{"enabled":true}}}"#,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], -32002);

    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"emergency_unlock_all","arguments":{}}}"#,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["error"]["code"], -32003);

    // 7b. Tier 2 `billow_save_app_routing` MUST NOT alter `kill_switch` rules (P1 boundary).
    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "billow_save_app_routing",
                "arguments": {
                    "config": {
                        "enabled": true,
                        "rules": [{
                            "id": "ks-attempt",
                            "name": "Cursor",
                            "enabled": true,
                            "action": "proxy",
                            "kill_switch": true,
                            "process_paths": ["C:\\Apps\\Cursor.exe"]
                        }]
                    }
                }
            }
        })
        .to_string(),
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["result"]["isError"], true);
    assert!(
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("Kill Switch")
    );

    // 7c. `billow_close_connections` handles both single `id` and all connections cleanly,
    // and `billow_match_rule` maps `{host, port, network, process}` into `input`.
    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"billow_close_connections","arguments":{"id":"conn-123"}}}"#,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["result"]["isError"], false);

    let (st, _, body) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"billow_match_rule","arguments":{"host":"example.com","port":443,"network":"tcp"}}}"#,
    );
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    // Kernel is not connected in test, so it reports a kernel/profile error, NOT a parameter error!
    let msg = v["result"]["content"][0]["text"].as_str().unwrap_or("");
    assert!(
        !msg.contains("缺少") && !msg.contains("参数 input"),
        "billow_match_rule parameter mapping failed: {body}"
    );

    // 8. Audit log persisted and exposed via RPC.
    let (st, _, body) = http_request(
        web_addr,
        "POST",
        "/api/rpc/mcp_audit_logs",
        &[
            ("Authorization", "Bearer panel-secret-2027"),
            ("Content-Type", "application/json"),
        ],
        r#"{"limit":10}"#,
    );
    assert_eq!(st, 200);
    let logs: Vec<Value> = serde_json::from_str(&body).unwrap();
    let decisions: Vec<&str> = logs
        .iter()
        .filter_map(|e| e["decision"].as_str())
        .collect();
    assert!(decisions.contains(&"executed"), "decisions={decisions:?}");
    assert!(decisions.contains(&"error"), "decisions={decisions:?}");
    assert!(
        decisions.contains(&"denied_forbidden"),
        "decisions={decisions:?}"
    );
    assert!(
        decisions.contains(&"denied_headless"),
        "decisions={decisions:?}"
    );
    assert!(
        decisions.contains(&"denied_permission"),
        "decisions={decisions:?}"
    );
    assert!(dir.join("mcp-audit.jsonl").is_file());

    // 9. Resetting token immediately invalidates the old Bearer token (401).
    let (st, _, body) = http_request(
        web_addr,
        "POST",
        "/api/rpc/mcp_reset_token",
        &[
            ("Authorization", "Bearer panel-secret-2027"),
            ("Content-Type", "application/json"),
        ],
        "{}",
    );
    assert_eq!(st, 200);
    let new_token = serde_json::from_str::<Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_token, token);

    let (st, _, _) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &auth_header),
        ],
        init_req,
    );
    assert_eq!(st, 401);

    let new_auth = format!("Bearer {new_token}");
    let (st, _, _) = http_request(
        mcp_addr,
        "POST",
        "/mcp",
        &[
            ("Content-Type", "application/json"),
            ("Authorization", &new_auth),
        ],
        init_req,
    );
    assert_eq!(st, 200);
}

#[test]
fn billow_server_backup_omits_default_mcp_and_restores_non_default_mcp_preferences() {
    let dir = std::env::temp_dir().join(format!(
        "billow-server-mcp-backup-e2e-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let (_guard, web_addr, _mcp_addr) = spawn_server_with_mcp(&[
        "--data-dir",
        dir.to_str().unwrap(),
        "--secret",
        "panel-secret-backup",
    ]);
    let auth = [
        ("Authorization", "Bearer panel-secret-backup"),
        ("Content-Type", "application/json"),
    ];

    // 1. Default MCP config MUST omit `mcp_preferences` from backup export (parity with desktop).
    let (st, _, body) = http_request(web_addr, "POST", "/api/rpc/export_backup", &auth, "{}");
    assert_eq!(st, 200);
    let default_path: String = serde_json::from_str(&body).unwrap();
    let default_text = std::fs::read_to_string(&default_path).unwrap();
    let default_doc: Value = serde_json::from_str(&default_text).unwrap();
    assert!(
        default_doc.get("mcp_preferences").is_none() || default_doc["mcp_preferences"].is_null(),
        "default MCP config must omit mcp_preferences: {default_doc}"
    );

    // Capture current token via reset so we can verify restore preserves it.
    let (st, _, body) = http_request(web_addr, "POST", "/api/rpc/mcp_reset_token", &auth, "{}");
    assert_eq!(st, 200);
    let token_before = serde_json::from_str::<Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Customize MCP preferences and export backup.
    let (st, _, _) = http_request(
        web_addr,
        "POST",
        "/api/rpc/set_mcp_config",
        &auth,
        &json!({
            "config": {
                "permissionTier": "controlled_write",
                "confirmTimeoutSecs": 45
            }
        })
        .to_string(),
    );
    assert_eq!(st, 200);

    let (st, _, body) = http_request(web_addr, "POST", "/api/rpc/export_backup", &auth, "{}");
    assert_eq!(st, 200);
    let custom_path: String = serde_json::from_str(&body).unwrap();
    let custom_text = std::fs::read_to_string(&custom_path).unwrap();
    assert!(
        !custom_text.contains(&token_before),
        "exported backup must never contain plaintext MCP Bearer token"
    );
    let custom_doc: Value = serde_json::from_str(&custom_text).unwrap();
    assert_eq!(
        custom_doc["mcp_preferences"]["permissionTier"],
        "controlled_write"
    );
    assert_eq!(custom_doc["mcp_preferences"]["confirmTimeoutSecs"], 45);

    // 3. Reset MCP preferences back to defaults, then restore the custom backup.
    let (st, _, _) = http_request(
        web_addr,
        "POST",
        "/api/rpc/set_mcp_config",
        &auth,
        &json!({
            "config": {
                "permissionTier": "readonly",
                "confirmTimeoutSecs": 60
            }
        })
        .to_string(),
    );
    assert_eq!(st, 200);

    let (st, _, body) = http_request(
        web_addr,
        "POST",
        "/api/rpc/restore_backup_text",
        &auth,
        &json!({ "text": custom_text }).to_string(),
    );
    assert_eq!(st, 200, "restore_backup_text failed: {body}");

    let (st, _, body) = http_request(web_addr, "POST", "/api/rpc/mcp_status", &auth, "{}");
    assert_eq!(st, 200);
    let restored: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(restored["permissionTier"], "controlled_write");
    assert_eq!(restored["confirmTimeoutSecs"], 45);

    // 4. Restoring the default backup (mcp_preferences = None) resets MCP preferences back to defaults.
    let (st, _, body) = http_request(
        web_addr,
        "POST",
        "/api/rpc/restore_backup_text",
        &auth,
        &json!({ "text": default_text }).to_string(),
    );
    assert_eq!(st, 200, "restore default backup failed: {body}");

    let (st, _, body) = http_request(web_addr, "POST", "/api/rpc/mcp_status", &auth, "{}");
    assert_eq!(st, 200);
    let reset_status: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reset_status["permissionTier"], "readonly");
    assert_eq!(reset_status["confirmTimeoutSecs"], 60);
    // Token persisted on disk must remain the local token (never wiped by backup restore).
    let persisted_cfg = std::fs::read_to_string(dir.join("mcp-config.json")).unwrap();
    assert!(persisted_cfg.contains(&token_before));
}
