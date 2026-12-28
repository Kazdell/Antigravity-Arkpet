use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const ACCEPT_QUEUE_CAPACITY: usize = 128;
const QUEUE_WAIT_MAX_MS: u64 = 8_000;
// PetMcpWorker executes boa_engine (mcp_execute) directly on the worker thread;
// 512 KB overflows in debug builds (STATUS_STACK_OVERFLOW) and risks deep-JS overflow in release.
#[cfg(debug_assertions)]
const WORKER_STACK_BYTES: usize = 2 * 1024 * 1024;
#[cfg(not(debug_assertions))]
const WORKER_STACK_BYTES: usize = 1024 * 1024;

pub(super) fn is_queue_wait_expired(wait_ms: u64) -> bool {
    wait_ms > QUEUE_WAIT_MAX_MS
}

pub(super) fn is_pet_mcp_health_response(resp: &str) -> bool {
    resp.starts_with("HTTP/1.1 200") && resp.contains("antigravity-pet-assistant")
}

pub(super) fn should_start_tunnel_warmup(port_fell_back: bool, existing_pet_instance: bool) -> bool {
    !(port_fell_back && existing_pet_instance)
}

fn probe_existing_pet_mcp_instance(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 1024];
    let n = stream.read(&mut buf).unwrap_or(0);
    if n == 0 {
        return false;
    }
    let text = String::from_utf8_lossy(&buf[..n]);
    is_pet_mcp_health_response(&text)
}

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
        let last_public_probe_ok = Arc::new(AtomicBool::new(false));
        let tunnel = PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq), Arc::clone(&last_public_probe_ok));
        let persisted_sessions = store.load_mcp_sessions();
        let state = Arc::new(McpState {
            store, cmd_tx, pet_status: Mutex::new(initial_pet_status), pet_catalog: Mutex::new(json!([])), tunnel,
            csrf_nonces: Mutex::new(HashMap::new()),
            active_sessions: Mutex::new(persisted_sessions),
            revoked_sessions: Mutex::new(VecDeque::with_capacity(64)),
            auth_fail_state: Mutex::new((0, 0.0)),
            register_timestamps: Mutex::new(VecDeque::new()),
            authorize_timestamps: Mutex::new(VecDeque::new()),
            token_timestamps: Mutex::new(VecDeque::new()),
            tool_rate_limiter: Mutex::new(ToolRateLimiter::default()),
            session_inflight: Mutex::new(HashMap::new()),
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
            code_exec_write_inflight: Arc::new(AtomicUsize::new(0)),
            spill_store: super::code_mode::spill::SpillStore::new(),
            ws_search_inflight: AtomicUsize::new(0),
            job_manager: Arc::new(super::workspace_tools::JobManager::new()),
            approval_broker: Arc::new(super::workspace_tools::approval_broker::ApprovalBroker::new()),
            cancelled_requests: Mutex::new(VecDeque::new()),
            last_tool_name: Mutex::new(String::new()), last_call_at: Mutex::new(0.0),
            last_activity_secs: AtomicU64::new(crate::core::assistant::now_epoch_f64().max(0.0) as u64),
            last_public_probe_ok,
            last_public_probe_ms: AtomicU64::new(0),
            consecutive_public_fails: AtomicU32::new(0),
            fast_probe_gen: AtomicU64::new(1),
            req_id_seq: AtomicU64::new(0),
            structured_logs: Mutex::new(VecDeque::with_capacity(http_transport::MAX_STRUCTURED_LOGS)),
            last_self_test: Mutex::new(String::new()),
            self_test_inflight: AtomicBool::new(false),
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
        rx_w: Arc<Mutex<mpsc::Receiver<(TcpStream, Instant)>>>,
        st_w: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name(format!("PetMcpWorker-{}", idx))
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || loop {
                let Some((mut stream, enqueued_at)) = lock_mutex(&rx_w).recv().ok() else { break };
                if st_w.stop_flag.load(Ordering::Acquire) { break; }
                let wait_ms = enqueued_at.elapsed().as_millis() as u64;
                if is_queue_wait_expired(wait_ms) {
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                    http_transport::send_plain_error(&mut stream, 503, "Server busy: request queue timeout");
                    continue;
                }
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if let Ok(mut req) = http_transport::read_request(stream, route_max_body_bytes) {
                        // Always send `Connection: close` on non-SSE responses so Go's net/http.Transport
                        // (tailscaled Funnel ReverseProxy, 90s idle pool) never reuses a closing loopback
                        // socket for non-idempotent POST /mcp. Streamable HTTP SSE (GET /mcp) stays open
                        // via `into_stream()` + `Transfer-Encoding: chunked`.
                        req.set_server_allows_keep_alive(false);
                        let _ = handle_http_request(req, &st_w);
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
        tx: mpsc::SyncSender<(TcpStream, Instant)>,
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
                            match tx.try_send((stream, Instant::now())) {
                                Ok(()) => {}
                                Err(mpsc::TrySendError::Full((mut s, _))) => {
                                    let _ = s.set_write_timeout(Some(Duration::from_secs(1)));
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
        self.state.stop_flag.store(false, Ordering::SeqCst);
        let cfg = self.state.store.get_mcp_config();
        let pref_port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64) as u16;
        const BIND_RETRY_ATTEMPTS: usize = 40;
        let mut bound = None;
        for attempt in 0..BIND_RETRY_ATTEMPTS {
            if self.state.stop_flag.load(Ordering::Acquire) {
                self.state.running.store(false, Ordering::SeqCst);
                return false;
            }
            if let Ok(l) = TcpListener::bind(("127.0.0.1", pref_port)) {
                bound = Some(l);
                break;
            }
            if attempt + 1 < BIND_RETRY_ATTEMPTS {
                thread::sleep(Duration::from_millis(100));
            }
        }
        let mut existing_pet_instance = false;
        let listener = match bound {
            Some(l) => l,
            None => {
                existing_pet_instance = probe_existing_pet_mcp_instance(pref_port);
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
                    &format!(
                        "preferred port {pref_port} unavailable (existing_pet_instance={existing_pet_instance}); fell back to 127.0.0.1:{fb_port}"
                    ),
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

        let (tx, rx) = mpsc::sync_channel::<(TcpStream, Instant)>(ACCEPT_QUEUE_CAPACITY);
        let rx_arc = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(WORKER_POOL_SIZE + 1);
        for i in 0..WORKER_POOL_SIZE {
            if let Some(jh) = Self::spawn_mcp_worker(i, Arc::clone(&rx_arc), Arc::clone(&self.state)) {
                handles.push(jh);
            }
        }
        self.state.note_mcp_activity();
        if let Some(kw) = super::tunnels::keep_warm::spawn_keep_warm_watchdog(Arc::clone(&self.state)) {
            handles.push(kw);
        }
        let acc_jh = Self::spawn_mcp_acceptor(listener, tx, Arc::clone(&self.state));
        *lock_mutex(&self.state.acceptor_thread) = acc_jh;
        *lock_mutex(&self.state.threads) = handles;
        self.state.bump_status_seq();
        let port_fell_back = actual_port != pref_port;
        if should_start_tunnel_warmup(port_fell_back, existing_pet_instance) {
            self.state.tunnel.warmup(actual_port, port_fell_back);
        } else {
            crate::core::record_diagnostic(
                "mcp",
                &format!(
                    "another antigravity-pet-assistant instance already owns port {pref_port}; skipping tunnel warmup and FunnelWatchdog"
                ),
            );
        }
        true
    }

    pub fn set_desktop_controller(&self, ctrl: Arc<crate::core::desktop_control::DesktopController>) {
        *lock_mutex(&self.state.desktop_ctl) = Some(ctrl);
    }

    pub fn set_pet_status(&self, status: Value) { *lock_mutex(&self.state.pet_status) = status; }
    /// Compact catalog `[{id,name,series,rarity}]` served by the `list_pets` tool.
    pub fn set_pet_catalog(&self, pets: Value) { *lock_mutex(&self.state.pet_catalog) = pets; }

    pub fn status_seq(&self) -> u64 { self.state.status_seq.load(Ordering::Relaxed) }

    /// Lightweight Windows resume hook (`WM_POWERBROADCAST`).
    /// Touches only atomics and the watchdog condvar lock (never blocks the UI thread).
    pub fn on_system_resume(&self) {
        if self.state.running.load(Ordering::Acquire) {
            self.state.note_mcp_activity();
            self.state.fast_probe_gen.fetch_add(1, Ordering::AcqRel);
            {
                let _g = lock_mutex(&self.state.sse_wake_lock);
                self.state.sse_wake_cv.notify_all();
            }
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
        super::tunnels::reconnect::spawn_force_reconnect(Arc::clone(&self.state), move || {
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

    pub fn diagnostics_bundle_json(&self) -> String {
        super::tunnels::reconnect::build_redacted_diagnostics_bundle(
            self.status_json(),
            self.state.recent_structured_logs(30),
        )
    }

    pub fn run_self_test_async(&self) -> Value {
        super::tunnels::reconnect::spawn_self_test(Arc::clone(&self.state))
    }

    #[cfg(feature = "perf_probe")]
    pub(crate) fn probe_mcp_call(&self, name: &str, args: &serde_json::Map<String, Value>, scopes: &[String]) -> Value {
        match name {
            "mcp_search" => super::code_mode::tool_mcp_search(&self.state, args, scopes),
            "mcp_execute" => super::code_mode::tool_mcp_execute(&self.state, args, scopes, "perf-probe"),
            other => super::tools::execute_leaf_tool(&self.state, other, args, scopes),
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
            "workerPoolSize": WORKER_POOL_SIZE,
            "busyWorkers": self.state.code_exec_inflight.load(Ordering::Relaxed)
                + self.state.code_exec_write_inflight.load(Ordering::Relaxed)
                + self.state.ws_cmd_inflight.load(Ordering::Relaxed),
            "activeSessions": lock_mutex(&self.state.active_sessions).len(),
            "lastSelfTest": *lock_mutex(&self.state.last_self_test),
            "warmWindowSecs": super::tunnels::keep_warm::MCP_WARM_WINDOW_SECS,
            "warmRemainingSecs": self.state.warm_remaining_secs(),
            "lastPublicProbeOk": self.state.last_public_probe_ok.load(Ordering::Acquire),
            "lastPublicProbeMs": self.state.last_public_probe_ms.load(Ordering::Acquire),
            "consecutivePublicFails": self.state.consecutive_public_fails.load(Ordering::Acquire),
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
        assert_eq!(st["lastPublicProbeOk"], false);
        assert_eq!(st["lastPublicProbeMs"], 0);
        assert_eq!(st["consecutivePublicFails"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_m2_queue_wait_expiry_boundary() {
        assert!(!is_queue_wait_expired(0));
        assert!(!is_queue_wait_expired(7_999));
        assert!(!is_queue_wait_expired(8_000));
        assert!(is_queue_wait_expired(8_001));
    }

    #[test]
    fn test_m15_single_instance_funnel_guard_logic() {
        assert!(is_pet_mcp_health_response(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true,\"server\":\"antigravity-pet-assistant\"}"
        ));
        assert!(!is_pet_mcp_health_response("HTTP/1.1 200 OK\r\n\r\n{\"ok\":true,\"server\":\"other\"}"));
        assert!(!is_pet_mcp_health_response("HTTP/1.1 503 Service Unavailable\r\n\r\n"));
        assert!(should_start_tunnel_warmup(false, false));
        assert!(should_start_tunnel_warmup(false, true));
        assert!(should_start_tunnel_warmup(true, false));
        assert!(!should_start_tunnel_warmup(true, true));
    }

    #[test]
    fn test_m21_health_public_vs_detail_requires_auth_and_sets_request_id() {
        let free_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_health_detail_{}",
            crate::core::assistant::new_id("hd")
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
        let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
        let (tx, _rx) = mpsc::channel();
        let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
        let port = srv.state.bound_port.load(Ordering::Relaxed);

        let send_raw = |raw_req: &str| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(raw_req.as_bytes()).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };

        // 1. Public /health stays 200 without auth and includes X-Request-Id.
        let r_pub = send_raw(&format!(
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r_pub.starts_with("HTTP/1.1 200"), "got: {r_pub}");
        assert!(r_pub.contains("X-Request-Id: r0"), "missing X-Request-Id: {r_pub}");
        assert!(r_pub.contains("antigravity-pet-assistant"));

        // 2. /health?detail=1 MUST return 401 without token even from 127.0.0.1.
        let r_unauth = send_raw(&format!(
            "GET /health?detail=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r_unauth.starts_with("HTTP/1.1 401"), "expected 401, got: {r_unauth}");

        // 3. /health?detail=1 with valid Bearer token returns 200 with structured telemetry.
        let r_auth = send_raw(&format!(
            "GET /health?detail=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r_auth.starts_with("HTTP/1.1 200"), "expected 200, got: {r_auth}");
        assert!(r_auth.contains("\"workerPoolSize\":48"), "missing workerPoolSize: {r_auth}");
        assert!(r_auth.contains("\"recentRequests\":["), "missing recentRequests: {r_auth}");

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
