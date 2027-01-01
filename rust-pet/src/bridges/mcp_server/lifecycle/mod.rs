mod control_ops;
pub(super) mod state_ops;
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

pub(super) fn is_funnel_proxied_header(funnel_hdr: &str) -> bool {
    !funnel_hdr.trim().is_empty()
}

pub(super) fn should_allow_keep_alive(
    req_idx: usize,
    max_requests: usize,
    stopping: bool,
    pool_saturated: bool,
) -> bool {
    !stopping && req_idx + 1 < max_requests && !pool_saturated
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
    ToolRateLimiter,
};
use super::McpPetCommand;
use super::tunnels::PublicTunnelManager;
use super::{lock_mutex, ActiveJobSnapshot, McpState, WORKER_POOL_SIZE};

static ACTIVE_JOB_MANAGER: OnceLock<Mutex<Option<Arc<super::workspace_tools::JobManager>>>> = OnceLock::new();

fn active_job_mgr_slot() -> &'static Mutex<Option<Arc<super::workspace_tools::JobManager>>> {
    ACTIVE_JOB_MANAGER.get_or_init(|| Mutex::new(None))
}

#[allow(dead_code)]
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
        let _ = store.ensure_current_auth_epoch();
        let persisted_sessions = store.load_mcp_sessions();
        let persisted_revoked = store.load_revoked_mcp_sessions();
        let session_epochs: HashMap<String, u64> = persisted_sessions
            .keys()
            .map(|k| (k.clone(), crate::core::assistant::CURRENT_AUTH_EPOCH))
            .collect();
        let mut init_sec = super::SessionSecurityState::new(persisted_sessions, session_epochs);
        init_sec.revoked_sessions = persisted_revoked;
        let state = Arc::new(McpState {
            store, cmd_tx, pet_status: Mutex::new(initial_pet_status), pet_catalog: Mutex::new(Arc::new(json!([]))), tunnel,
            csrf_nonces: Mutex::new(HashMap::new()),
            session_security: std::sync::RwLock::new(init_sec),
            auth_fail_state: Mutex::new(HashMap::new()),
            register_timestamps: Mutex::new(VecDeque::new()),
            authorize_timestamps: Mutex::new(VecDeque::new()),
            token_timestamps: Mutex::new(VecDeque::new()),
            tool_rate_limiter: Mutex::new(ToolRateLimiter::default()),
            session_inflight: Mutex::new(HashMap::new()),
            sse_streams: AtomicUsize::new(0),
            sse_wake_lock: Mutex::new(()),
            sse_wake_cv: Condvar::new(),
            connectivity_signal: super::tunnels::net_watch::ConnectivitySignal::new(),
            sse_events: Mutex::new(VecDeque::new()),
            sse_event_seq: AtomicU64::new(0),
            desktop_ctl: Mutex::new(None),
            access_logs: Mutex::new(VecDeque::with_capacity(40)),
            tool_logs: Mutex::new(VecDeque::with_capacity(40)),
            rpc_latency_ms: Mutex::new(VecDeque::with_capacity(super::MAX_RPC_LATENCY_SAMPLES)),
            bound_port: AtomicU16::new(0),
            running: AtomicBool::new(false), status_seq, last_log_seq_bump_ms: AtomicU64::new(0), call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_write_inflight: Arc::new(AtomicUsize::new(0)),
            rejected_busy_total: AtomicU64::new(0),
            spill_store: super::code_mode::spill::SpillStore::new(),
            ws_search_inflight: AtomicUsize::new(0),
            job_manager: Arc::new(super::workspace_tools::JobManager::new()),
            approval_broker: Arc::new(super::workspace_tools::approval_broker::ApprovalBroker::new()),
            cancelled_requests: Mutex::new(VecDeque::new()),
            last_tool_name: Mutex::new(String::new()), last_call_at: Mutex::new(0.0),
            last_activity_secs: AtomicU64::new(crate::core::assistant::now_epoch_f64().max(0.0) as u64),
            started_at: super::monotonic_origin(),
            last_activity_mono_secs: AtomicU64::new(1),
            last_public_probe_ok,
            last_public_probe_ms: AtomicU64::new(0),
            consecutive_public_fails: AtomicU32::new(0),
            last_public_probe_error: Mutex::new(String::new()),
            last_public_probe_ip: Mutex::new(String::new()),
            fast_probe_gen: AtomicU64::new(1),
            req_id_seq: AtomicU64::new(0),
            structured_logs: Mutex::new(VecDeque::with_capacity(http_transport::MAX_STRUCTURED_LOGS)),
            trace_ring: Mutex::new(http_transport::TraceRing::new()),
            last_self_test: Mutex::new(String::new()),
            self_test_inflight: AtomicBool::new(false),
            bound_addr: Mutex::new(None), worker_pool: Mutex::new(None), acceptor_thread: Mutex::new(None),
            stop_flag: AtomicBool::new(false), threads: Mutex::new(Vec::new()),
        });
        *lock_mutex(active_job_mgr_slot()) = Some(Arc::clone(&state.job_manager));
        let handle = Self { state };
        if start_listener_now {
            handle.spawn_listener();
        }
        handle
    }

    fn handle_worker_conn(
        idx: usize,
        mut stream: TcpStream,
        enqueued_at: Instant,
        st_w: &Arc<McpState>,
        pool_saturated: &AtomicBool,
    ) {
        if st_w.stop_flag.load(Ordering::Acquire) {
            return;
        }
        let wait_ms = enqueued_at.elapsed().as_millis() as u64;
        if is_queue_wait_expired(wait_ms) {
            http_transport::send_busy_503_with_trace(
                &mut stream,
                st_w,
                "Server busy: request queue timeout",
                "queue_timeout",
            );
            return;
        }
        if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut cur = stream;
            for req_idx in 0..http_transport::KEEP_ALIVE_MAX_REQUESTS {
                http_transport::reset_active_trace();
                let res = if req_idx == 0 {
                    http_transport::read_request(cur, route_max_body_bytes)
                } else {
                    http_transport::read_request_keep_alive_cancellable(
                        cur,
                        http_transport::KEEP_ALIVE_IDLE_TIMEOUT,
                        true,
                        Some(&st_w.stop_flag),
                        route_max_body_bytes,
                    )
                };
                match res {
                    Ok(mut req) => {
                        let is_funnel_req = is_funnel_proxied_header(&req.header("Tailscale-Funnel-Request"));
                        let allow_ka = should_allow_keep_alive(
                            req_idx,
                            http_transport::KEEP_ALIVE_MAX_REQUESTS,
                            st_w.stop_flag.load(Ordering::Acquire),
                            pool_saturated.load(Ordering::Acquire) || is_funnel_req,
                        );
                        req.set_server_allows_keep_alive(allow_ka);
                        match handle_http_request(req, st_w) {
                            Some(next_stream) => cur = next_stream,
                            None => break,
                        }
                    }
                    Err(_) => {
                        let span = http_transport::take_active_trace();
                        if span.transport_err.is_some() { st_w.record_trace_span(span); }
                        break;
                    }
                }
            }
        })) {
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            crate::core::record_diagnostic("mcp", &format!("worker-{idx} panicked: {msg}"));
        }
    }

    fn spawn_mcp_acceptor(
        listener: TcpListener,
        pool: Arc<http_transport::worker_pool::DynamicWorkerPool<(TcpStream, Instant)>>,
        st_acc: Arc<McpState>,
    ) -> Option<JoinHandle<()>> {
        use http_transport::worker_pool::SubmitError;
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
                            match pool.try_submit((stream, Instant::now())) {
                                Ok(()) => {}
                                Err(SubmitError::Full((mut s, _))) => {
                                    http_transport::send_busy_503_fast(&mut s, &st_acc, "Server busy", "queue_full");
                                }
                                Err(SubmitError::Closed(_)) => break,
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
                pool.close_with(|(mut s, _)| {
                    http_transport::send_busy_503_fast(&mut s, &st_acc, "Server shutting down", "server_shutdown");
                });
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

    fn finish_listener_startup(state: &Arc<McpState>, listener: TcpListener, pref_port: u16, existing_pet: bool) {
        if state.stop_flag.load(Ordering::Acquire) {
            state.bound_port.store(0, Ordering::SeqCst);
            *lock_mutex(&state.bound_addr) = None;
            state.running.store(false, Ordering::SeqCst);
            return;
        }
        let actual_addr = listener.local_addr().unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], pref_port)));
        let actual_port = actual_addr.port();
        state.bound_port.store(actual_port, Ordering::SeqCst);
        state.running.store(true, Ordering::SeqCst);
        *lock_mutex(&state.bound_addr) = Some(actual_addr);
        let st_pool = Arc::clone(state);
        let pool_cfg = http_transport::worker_pool::PoolConfig {
            core_workers: http_transport::worker_pool::CORE_WORKERS,
            max_workers: WORKER_POOL_SIZE,
            queue_capacity: ACCEPT_QUEUE_CAPACITY,
            stack_size_bytes: WORKER_STACK_BYTES,
            overflow_idle_timeout: Duration::from_secs(http_transport::worker_pool::OVERFLOW_IDLE_TIMEOUT_SECS),
            thread_name_prefix: "PetMcpWorker",
        };
        let pool_sat = Arc::new(AtomicBool::new(false));
        let pool_sat_w = Arc::clone(&pool_sat);
        let (pool, mut handles) = http_transport::worker_pool::DynamicWorkerPool::start_with_saturated_flag(
            pool_cfg,
            pool_sat,
            Arc::new(move |idx, (stream, enqueued_at)| Self::handle_worker_conn(idx, stream, enqueued_at, &st_pool, &pool_sat_w)),
        );
        state.note_mcp_activity();
        if let Some(kw) = super::tunnels::keep_warm::spawn_keep_warm_watchdog(Arc::clone(state), super::tunnels::reconnect::spawn_tunnel_self_heal, |st| { let _ = super::http_router::sessions::prune_dead_sessions_at(st, crate::core::assistant::now_epoch_f64(), crate::core::assistant::CURRENT_AUTH_EPOCH, false); let _ = st.approval_broker.expire_paused(); }) {
            handles.push(kw);
        }
        if state.stop_flag.load(Ordering::Acquire) {
            pool.close_with(|(mut s, _)| http_transport::send_busy_503_fast(&mut s, state, "Server shutting down", "server_shutdown"));
            for h in handles { let _ = h.join(); }
            state.bound_port.store(0, Ordering::SeqCst);
            *lock_mutex(&state.bound_addr) = None;
            state.running.store(false, Ordering::SeqCst);
            return;
        }
        *lock_mutex(&state.worker_pool) = Some(Arc::clone(&pool));
        *lock_mutex(&state.acceptor_thread) = Self::spawn_mcp_acceptor(listener, pool, Arc::clone(state));
        lock_mutex(&state.threads).extend(handles);
        state.bump_status_seq();
        let fell_back = actual_port != pref_port;
        if should_start_tunnel_warmup(fell_back, existing_pet) {
            state.tunnel.warmup(actual_port, fell_back);
        } else {
            crate::core::record_diagnostic("mcp", &format!("port {pref_port} owned by another instance; skipping tunnel warmup"));
        }
    }

    fn spawn_listener(&self) -> bool {
        self.state.stop_flag.store(false, Ordering::SeqCst);
        let pref_port = self.state.store.get_mcp_config().get("port").and_then(|v| v.as_u64()).unwrap_or(DEFAULT_MCP_PORT as u64) as u16;
        let is_handoff = std::env::args().any(|a| a == "--elevated-handoff" || a == "--deelevated-handoff");
        let mut initial_bind = TcpListener::bind(("127.0.0.1", pref_port));
        if is_handoff {
            for _ in 0..5 {
                match &initial_bind {
                    Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                        thread::sleep(Duration::from_millis(100));
                        initial_bind = TcpListener::bind(("127.0.0.1", pref_port));
                    }
                    _ => break,
                }
            }
        }
        if let Ok(listener) = initial_bind {
            Self::finish_listener_startup(&self.state, listener, pref_port, false);
            return true;
        }
        // B2-#37: Move bind-port retry loop (up to ~4s) off caller thread onto background thread.
        let st = Arc::clone(&self.state);
        let binder = thread::Builder::new().name("PetMcpBinder".into()).stack_size(256 * 1024).spawn(move || {
            let mut bound = None;
            for _ in 0..39 {
                if st.stop_flag.load(Ordering::Acquire) { st.running.store(false, Ordering::SeqCst); return; }
                thread::sleep(Duration::from_millis(100));
                if let Ok(l) = TcpListener::bind(("127.0.0.1", pref_port)) { bound = Some(l); break; }
            }
            let mut existing_pet = false;
            let listener = match bound {
                Some(l) => l,
                None => {
                    existing_pet = probe_existing_pet_mcp_instance(pref_port);
                    let Ok(l) = TcpListener::bind(("127.0.0.1", 0)) else {
                        st.running.store(false, Ordering::SeqCst);
                        crate::core::record_diagnostic("mcp", &format!("failed to bind {pref_port} and fallback 127.0.0.1:0"));
                        return;
                    };
                    let fb = l.local_addr().map(|a| a.port()).unwrap_or(0);
                    crate::core::record_diagnostic("mcp", &format!("port {pref_port} busy (existing={existing_pet}); fell back to 127.0.0.1:{fb}"));
                    l
                }
            };
            if !st.stop_flag.load(Ordering::Acquire) {
                Self::finish_listener_startup(&st, listener, pref_port, existing_pet);
            }
        });
        match binder {
            Ok(h) => { lock_mutex(&self.state.threads).push(h); true }
            Err(_) => false,
        }
    }

    pub(super) fn shutdown_listener(&self) {
        self.state.stop_flag.store(true, Ordering::SeqCst);
        self.state.running.store(false, Ordering::SeqCst);
        {
            let _g = lock_mutex(&self.state.sse_wake_lock);
            self.state.sse_wake_cv.notify_all();
        }
        self.state.wake_keep_warm();
        self.state.tunnel.shutdown_watchdog();
        // Wake blocking TcpListener::accept() on Windows via dummy self-connect,
        // then join acceptor FIRST so TcpListener & tx drop before waiting on workers.
        if let Some(addr) = lock_mutex(&self.state.bound_addr).take() {
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(250));
        }
        if let Some(acc) = lock_mutex(&self.state.acceptor_thread).take() {
            let _ = acc.join();
        }
        *lock_mutex(&self.state.worker_pool) = None;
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

    /// Wave 16D (SP-2): Idempotently stops the local MCP listener while keeping Tailscale Funnel alive.
    pub fn shutdown_listener_preserve_tunnel(&self) {
        if self.state.bound_port.load(Ordering::Acquire) == 0 && !self.state.running.load(Ordering::Acquire) {
            return;
        }
        self.state.approval_broker.cancel_all();
        self.state.job_manager.cancel_all();
        self.shutdown_listener();
    }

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
mod tests;
#[cfg(test)]
mod lifecycle_16d_tests {
    use super::*;
    #[test]
    fn test_16d_shutdown_listener_preserve_tunnel_idempotent() {
        let dir = std::env::temp_dir().join(format!("rust_pet_16d_lc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let handle = McpServerHandle::start_with_enabled(store, dir.clone(), tx, json!({}), false);
        handle.shutdown_listener_preserve_tunnel();
        handle.shutdown_listener_preserve_tunnel();
        assert!(!handle.is_running());
        assert_eq!(handle.bound_port(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
