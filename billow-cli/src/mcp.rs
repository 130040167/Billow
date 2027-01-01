//! `billow mcp`: MCP JSON-RPC 2.0 stdio bridge over authenticated local IPC (R11).
//!
//! Reads newline-delimited JSON-RPC frames from `stdin`, forwards them over Billow's
//! current-user-only local IPC pipe/socket, and writes responses verbatim to `stdout`.
//! Notifications (requests without `id` or `notifications/*`) are forwarded without
//! blocking for a response, preventing deadlocks on synchronous Windows Named Pipes.

use std::io::{BufRead, Write};
use std::time::Duration;

use serde_json::{Value, json};

use crate::ipc::{IpcClient, IpcStream, read_bounded_line};

const MCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns `true` if a JSON-RPC frame expects a response line from the server.
/// Matches `src-tauri/src/mcp.rs::handle_jsonrpc_value`.
pub fn jsonrpc_expects_response(raw_line: &str) -> bool {
    let Ok(parsed) = serde_json::from_str::<Value>(raw_line) else {
        // Parse errors always yield a JSON-RPC -32700 response.
        return true;
    };
    match parsed {
        Value::Object(map) => {
            let has_id = map.contains_key("id");
            let method = map.get("method").and_then(Value::as_str).unwrap_or("");
            if !has_id || method == "notifications/initialized" || method.starts_with("notifications/") {
                return false;
            }
            true
        }
        Value::Array(items) => items.iter().any(|item| {
            item.as_object().is_some_and(|map| {
                let has_id = map.contains_key("id");
                let method = map.get("method").and_then(Value::as_str).unwrap_or("");
                has_id && !method.starts_with("notifications/")
            })
        }),
        _ => true,
    }
}

/// Runs the MCP stdio bridge loop until `stdin` reaches EOF.
pub fn run_mcp_bridge<C: IpcClient, R: BufRead, WOut: Write, WErr: Write>(
    ipc: &C,
    mut stdin: R,
    mut stdout: WOut,
    mut stderr: WErr,
) -> Result<(), String> {
    let mut stream: Option<IpcStream> = ipc.open_stream(MCP_CONNECT_TIMEOUT).ok();

    while let Some(raw_line) = read_bounded_line(&mut stdin)? {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let expects_response = jsonrpc_expects_response(trimmed);
        let req_id = extract_request_id(trimmed);

        let reply = forward_once_with_retry(ipc, &mut stream, trimmed, expects_response);
        match reply {
            Ok(Some(resp_line)) => {
                writeln!(stdout, "{resp_line}")
                    .and_then(|_| stdout.flush())
                    .map_err(|e| format!("MCP stdout 写入失败: {e}"))?;
            }
            Ok(None) => {}
            Err(err_msg) => {
                let _ = writeln!(stderr, "[billow mcp] {err_msg}");
                if expects_response {
                    let rpc_err = json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32002,
                            "message": err_msg
                        }
                    });
                    writeln!(stdout, "{rpc_err}")
                        .and_then(|_| stdout.flush())
                        .map_err(|e| format!("MCP stdout 写入失败: {e}"))?;
                }
            }
        }
    }
    Ok(())
}

fn forward_once_with_retry<C: IpcClient>(
    ipc: &C,
    stream: &mut Option<IpcStream>,
    line: &str,
    expects_response: bool,
) -> Result<Option<String>, String> {
    for attempt in 0..2 {
        if stream.is_none() {
            *stream = Some(ipc.open_stream(MCP_CONNECT_TIMEOUT)?);
        }
        let s = stream.as_mut().unwrap();
        let write_res = s.write_line(line);
        if write_res.is_err() {
            *stream = None;
            if attempt == 0 {
                continue;
            }
            return Err(write_res.unwrap_err());
        }
        if !expects_response {
            return Ok(None);
        }
        match s.read_line() {
            Ok(Some(resp)) => return Ok(Some(resp)),
            Ok(None) => {
                *stream = None;
                if attempt == 0 {
                    continue;
                }
                return Err("Billow 本地 IPC 连接已关闭".to_string());
            }
            Err(err) => {
                *stream = None;
                if attempt == 0 {
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err("Billow 本地 IPC 通信失败".to_string())
}

fn extract_request_id(raw_line: &str) -> Value {
    serde_json::from_str::<Value>(raw_line)
        .ok()
        .and_then(|v| v.get("id").cloned())
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::IpcEndpoint;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};

    struct InMemoryChannel {
        written: Arc<Mutex<Vec<u8>>>,
        responses: Arc<Mutex<Vec<u8>>>,
        read_pos: usize,
    }

    impl std::io::Read for InMemoryChannel {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let guard = self.responses.lock().unwrap();
            if self.read_pos >= guard.len() {
                return Ok(0);
            }
            let n = (guard.len() - self.read_pos).min(buf.len());
            buf[..n].copy_from_slice(&guard[self.read_pos..self.read_pos + n]);
            self.read_pos += n;
            Ok(n)
        }
    }

    impl std::io::Write for InMemoryChannel {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct MockMcpIpc {
        written: Arc<Mutex<Vec<u8>>>,
        responses: Arc<Mutex<Vec<u8>>>,
        fail_open: bool,
    }

    impl IpcClient for MockMcpIpc {
        fn call_rpc(&self, _method: &str, _params: Value) -> Result<Value, String> {
            Err("unused".to_string())
        }

        fn open_stream(&self, _timeout: Duration) -> Result<IpcStream, String> {
            if self.fail_open {
                return Err("Billow desktop is not running".to_string());
            }
            Ok(IpcStream::from_io(
                IpcEndpoint::WindowsPipe {
                    name: r"\\.\pipe\mock".to_string(),
                },
                Box::new(InMemoryChannel {
                    written: Arc::clone(&self.written),
                    responses: Arc::clone(&self.responses),
                    read_pos: 0,
                }),
            ))
        }
    }

    #[test]
    fn expects_response_distinguishes_requests_and_notifications() {
        assert!(jsonrpc_expects_response(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#
        ));
        assert!(!jsonrpc_expects_response(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        ));
        assert!(!jsonrpc_expects_response(
            r#"{"jsonrpc":"2.0","id":9,"method":"notifications/cancelled"}"#
        ));
        assert!(jsonrpc_expects_response("not valid json"));
    }

    #[test]
    fn mcp_bridge_forwards_handshake_notifications_and_tools_list() {
        let written = Arc::new(Mutex::new(Vec::new()));
        let server_replies = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-03-26\"}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"billow_status\"}]}}\n"
        );
        let ipc = MockMcpIpc {
            written: Arc::clone(&written),
            responses: Arc::new(Mutex::new(server_replies.as_bytes().to_vec())),
            fail_open: false,
        };

        let stdin_payload = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n"
        );
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        run_mcp_bridge(&ipc, Cursor::new(stdin_payload), &mut stdout, &mut stderr).unwrap();

        let out_lines: Vec<Value> = String::from_utf8(stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(out_lines.len(), 2);
        assert_eq!(out_lines[0]["id"], 1);
        assert_eq!(out_lines[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(out_lines[1]["id"], 2);
        assert_eq!(out_lines[1]["result"]["tools"][0]["name"], "billow_status");

        let sent = String::from_utf8(written.lock().unwrap().clone()).unwrap();
        assert_eq!(sent.lines().count(), 3);
        assert!(stderr.is_empty());
    }

    #[test]
    fn mcp_bridge_returns_structured_jsonrpc_error_when_desktop_offline() {
        let ipc = MockMcpIpc {
            written: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(Vec::new())),
            fail_open: true,
        };
        let stdin_payload = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/list\"}\n";
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();

        run_mcp_bridge(&ipc, Cursor::new(stdin_payload), &mut stdout, &mut stderr).unwrap();
        let resp: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(resp["id"], 7);
        assert_eq!(resp["error"]["code"], -32002);
        assert!(
            resp["error"]["message"]
                .as_str()
                .unwrap()
                .contains("not running")
        );
    }
}
