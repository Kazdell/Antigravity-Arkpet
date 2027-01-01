//! Split control/status/session operations for McpServerHandle.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;

use serde_json::{json, Value};

use crate::core::assistant::DEFAULT_MCP_PORT;

use super::super::http_router;
use super::super::rate_limit::{MAX_CMDS_PER_CHAT_PER_MIN, MAX_CONCURRENT_CHATS, MAX_GLOBAL_CMDS_PER_MIN};
use super::super::tools::mcp_code_mode_tools_schema;
use super::super::tunnels;
use super::super::{lock_mutex, read_rwlock, McpSessionSnapshot, McpState, ToolActivityEntry, WORKER_POOL_SIZE};
use super::McpServerHandle;

impl McpServerHandle {
    pub fn set_desktop_controller(&self, ctrl: Arc<crate::core::desktop_control::DesktopController>) {
        *lock_mutex(&self.state.desktop_ctl) = Some(ctrl);
    }

    pub fn set_pet_status(&self, status: Value) { *lock_mutex(&self.state.pet_status) = status; }
    /// Compact catalog `[{id,name,series,rarity}]` served by the `list_pets` tool.
    pub fn set_pet_catalog(&self, pets: Value) { *lock_mutex(&self.state.pet_catalog) = Arc::new(pets); }

    pub fn status_seq(&self) -> u64 { self.state.status_seq.load(Ordering::Relaxed) }

    /// Lightweight Windows resume hook (`WM_POWERBROADCAST`).
    /// Touches only atomics and the watchdog condvar lock (never blocks the UI thread).
    pub fn on_system_resume(&self) {
        if self.state.running.load(Ordering::Acquire) {
            self.state.note_mcp_activity();
            // Invalidate cached public probe status so FunnelWatchdog actively probes HTTPS
            // instead of trusting stale pre-sleep `public_probe_ok == true` and sleeping 120s.
            self.state.last_public_probe_ok.store(false, Ordering::Release);
            self.state.consecutive_public_fails.store(0, Ordering::Release);
            lock_mutex(&self.state.last_public_probe_error).clear();
            self.state.fast_probe_gen.fetch_add(1, Ordering::AcqRel);
            self.state.connectivity_signal.emit(tunnels::net_watch::EV_POWER_RESUME);
            {
                let _g = lock_mutex(&self.state.sse_wake_lock);
                self.state.sse_wake_cv.notify_all();
            }
            self.state.tunnel.wake_watchdog();
        }
    }

    /// Lightweight Windows display-wake hook (GUID_CONSOLE_DISPLAY_STATE off -> on).
    pub fn on_display_wake(&self) {
        if self.state.running.load(Ordering::Acquire) {
            self.state.connectivity_signal.emit(tunnels::net_watch::EV_DISPLAY_WAKE);
            self.state.tunnel.wake_watchdog();
        }
    }


    pub fn start_tunnel(&self, provider: Option<&str>) -> Value {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        let res = self.state.tunnel.start(if port > 0 { port } else { DEFAULT_MCP_PORT }, provider);
        self.state.bump_status_seq();
        res
    }

    pub fn stop_tunnel(&self, provider: Option<&str>) -> Value {
        let port = self.state.bound_port.load(Ordering::Relaxed);
        let res = self.state.tunnel.stop(if port > 0 { port } else { DEFAULT_MCP_PORT }, provider, false);
        self.state.bump_status_seq();
        res
    }

    /// Non-blocking 1-click Force Reconnect for MCP local listener + Public Tunnel (M23).
    pub fn force_reconnect_async(self: &Arc<Self>) -> Value {
        let h = Arc::clone(self);
        tunnels::reconnect::spawn_force_reconnect(Arc::clone(&self.state), move || {
            if !h.is_running() {
                h.state
                    .store
                    .update_mcp_config(&json!({ "enabled": true }));
                let _ = h.restart_listener();
            }
            h.bound_port()
        })
    }

    /// Non-blocking tunnel start/stop for Studio UI thread, guarded by `tunnel_op_inflight`.
    pub fn toggle_tunnel_async(self: &Arc<Self>, start: bool, provider: Option<String>) -> Value {
        if !self.state.tunnel.try_acquire_op() {
            return json!({ "ok": false, "error": "Tunnel operation already in progress" });
        }
        self.state.bump_status_seq();
        let handle = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("PetTunnelOp".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                struct OpGuard(Arc<McpState>);
                impl Drop for OpGuard {
                    fn drop(&mut self) {
                        self.0.tunnel.release_op();
                        self.0.bump_status_seq();
                    }
                }
                let _guard = OpGuard(Arc::clone(&handle.state));
                let prov = provider.as_deref();
                if start {
                    let _ = handle.start_tunnel(prov);
                } else {
                    let _ = handle.stop_tunnel(prov);
                }
            });
        if spawned.is_err() {
            self.state.tunnel.release_op();
            self.state.bump_status_seq();
            return json!({ "ok": false, "error": "Failed to spawn tunnel worker thread" });
        }
        json!({ "ok": true, "pending": true })
    }

    pub fn set_warm_window_mins(&self, mins: u64) {
        self.state.store.update_mcp_config(&json!({ "warmWindowMins": mins }));
        self.state.wake_keep_warm();
        self.state.bump_status_seq();
    }

    pub fn set_tunnel_provider(&self, provider: &str) {
        if provider.eq_ignore_ascii_case("cloudflared") || provider.eq_ignore_ascii_case("relay") {
            self.state.tunnel.clear_tailscale_intent_persisted();
        }
        self.state.store.update_mcp_config(&json!({ "tunnelProvider": provider }));
        self.state.bump_status_seq();
    }

    pub fn rotate_token(&self) -> String {
        let tok = self.state.store.update_mcp_config(&json!({ "rotateToken": true }))
            .get("token").and_then(|v| v.as_str()).unwrap_or("").to_string();
        self.state.bump_status_seq();
        tok
    }

    pub fn access_logs(&self) -> Vec<String> {
        lock_mutex(&self.state.access_logs).iter().cloned().collect()
    }

    pub fn tool_logs(&self) -> Vec<ToolActivityEntry> {
        lock_mutex(&self.state.tool_logs).iter().cloned().collect()
    }

    #[allow(dead_code)] // Wave B FE API (Sprint 1.5)
    pub fn recent_rpc_latencies_ms(&self) -> Vec<u64> {
        self.state.recent_rpc_latencies_ms()
    }

    pub fn revoke_oauth(&self) -> usize {
        let n = self.state.store.revoke_all_oauth();
        self.state.bump_status_seq();
        n
    }

    pub fn list_sessions(&self) -> Vec<McpSessionSnapshot> {
        http_router::sessions::list_sessions_at(
            &self.state,
            crate::core::assistant::now_epoch_f64(),
            crate::core::assistant::CURRENT_AUTH_EPOCH,
        )
    }

    pub fn prune_dead_sessions(&self) -> usize {
        http_router::sessions::prune_dead_sessions_at(
            &self.state,
            crate::core::assistant::now_epoch_f64(),
            crate::core::assistant::CURRENT_AUTH_EPOCH,
            true,
        )
    }

    pub fn revoke_session_by_handle(&self, handle: u64) -> bool {
        http_router::sessions::revoke_session_by_handle_at(
            &self.state,
            handle,
            crate::core::assistant::now_epoch_f64(),
        )
    }

    pub fn revoked_sessions_count(&self) -> usize {
        http_router::sessions::revoked_sessions_count(&self.state)
    }

    pub fn clear_all_revoked_sessions(&self) -> usize {
        http_router::sessions::clear_all_revoked_sessions(&self.state)
    }

    pub fn reconnect_and_recover_mcp(self: &Arc<Self>, clear_revoked: bool) -> (usize, Value) {
        let cleared = if clear_revoked {
            self.clear_all_revoked_sessions()
        } else {
            0
        };
        let res = self.force_reconnect_async();
        self.state.wake_keep_warm();
        (cleared, res)
    }

    pub fn is_running(&self) -> bool { self.state.running.load(Ordering::SeqCst) }

    pub fn diagnostics_bundle_json(&self) -> String {
        tunnels::reconnect::build_redacted_diagnostics_bundle(
            self.status_json(),
            self.state.recent_structured_logs(30),
        )
    }

    pub fn run_self_test_async(&self) -> Value {
        tunnels::reconnect::spawn_self_test(Arc::clone(&self.state))
    }

    #[cfg(feature = "perf_probe")]
    pub(crate) fn probe_mcp_call(&self, name: &str, args: &serde_json::Map<String, Value>, scopes: &[String]) -> Value {
        match name {
            "mcp_search" => super::super::code_mode::tool_mcp_search(&self.state, args, scopes),
            "mcp_execute" => super::super::code_mode::tool_mcp_execute(&self.state, args, scopes, "perf-probe"),
            other => super::super::tools::execute_leaf_tool_with_session(&self.state, other, args, scopes, "inproc"),
        }
    }

    pub fn bound_port(&self) -> u16 {
        self.state.bound_port.load(Ordering::Relaxed)
    }

    pub fn status_json(&self) -> Value {
        let cfg = self.state.store.get_mcp_config();
        let running = self.is_running();
        let port = if running {
            self.state.bound_port.load(Ordering::Relaxed)
        } else {
            cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64) as u16
        };
        let tools_val = mcp_code_mode_tools_schema();
        let tools_summary: Vec<Value> = tools_val
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|t| json!({
                        "name": t.get("name").cloned().unwrap_or(Value::Null),
                        "description": t.get("description").cloned().unwrap_or(Value::Null),
                    }))
                    .collect()
            })
            .unwrap_or_default();

        let active_ws = self.state.store.active_workspace().map(|w| {
            json!({
                "id": w.id,
                "name": w.name,
                "rootCount": w.roots.len(),
                "allowWrite": w.allow_workspace_write,
                "allowShell": w.allow_workspace_shell,
            })
        });

        json!({
            "enabled": cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "running": running, "port": port, "localUrl": format!("http://127.0.0.1:{}/mcp", port),
            "uptimeSecs": if running { self.state.started_at.elapsed().as_secs() } else { 0 },
            "token": cfg.get("token").and_then(|v| v.as_str()).unwrap_or(""),
            "passcodeConfigured": cfg.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false),
            "oauthClientId": cfg.get("oauthClientId").and_then(|v| v.as_str()).unwrap_or("antigravity-pet-mcp"),
            "oauthConnectedCount": cfg.get("oauthConnectedCount").and_then(|v| v.as_u64()).unwrap_or(0),
            "callCount": self.state.call_count.load(Ordering::Relaxed),
            "lastTool": *lock_mutex(&self.state.last_tool_name),
            "lastCallAt": *lock_mutex(&self.state.last_call_at),
            "maxConcurrentChats": MAX_CONCURRENT_CHATS,
            "maxCmdsPerChatPerMin": MAX_CMDS_PER_CHAT_PER_MIN,
            "maxGlobalCmdsPerMin": MAX_GLOBAL_CMDS_PER_MIN,
            "activeSseStreams": self.state.sse_streams.load(Ordering::Relaxed),
            "workerPoolSize": WORKER_POOL_SIZE,
            "busyWorkers": lock_mutex(&self.state.worker_pool)
                .as_ref()
                .map(|p| {
                    let s = p.stats();
                    s.total.saturating_sub(s.idle)
                })
                .unwrap_or(0),
            "activeSessions": read_rwlock(&self.state.session_security).active_sessions.len(),
            "lastSelfTest": *lock_mutex(&self.state.last_self_test),
            "warmAlwaysOn": self.state.store.warm_window_mins() == 0 && self.state.store.get_tunnel_desired(),
            "warmWindowMins": self.state.store.warm_window_mins(),
            "warmWindowSecs": self.state.store.warm_window_mins().saturating_mul(60),
            "warmRemainingSecs": self.state.warm_remaining_secs(),
            "lastPublicProbeOk": self.state.last_public_probe_ok.load(Ordering::Acquire),
            "lastPublicProbeMs": self.state.last_public_probe_ms.load(Ordering::Acquire),
            "consecutivePublicFails": self.state.consecutive_public_fails.load(Ordering::Acquire),
            "lastPublicProbeError": lock_mutex(&self.state.last_public_probe_error).clone(),
            "lastPublicProbeIp": lock_mutex(&self.state.last_public_probe_ip).clone(),
            "toolCount": tools_summary.len(), "tools": tools_summary,
            "accessLogs": self.access_logs(),
            "toolLogs": self.tool_logs(),
            "diagnostics": crate::core::diagnostic_logs(),
            "activeWorkspace": active_ws,
            "tunnel": self.state.tunnel.status(port),
        })
    }

}
