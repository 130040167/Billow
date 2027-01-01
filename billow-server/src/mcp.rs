//! Headless `billow-server` MCP Server host (R11).
//!
//! Shares the exact protocol engine, tool catalog, three-tier permission guard,
//! recursive secret redaction, constant-time Bearer auth, and rolling `mcp-audit.jsonl`
//! with the desktop build (`crate::mcp_core`), with two headless-specific invariants:
//! 1. High-risk `full_ops` tools are UNCONDITIONALLY denied (`McpConfirmGate::headless()`),
//!    since there is no interactive desktop confirmation dialog.
//! 2. Local Streamable HTTP transport is disabled by default (`http_enabled = false`) and,
//!    when explicitly enabled, binds strictly to `127.0.0.1:<port>`.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::mcp_core::{
    self, McpAuditEntry, McpBackend, McpConfigUpdate, McpConfirmGate, McpHttpServerHandle,
    McpServer, McpStatusView, McpTokenResetView,
};
use crate::rpc::ServerState;

struct ServerMcpBackend {
    state: Arc<ServerState>,
}

impl McpBackend for ServerMcpBackend {
    fn server_version(&self) -> String {
        crate::SERVER_VERSION.to_string()
    }

    fn call_tool(&self, name: &str, args: Value) -> Result<Value, String> {
        let state = &self.state;
        match name {
            // --- Tier 1: Readonly ---
            "billow_get_status" => {
                let snap = state.dispatch("profile_state", json!({}))?;
                Ok(json!({
                    "mode": "server",
                    "headless": true,
                    "connected": snap["connected"],
                    "kernelRunning": snap["kernel_running"],
                    "engine": snap["engine"],
                    "runningEngine": snap["running_engine"],
                    "outboundMode": snap["mode"],
                    "activeProfileId": snap["active_id"],
                    "tun": snap["tun"],
                    "mixedPort": snap["mixed_port"],
                    "customInboundCount": snap["custom_inbound_summaries"].as_array().map(|a| a.len()).unwrap_or(0),
                }))
            }
            "billow_list_profiles" => {
                let snap = state.dispatch("profile_state", json!({}))?;
                let active_id = snap["active_id"].clone();
                let profiles: Vec<Value> = snap["profiles"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .map(|p| {
                                json!({
                                    "id": p["id"],
                                    "name": p["name"],
                                    "kind": p["kind"],
                                    "active": active_id == p["id"],
                                    "updatedAt": p["updated_ms"],
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(json!({ "activeId": active_id, "profiles": profiles }))
            }
            "billow_list_groups" => {
                let snap = state.dispatch("profile_state", json!({}))?;
                Ok(snap["node_catalog"].clone())
            }
            "billow_list_connections" => {
                let snap = state.dispatch("profile_state", json!({}))?;
                Ok(json!({
                    "total": snap["connection_total"],
                    "connections": snap["connections"],
                }))
            }
            "billow_get_process_tree" => state.dispatch("process_tree", args),
            "billow_get_connection_diagnostics" => {
                state.dispatch("connection_diagnostics", json!({ "query": args }))
            }
            "billow_list_rules" => {
                let rules = state.dispatch("kernel_rules", json!({}))?;
                let snap = state.dispatch("profile_state", json!({}))?;
                let app_routing = serde_json::from_value::<crate::app_rules::AppRoutingConfig>(
                    snap["settings"]["app_routing"].clone(),
                )
                .map(mcp_core::sanitize_app_routing_for_mcp)
                .ok()
                .and_then(|cfg| serde_json::to_value(cfg).ok())
                .unwrap_or_else(|| snap["settings"]["app_routing"].clone());
                Ok(json!({
                    "rules": rules,
                    "visualRules": snap["visual_rules"],
                    "appRouting": app_routing,
                }))
            }
            "billow_get_traffic_stats" => {
                let history = state.dispatch("traffic_history", json!({ "range": "7d" }))?;
                let snap = state.dispatch("profile_state", json!({}))?;
                Ok(json!({
                    "upload": snap["upload"],
                    "download": snap["download"],
                    "uploadTotal": snap["upload_total"],
                    "downloadTotal": snap["download_total"],
                    "history": history,
                }))
            }
            "billow_get_logs" => {
                let snap = state.dispatch("profile_state", json!({}))?;
                Ok(json!({ "logs": snap["logs"] }))
            }
            "billow_list_inbounds" => {
                let snap = state.dispatch("profile_state", json!({}))?;
                Ok(json!({
                    "customInbounds": snap["settings"]["custom_inbounds"],
                    "summaries": snap["custom_inbound_summaries"],
                }))
            }
            "billow_list_shims" => Ok(json!({
                "supported": false,
                "reason": "CLI shims are desktop-only",
                "shims": [],
            })),
            "billow_get_exit_guard_status" => Ok(json!({
                "supported": false,
                "enabled": false,
                "reason": "Exit Guard is desktop-only",
            })),
            "billow_diagnose_dns" => state.dispatch("dns_compare_query", args),
            "billow_diagnose_exit_ip" => state.dispatch("exit_ip", json!({})),
            "billow_diagnose_service_probe" => state.dispatch("service_probe", args),
            "billow_diagnose_leak_test" => state.dispatch("leak_test", json!({})),
            "billow_match_rule" => {
                let host = args
                    .get("host")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "missing required parameter `host`".to_string())?;
                let input = json!({
                    "target": host,
                    "dst_port": args.get("port").and_then(Value::as_u64),
                    "network": args.get("network").and_then(Value::as_str).unwrap_or("tcp"),
                    "process": args.get("process").and_then(Value::as_str),
                });
                state.dispatch("match_rule", json!({ "input": input }))
            }
            // --- Tier 2: Controlled Write ---
            "billow_select_node" => state.dispatch("select_profile_node", args),
            "billow_set_mode" => state.dispatch("set_outbound_mode", args),
            "billow_test_group" => {
                if args.get("group").and_then(Value::as_str).is_some() {
                    state.dispatch("test_profile_group", args)
                } else {
                    state.dispatch("test_all_nodes", json!({}))
                }
            }
            "billow_save_visual_rules" => state.dispatch("save_visual_rules", args),
            "billow_save_app_routing" => {
                let next_cfg: crate::app_rules::AppRoutingConfig = serde_json::from_value(
                    args.get("config")
                        .cloned()
                        .ok_or_else(|| "missing required parameter `config`".to_string())?,
                )
                .map_err(|e| format!("invalid app routing config: {e}"))?;
                let current_snap = state.dispatch("profile_state", json!({}))?;
                let current_cfg: crate::app_rules::AppRoutingConfig =
                    serde_json::from_value(current_snap["settings"]["app_routing"].clone())
                        .unwrap_or_default();
                mcp_core::validate_controlled_write_app_routing_no_kill_switch_change(
                    &current_cfg,
                    &next_cfg,
                )?;
                state.dispatch("set_app_routing", json!({ "config": next_cfg }))
            }
            "billow_refresh_profile" => {
                if let Some(id) = args.get("profileId").and_then(Value::as_str) {
                    state.dispatch("refresh_profile", json!({ "id": id }))
                } else {
                    state.dispatch("refresh_all_profiles", json!({}))
                }
            }
            "billow_close_connections" => {
                if let Some(id) = args
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    state.dispatch("close_connection", json!({ "id": id }))
                } else {
                    state.dispatch("close_connections", json!({}))
                }
            }
            "billow_manage_shim"
            | "billow_exit_guard_pause"
            | "billow_exit_guard_resume"
            | "billow_exit_guard_adopt_baseline" => {
                Err("该工具仅在桌面客户端可用".to_string())
            }
            // --- Tier 3: Full Ops (unreachable: denied by McpConfirmGate::headless()) ---
            other => Err(format!("无头模式拒绝或不支持工具：{other}")),
        }
    }
}

/// Manages `billow-server`'s standalone `127.0.0.1` MCP Streamable HTTP server.
pub struct ServerMcpHost {
    server: Arc<McpServer>,
    http_handle: Mutex<Option<McpHttpServerHandle>>,
    last_error: Mutex<Option<String>>,
}

impl ServerMcpHost {
    pub fn open(
        data_dir: &Path,
        state: Arc<ServerState>,
        cli_http_enabled: Option<bool>,
        cli_http_port: Option<u16>,
    ) -> Self {
        let config_path = data_dir.join("mcp-config.json");
        let audit_path = data_dir.join("mcp-audit.jsonl");
        let mut cfg = mcp_core::load_or_init_config(&config_path);
        if let Some(enabled) = cli_http_enabled {
            cfg.http_enabled = enabled;
        }
        if let Some(port) = cli_http_port {
            // Allow port 0 in CLI/tests for OS-assigned ephemeral loopback port.
            cfg.http_port = port;
        }
        let backend: Arc<dyn McpBackend> = Arc::new(ServerMcpBackend { state });
        let server = Arc::new(McpServer::new(
            cfg.clone(),
            config_path,
            audit_path,
            Arc::new(McpConfirmGate::headless()),
            backend,
        ));
        let host = Self {
            server,
            http_handle: Mutex::new(None),
            last_error: Mutex::new(None),
        };
        if cfg.http_enabled {
            host.start_listener_on(cli_http_port.unwrap_or(cfg.http_port));
        }
        host
    }

    fn start_listener_on(&self, port: u16) {
        let mut slot = self.http_handle.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(mut prev) = slot.take() {
            prev.stop();
        }
        match mcp_core::start_local_http_server(port, Arc::clone(&self.server)) {
            Ok(handle) => {
                *slot = Some(handle);
                *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
            Err(err) => {
                *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = Some(err);
            }
        }
    }

    pub fn sync_http_listener(&self) {
        let cfg = self.server.config();
        let mut slot = self.http_handle.lock().unwrap_or_else(|p| p.into_inner());
        if !cfg.http_enabled {
            if let Some(mut prev) = slot.take() {
                prev.stop();
            }
            *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
            return;
        }
        if slot.as_ref().is_some_and(|h| h.addr().port() == cfg.http_port) {
            *self.last_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
            return;
        }
        drop(slot);
        self.start_listener_on(cfg.http_port);
    }

    pub fn bound_addr(&self) -> Option<SocketAddr> {
        self.http_handle
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(McpHttpServerHandle::addr)
    }

    pub fn bearer_token_for_log(&self) -> String {
        self.server.config().bearer_token
    }

    pub fn status_view(&self) -> McpStatusView {
        let bound = self.bound_addr();
        let last_error = self
            .last_error
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let mut view = self.server.status_view(bound.is_some(), None, last_error);
        if let Some(addr) = bound {
            view.http_listen_addr = addr.to_string();
            view.http_endpoint_url = format!("http://{addr}/mcp");
            view.http_port = addr.port();
        }
        view
    }

    pub fn update_config(&self, update: McpConfigUpdate) -> Result<McpStatusView, String> {
        let should_sync_listener = update.http_enabled.is_some() || update.http_port.is_some();
        let _ = self.server.update_config(update)?;
        if should_sync_listener {
            self.sync_http_listener();
        }
        Ok(self.status_view())
    }

    pub fn to_backup_value(&self) -> Option<Value> {
        self.server.config().to_backup_value()
    }

    pub fn replace_config_from_backup(
        &self,
        backup_value: Option<&Value>,
    ) -> Result<McpStatusView, String> {
        let _ = self.server.replace_config_from_backup(backup_value)?;
        self.sync_http_listener();
        Ok(self.status_view())
    }

    pub fn reset_token(&self) -> Result<McpTokenResetView, String> {
        let cfg = self.server.reset_token()?;
        let status = self.status_view();
        let port = self.bound_addr().map(|a| a.port()).unwrap_or(cfg.http_port);
        Ok(McpTokenResetView {
            token_masked: mcp_core::mask_token(&cfg.bearer_token),
            http_endpoint_url: format!("http://127.0.0.1:{port}/mcp"),
            http_client_config: mcp_core::build_http_client_config(port, &cfg.bearer_token),
            token: cfg.bearer_token,
            status,
        })
    }

    pub fn audit_logs(&self, limit: usize) -> Vec<McpAuditEntry> {
        self.server.audit_logs(limit)
    }

    pub fn stop(&self) {
        if let Some(mut handle) = self
            .http_handle
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            handle.stop();
        }
    }
}
