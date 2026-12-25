use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};
use tiny_http::{Request, Server};

use crate::core::assistant::{
    format_epoch_hm_dm, now_epoch_f64, random_urlsafe_token, AssistantStore, DEFAULT_MCP_PORT,
};

use super::http_router::handle_http_request;
use super::oauth::parse_query_params;
use super::rate_limit::{
    ToolRateLimiter, MAX_CMDS_PER_CHAT_PER_MIN, MAX_CONCURRENT_CHATS, MAX_GLOBAL_CMDS_PER_MIN,
};
use super::tools::{mcp_tools_schema, McpPetCommand};
use super::tunnels::PublicTunnelManager;
use super::{lock_mutex, ActiveJobSnapshot, McpState, ToolActivityEntry, MAX_RECENT_LOGS, OAUTH_CSRF_TTL_SEC, WORKER_POOL_SIZE};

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

fn normalize_activity_status(verdict: &str) -> &'static str {
    match verdict.trim().to_ascii_lowercase().as_str() {
        "ok" | "allowed" => "ok",
        "approval_required" => "approval_required",
        "denied" | "blocked" => "denied",
        _ => "error",
    }
}

impl McpState {
    pub(super) fn issue_csrf(&self) -> String {
        let now = now_epoch_f64();
        let nonce = random_urlsafe_token(20);
        let mut g = lock_mutex(&self.csrf_nonces);
        g.retain(|_, exp| *exp > now);
        g.insert(nonce.clone(), now + OAUTH_CSRF_TTL_SEC);
        nonce
    }

    pub(super) fn consume_csrf(&self, nonce: &str) -> bool {
        let now = now_epoch_f64();
        lock_mutex(&self.csrf_nonces).remove(nonce.trim()).is_some_and(|exp| exp > now)
    }

    pub(super) fn extract_query_key(query_str: &str) -> Option<String> {
        if query_str.is_empty() {
            return None;
        }
        parse_query_params(query_str)
            .remove("key")
            .filter(|k| !k.trim().is_empty())
    }

    pub(super) fn bump_status_seq(&self) {
        self.status_seq.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn verify_request_token(&self, req: &Request, query_str: &str) -> Option<Vec<String>> {
        let mut cand = String::new();
        for h in req.headers() {
            if h.field.equiv("Authorization") {
                let val = h.value.as_str().trim();
                if val.len() > 7 && val[..7].eq_ignore_ascii_case("bearer ") {
                    cand = val[7..].trim().to_string();
                    break;
                }
            } else if h.field.equiv("X-API-Key") && cand.is_empty() {
                cand = h.value.as_str().trim().to_string();
            }
        }
        if !cand.is_empty() {
            if let Some(scopes) = self.store.verify_bearer_token(&cand) {
                return Some(scopes);
            }
        }
        if let Some(k) = Self::extract_query_key(query_str) {
            if self.store.verify_url_key(&k) {
                return Some(vec!["pet:read".into(), "pet:write".into()]);
            }
        }
        None
    }

    pub(super) fn record_access_log(&self, method: &str, raw_url: &str, status: u16) {
        let masked = match raw_url.split_once('?') {
            Some((path, qs)) => {
                let masked_qs: Vec<String> = qs
                    .split('&')
                    .map(|part| {
                        if part.starts_with("key=") {
                            "key=***".to_string()
                        } else {
                            part.to_string()
                        }
                    })
                    .collect();
                format!("{}?{}", path, masked_qs.join("&"))
            }
            None => raw_url.to_string(),
        };
        let ts = format_epoch_hm_dm(now_epoch_f64());
        let line = format!("[{}] {} {} -> {}", ts, method, masked, status);
        let mut g = lock_mutex(&self.access_logs);
        if g.len() >= 40 {
            g.pop_front();
        }
        g.push_back(line);
        self.bump_status_seq();
    }

    pub(super) fn record_tool_log(&self, tool: &str, target: &str, verdict: &str) {
        self.record_tool_activity(tool, target, verdict, 0, 1, 0);
    }

    pub(super) fn record_tool_activity(
        &self,
        tool: &str,
        target: &str,
        verdict: &str,
        duration_ms: u64,
        api_calls: u32,
        truncated_bytes: usize,
    ) {
        let ts = format_epoch_hm_dm(now_epoch_f64());
        let clean_target = target.trim();
        let truncated_target = if let Some((idx, _)) = clean_target.char_indices().nth(64) {
            let cut = clean_target
                .char_indices()
                .nth(61)
                .map(|(i, _)| i)
                .unwrap_or(idx);
            format!("{}...", &clean_target[..cut])
        } else {
            clean_target.to_string()
        };
        let entry = ToolActivityEntry {
            ts,
            tool: tool.to_string(),
            target: truncated_target,
            verdict: verdict.to_string(),
            duration_ms,
            api_calls,
            truncated_bytes,
            status: normalize_activity_status(verdict).to_string(),
        };
        let mut g = lock_mutex(&self.tool_logs);
        while g.len() >= MAX_RECENT_LOGS {
            g.pop_front();
        }
        g.push_back(entry);
        self.bump_status_seq();
    }

    /// Queue a JSON-RPC notification for all connected SSE streams (cap 64) and wake them.
    pub(super) fn push_sse_event(&self, event_name: &str, payload: Value) {
        let frame = json!({ "jsonrpc": "2.0", "method": event_name, "params": payload });
        let seq = self.sse_event_seq.fetch_add(1, Ordering::AcqRel) + 1;
        {
            let mut q = lock_mutex(&self.sse_events);
            while q.len() >= 64 {
                q.pop_front();
            }
            q.push_back((seq, frame.to_string()));
        }
        let _g = lock_mutex(&self.sse_wake_lock);
        self.sse_wake_cv.notify_all();
    }

    pub(super) fn desktop_ctrl(&self) -> Option<Arc<crate::core::desktop_control::DesktopController>> {
        lock_mutex(&self.desktop_ctl).clone()
    }

    #[cfg(test)]
    pub(super) fn new_for_test(store: Arc<AssistantStore>, cmd_tx: mpsc::Sender<McpPetCommand>) -> Self {
        let status_seq = Arc::new(AtomicU64::new(1));
        Self {
            tunnel: PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq)),
            store,
            cmd_tx,
            pet_status: Mutex::new(json!({ "petId": "amiya" })),
            pet_catalog: Mutex::new(json!([])),
            csrf_nonces: Mutex::new(HashMap::new()),
            active_sessions: Mutex::new(HashMap::new()),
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
            bound_port: AtomicU16::new(DEFAULT_MCP_PORT),
            running: AtomicBool::new(false),
            status_seq,
            call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_inflight: Arc::new(AtomicUsize::new(0)),
            ws_search_inflight: AtomicUsize::new(0),
            job_manager: Arc::new(super::workspace_tools::JobManager::new()),
            last_tool_name: Mutex::new(String::new()),
            last_call_at: Mutex::new(0.0),
            server_ref: Mutex::new(None),
            stop_flag: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }
    }
}

// ---------- Public Handle ----------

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
            server_ref: Mutex::new(None), stop_flag: AtomicBool::new(false), threads: Mutex::new(Vec::new()),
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
        rx_w: Arc<Mutex<mpsc::Receiver<Request>>>,
        st_w: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name(format!("PetMcpWorker-{}", idx))
            .spawn(move || loop {
                let Some(req) = lock_mutex(&rx_w).recv().ok() else { break };
                if st_w.stop_flag.load(Ordering::Relaxed) { break; }
                if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_http_request(req, &st_w);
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
        srv_arc: Arc<Server>,
        tx: mpsc::SyncSender<Request>,
        st_acc: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        thread::Builder::new()
            .name("PetMcpAcceptor".into())
            .spawn(move || {
                for req in srv_arc.incoming_requests() {
                    if st_acc.stop_flag.load(Ordering::Relaxed) || tx.send(req).is_err() { break; }
                }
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
            if let Ok(srv) = Server::http(("127.0.0.1", pref_port)) {
                bound = Some(srv);
                break;
            }
            if attempt < 14 {
                thread::sleep(Duration::from_millis(100));
            }
        }
        let srv = match bound {
            Some(s) => s,
            None => {
                let Ok(s) = Server::http(("127.0.0.1", 0)) else {
                    self.state.running.store(false, Ordering::SeqCst);
                    crate::core::record_diagnostic(
                        "mcp",
                        &format!("failed to bind preferred port {pref_port} and fallback 127.0.0.1:0"),
                    );
                    return false;
                };
                let fb_port = s.server_addr().to_ip().map(|a| a.port()).unwrap_or(0);
                crate::core::record_diagnostic(
                    "mcp",
                    &format!("preferred port {pref_port} unavailable; fell back to 127.0.0.1:{fb_port}"),
                );
                s
            }
        };
        let actual_port = srv.server_addr().to_ip().map(|a| a.port()).unwrap_or(pref_port);
        let srv_arc = Arc::new(srv);

        self.state.stop_flag.store(false, Ordering::SeqCst);
        self.state.bound_port.store(actual_port, Ordering::SeqCst);
        self.state.running.store(true, Ordering::SeqCst);
        *lock_mutex(&self.state.server_ref) = Some(Arc::clone(&srv_arc));

        let (tx, rx) = mpsc::sync_channel::<Request>(512);
        let rx_arc = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(WORKER_POOL_SIZE + 1);
        for i in 0..WORKER_POOL_SIZE {
            if let Some(jh) = Self::spawn_mcp_worker(i, Arc::clone(&rx_arc), Arc::clone(&self.state)) {
                handles.push(jh);
            }
        }
        if let Some(jh) = Self::spawn_mcp_acceptor(srv_arc, tx, Arc::clone(&self.state)) {
            handles.push(jh);
        }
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

    pub fn set_tunnel_provider(&self, provider: &str) {
        if provider.eq_ignore_ascii_case("cloudflared") {
            self.state.tunnel.clear_tailscale_intent();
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

    #[allow(dead_code)]
    pub fn active_jobs(&self) -> Vec<ActiveJobSnapshot> {
        self.state.job_manager.active_jobs_snapshot()
    }

    #[allow(dead_code)]
    pub fn request_cancel_job(&self, job_id: &str) -> bool {
        self.state.job_manager.request_cancel_job(job_id)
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
        let compact_tools = cfg.get("mcpCompactTools").and_then(|v| v.as_bool()).unwrap_or(false);
        let tools_val = mcp_tools_schema(compact_tools);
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
            "compactTools": compact_tools,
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

    fn shutdown_listener(&self) {
        self.state.stop_flag.store(true, Ordering::SeqCst);
        self.state.running.store(false, Ordering::SeqCst);
        self.state.sse_wake_cv.notify_all();
        self.state.tunnel.shutdown_watchdog();
        if let Some(srv) = lock_mutex(&self.state.server_ref).take() { srv.unblock(); }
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
}
