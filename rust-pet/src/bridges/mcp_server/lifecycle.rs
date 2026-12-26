use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};

use crate::core::assistant::{AssistantStore, DEFAULT_MCP_PORT};

use super::http_router::{handle_http_request, route_max_body_bytes};
use super::http_transport;
use super::rate_limit::{
    ToolRateLimiter, MAX_CMDS_PER_CHAT_PER_MIN, MAX_CONCURRENT_CHATS, MAX_GLOBAL_CMDS_PER_MIN,
};
use super::tools::mcp_code_mode_tools_schema;
use super::McpPetCommand;
use super::tunnels::PublicTunnelManager;
use super::{lock_mutex, ActiveJobSnapshot, McpState, ToolActivityEntry, WORKER_POOL_SIZE};

static ACTIVE_JOB_MANAGER: OnceLock<Mutex<Option<Arc<super::workspace_tools::JobManager>>>> = OnceLock::new();

fn active_job_mgr_slot() -> &'static Mutex<Option<Arc<super::workspace_tools::JobManager>>> {
    ACTIVE_JOB_MANAGER.get_or_init(|| Mutex::new(None))
}

pub fn active_jobs() -> Vec<ActiveJobSnapshot> {
    let mgr = lock_mutex(active_job_mgr_slot()).clone();
    mgr.map(|m| m.active_jobs_snapshot()).unwrap_or_default()
}

pub fn request_cancel_job(job_id: &str) -> bool {
    let mgr = lock_mutex(active_job_mgr_slot()).clone();
    mgr.is_some_and(|m| m.request_cancel_job(job_id))
}

pub struct McpServerHandle {
    pub(super) state: Arc<McpState>,
}

impl McpServerHandle {
    #[cfg(test)]
    pub fn start(
        store: Arc<AssistantStore>, rt_dir: PathBuf, cmd_tx: mpsc::Sender<McpPetCommand>, initial_pet_status: Value,
    ) -> Self {
        Self::start_with_enabled(store, rt_dir, cmd_tx, initial_pet_status, true)
    }

    pub fn start_with_enabled(
        store: Arc<AssistantStore>, _rt_dir: PathBuf, cmd_tx: mpsc::Sender<McpPetCommand>, initial_pet_status: Value,
        start_listener_now: bool,
    ) -> Self {
        let status_seq = Arc::new(AtomicU64::new(1));
        let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq));
        let persisted_sessions = store.load_mcp_sessions();
        let state = Arc::new(McpState {
            store, cmd_tx, pet_status: Mutex::new(initial_pet_status), pet_catalog: Mutex::new(json!([])), tunnel,
            csrf_nonces: Mutex::new(HashMap::new()),
            active_sessions: Mutex::new(persisted_sessions),
            auth_fail_state: Mutex::new((0, 0.0)),
            register_timestamps: Mutex::new(VecDeque::new()),
            authorize_timestamps: Mutex::new(VecDeque::new()),
            token_timestamps: Mutex::new(VecDeque::new()),
            tool_rate_limiter: Mutex::new(ToolRateLimiter::default()),
            sse_streams: AtomicUsize::new(0),
            sse_wake_lock: Mutex::new(()),
            sse_wake_cv: Condvar::new(),
            sse_events: Mutex::new(VecDeque::new()),
            sse_event_seq: AtomicU64::new(0),
            desktop_ctl: Mutex::new(None),
            access_logs: Mutex::new(VecDeque::with_capacity(40)),
            tool_logs: Mutex::new(VecDeque::with_capacity(40)),
            bound_port: AtomicU16::new(0),
            running: AtomicBool::new(false), status_seq, call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_inflight: Arc::new(AtomicUsize::new(0)),
            ws_search_inflight: AtomicUsize::new(0),
            job_manager: Arc::new(super::workspace_tools::JobManager::new()),
            last_tool_name: Mutex::new(String::new()), last_call_at: Mutex::new(0.0),
            bound_addr: Mutex::new(None), acceptor_thread: Mutex::new(None),
            stop_flag: AtomicBool::new(false), threads: Mutex::new(Vec::new()),
        });
        *lock_mutex(active_job_mgr_slot()) = Some(Arc::clone(&state.job_manager));
        let handle = Self { state };
        if start_listener_now {
            handle.spawn_listener();
        }
        handle
    }

    fn spawn_mcp_worker(
        idx: usize,
        rx_w: Arc<Mutex<mpsc::Receiver<TcpStream>>>,
        st_w: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name(format!("PetMcpWorker-{}", idx))
            .spawn(move || loop {
                let Some(stream) = lock_mutex(&rx_w).recv().ok() else { break };
                if st_w.stop_flag.load(Ordering::Acquire) { break; }
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if let Ok(req) = http_transport::read_request(stream, route_max_body_bytes) {
                        handle_http_request(req, &st_w);
                    }
                })) {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("unknown panic");
                    crate::core::record_diagnostic("mcp", &format!("worker-{idx} panicked: {msg}"));
                }
            })
            .ok()
    }

    fn spawn_mcp_acceptor(
        listener: TcpListener,
        tx: mpsc::SyncSender<TcpStream>,
        st_acc: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name("PetMcpAcceptor".into())
            .spawn(move || {
                loop {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if st_acc.stop_flag.load(Ordering::Acquire) {
                                drop(stream);
                                break;
                            }
                            match tx.try_send(stream) {
                                Ok(()) => {}
                                Err(mpsc::TrySendError::Full(mut s)) => {
                                    http_transport::send_plain_error(&mut s, 503, "Server busy");
                                }
                                Err(mpsc::TrySendError::Disconnected(_)) => break,
                            }
                        }
                        Err(_) => {
                            if st_acc.stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
                drop(listener);
                drop(tx);
                if !st_acc.stop_flag.load(Ordering::SeqCst) {
                    crate::core::record_diagnostic(
                        "mcp",
                        "acceptor loop exited unexpectedly while stop_flag=false",
                    );
                }
                st_acc.running.store(false, Ordering::SeqCst);
            })
            .ok()
    }

    fn spawn_listener(&self) -> bool {
        let cfg = self.state.store.get_mcp_config();
        let pref_port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64) as u16;
        let mut bound = None;
        for attempt in 0..15 {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", pref_port)) {
                bound = Some(l);
                break;
            }
            if attempt < 14 {
                thread::sleep(Duration::from_millis(100));
            }
        }
        let listener = match bound {
            Some(l) => l,
            None => {
                let Ok(l) = TcpListener::bind(("127.0.0.1", 0)) else {
                    self.state.running.store(false, Ordering::SeqCst);
                    crate::core::record_diagnostic(
                        "mcp",
                        &format!("failed to bind preferred port {pref_port} and fallback 127.0.0.1:0"),
                    );
                    return false;
                };
                let fb_port = l.local_addr().map(|a| a.port()).unwrap_or(0);
                crate::core::record_diagnostic(
                    "mcp",
                    &format!("preferred port {pref_port} unavailable; fell back to 127.0.0.1:{fb_port}"),
                );
                l
            }
        };
        let actual_addr = listener
            .local_addr()
            .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], pref_port)));
        let actual_port = actual_addr.port();

        self.state.stop_flag.store(false, Ordering::SeqCst);
        self.state.bound_port.store(actual_port, Ordering::SeqCst);
        self.state.running.store(true, Ordering::SeqCst);
        *lock_mutex(&self.state.bound_addr) = Some(actual_addr);

        let (tx, rx) = mpsc::sync_channel::<TcpStream>(512);
        let rx_arc = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(WORKER_POOL_SIZE);
        for i in 0..WORKER_POOL_SIZE {
            if let Some(jh) = Self::spawn_mcp_worker(i, Arc::clone(&rx_arc), Arc::clone(&self.state)) {
                handles.push(jh);
            }
        }
        let acc_jh = Self::spawn_mcp_acceptor(listener, tx, Arc::clone(&self.state));
        *lock_mutex(&self.state.acceptor_thread) = acc_jh;
        *lock_mutex(&self.state.threads) = handles;
        self.state.bump_status_seq();
        let port_fell_back = actual_port != pref_port;
        self.state.tunnel.warmup(actual_port, port_fell_back);
        true
    }

    pub fn set_desktop_controller(&self, ctrl: Arc<crate::core::desktop_control::DesktopController>) {
        *lock_mutex(&self.state.desktop_ctl) = Some(ctrl);
    }

    pub fn set_pet_status(&self, status: Value) { *lock_mutex(&self.state.pet_status) = status; }
    /// Compact catalog `[{id,name,series,rarity}]` served by the `list_pets` tool.
    pub fn set_pet_catalog(&self, pets: Value) { *lock_mutex(&self.state.pet_catalog) = pets; }

    pub fn status_seq(&self) -> u64 { self.state.status_seq.load(Ordering::Relaxed) }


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

    pub fn set_tunnel_provider(&self, provider: &str) {
        if provider.eq_ignore_ascii_case("cloudflared") {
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

    pub fn set_url_key_enabled(&self, enabled: bool) {
        self.state.store.update_mcp_config(&json!({ "urlKeyEnabled": enabled }));
        self.state.bump_status_seq();
    }

    pub fn rotate_url_token(&self) -> String {
        let tok = self.state.store.update_mcp_config(&json!({ "rotateUrlToken": true }))
            .get("urlToken").and_then(|v| v.as_str()).unwrap_or("").to_string();
        self.state.bump_status_seq();
        tok
    }

    pub fn access_logs(&self) -> Vec<String> {
        lock_mutex(&self.state.access_logs).iter().cloned().collect()
    }

    pub fn tool_logs(&self) -> Vec<ToolActivityEntry> {
        lock_mutex(&self.state.tool_logs).iter().cloned().collect()
    }

    pub fn revoke_oauth(&self) -> usize {
        let n = self.state.store.revoke_all_oauth();
        self.state.bump_status_seq();
        n
    }

    pub fn is_running(&self) -> bool { self.state.running.load(Ordering::SeqCst) }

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
            "token": cfg.get("token").and_then(|v| v.as_str()).unwrap_or(""),
            "urlToken": cfg.get("urlToken").and_then(|v| v.as_str()).unwrap_or(""),
            "urlKeyEnabled": cfg.get("urlKeyEnabled").and_then(|v| v.as_bool()).unwrap_or(false),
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
            "toolCount": tools_summary.len(), "tools": tools_summary,
            "accessLogs": self.access_logs(),
            "toolLogs": self.tool_logs(),
            "diagnostics": crate::core::diagnostic_logs(),
            "activeWorkspace": active_ws,
            "tunnel": self.state.tunnel.status(port),
        })
    }

    pub(super) fn shutdown_listener(&self) {
        self.state.stop_flag.store(true, Ordering::SeqCst);
        self.state.running.store(false, Ordering::SeqCst);
        {
            let _g = lock_mutex(&self.state.sse_wake_lock);
            self.state.sse_wake_cv.notify_all();
        }
        self.state.tunnel.shutdown_watchdog();
        // Wake blocking TcpListener::accept() on Windows via dummy self-connect,
        // then join acceptor FIRST so TcpListener & tx drop before waiting on workers.
        if let Some(addr) = lock_mutex(&self.state.bound_addr).take() {
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(250));
        }
        if let Some(acc) = lock_mutex(&self.state.acceptor_thread).take() {
            let _ = acc.join();
        }
        let handles: Vec<JoinHandle<()>> = lock_mutex(&self.state.threads).drain(..).collect();
        if !handles.is_empty() {
            let total = handles.len();
            let (done_tx, done_rx) = mpsc::channel::<()>();
            let _ = thread::Builder::new()
                .name("McpShutdownJoiner".into())
                .spawn(move || {
                    for h in handles {
                        let _ = h.join();
                        let _ = done_tx.send(());
                    }
                });
            let deadline = std::time::Instant::now() + Duration::from_millis(1500);
            let mut joined = 0usize;
            while joined < total {
                let Some(rem) = deadline.checked_duration_since(std::time::Instant::now()) else {
                    break;
                };
                if done_rx.recv_timeout(rem).is_err() {
                    break;
                }
                joined += 1;
            }
            if joined < total {
                crate::core::record_diagnostic(
                    "mcp",
                    &format!(
                        "shutdown_listener timed out after 1.5s; {}/{} worker threads detached",
                        total - joined,
                        total
                    ),
                );
            }
        }
        self.state.bound_port.store(0, Ordering::SeqCst);
        self.state.bump_status_seq();
    }

    pub fn restart_listener(&self) -> bool { self.shutdown_listener(); self.spawn_listener() }

    pub fn stop(&self) {
        self.state.job_manager.cancel_all();
        let port = self.state.bound_port.load(Ordering::Relaxed);
        self.state.tunnel.stop(port, None, true);
        self.shutdown_listener();
    }
}

impl Drop for McpServerHandle {
    fn drop(&mut self) {
        self.state.job_manager.cancel_all();
        self.state.tunnel.shutdown_watchdog();
        self.shutdown_listener();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_http_get_mcp_sse_and_405_without_accept() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};

        let free_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let dir = std::env::temp_dir().join(format!("rust_pet_sse_test_{}", crate::core::assistant::new_id("se")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
        let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
        let (tx, _rx) = mpsc::channel();

        let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
        let port = srv.state.bound_port.load(Ordering::Relaxed);

        let mut s405 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s405.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            s405,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ).unwrap();
        let mut r405 = String::new();
        std::io::Read::read_to_string(&mut s405, &mut r405).unwrap();
        assert!(r405.starts_with("HTTP/1.1 405"), "Expected 405, got: {r405}");

        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            sse,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: text/event-stream\r\n\r\n"
        ).unwrap();
        let mut br = BufReader::new(sse);
        let mut status_line = String::new();
        br.read_line(&mut status_line).unwrap();
        assert!(status_line.starts_with("HTTP/1.1 200"), "Expected 200 SSE, got: {status_line}");
        let mut saw_ct = false;
        let mut saw_connected = false;
        for _ in 0..16 {
            let mut line = String::new();
            if br.read_line(&mut line).unwrap_or(0) == 0 { break; }
            if line.to_ascii_lowercase().contains("text/event-stream") { saw_ct = true; }
            if line.contains(": connected") { saw_connected = true; break; }
        }
        assert!(saw_ct && saw_connected, "Expected text/event-stream & ': connected' comment");
        drop(br);

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_status_json_reports_code_mode_and_tunnel_wave8_flags() {
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_status_json_{}",
            crate::core::assistant::new_id("s")
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.set_tunnel_desired(true);
        let (tx, _rx) = mpsc::channel();
        let srv = McpServerHandle::start_with_enabled(store, dir.clone(), tx, json!({}), false);
        let st = srv.status_json();
        assert_eq!(st["toolCount"], 2);
        let names: Vec<&str> = st["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(names, vec!["mcp_search", "mcp_execute"]);
        assert!(st.get("compactTools").is_none());
        assert_eq!(st["tunnel"]["opInflight"], false);
        assert_eq!(st["tunnel"]["tunnelDesired"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
