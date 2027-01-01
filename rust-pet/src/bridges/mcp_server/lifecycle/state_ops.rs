//! Phase C split: Test-only McpState::new_for_test factory extracted from bridges/mcp_server/mod.rs.
//! Keeping only #[cfg(test)] items here guarantees zero production module-cycle edges.

#[cfg(test)]
mod test_factory {
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize};
    use std::sync::{mpsc, Arc, Condvar, Mutex, RwLock};
    use serde_json::json;
    use crate::core::assistant::{AssistantStore, DEFAULT_MCP_PORT};
    use super::super::super::rate_limit::ToolRateLimiter;
    use super::super::super::tunnels::PublicTunnelManager;
    use super::super::super::{
        code_mode, http_transport, monotonic_origin, tunnels, workspace_tools, McpPetCommand,
        McpState, SessionSecurityState,
    };

    impl McpState {
    #[cfg(test)]
    pub(in crate::bridges::mcp_server) fn new_for_test(store: Arc<AssistantStore>, cmd_tx: mpsc::Sender<McpPetCommand>) -> Self {
        let status_seq = Arc::new(AtomicU64::new(1));
        let last_public_probe_ok = Arc::new(AtomicBool::new(false));
        Self {
            tunnel: PublicTunnelManager::new(Arc::clone(&store), Arc::clone(&status_seq), Arc::clone(&last_public_probe_ok)),
            store,
            cmd_tx,
            pet_status: Mutex::new(json!({ "petId": "amiya" })),
            pet_catalog: Mutex::new(Arc::new(json!([]))),
            csrf_nonces: Mutex::new(HashMap::new()),
            session_security: RwLock::new(SessionSecurityState::new(HashMap::new(), HashMap::new())),
            auth_fail_state: Mutex::new(HashMap::new()),
            register_timestamps: Mutex::new(VecDeque::new()),
            authorize_timestamps: Mutex::new(VecDeque::new()),
            token_timestamps: Mutex::new(VecDeque::new()),
            tool_rate_limiter: Mutex::new(ToolRateLimiter::default()),
            session_inflight: Mutex::new(HashMap::new()),
            sse_streams: AtomicUsize::new(0),
            sse_wake_lock: Mutex::new(()),
            sse_wake_cv: Condvar::new(),
            connectivity_signal: tunnels::net_watch::ConnectivitySignal::new(),
            sse_events: Mutex::new(VecDeque::new()),
            sse_event_seq: AtomicU64::new(0),
            desktop_ctl: Mutex::new(None),
            access_logs: Mutex::new(VecDeque::with_capacity(40)),
            tool_logs: Mutex::new(VecDeque::with_capacity(40)),
            rpc_latency_ms: Mutex::new(VecDeque::with_capacity(super::super::super::MAX_RPC_LATENCY_SAMPLES)),
            bound_port: AtomicU16::new(DEFAULT_MCP_PORT),
            running: AtomicBool::new(false),
            status_seq,
            last_log_seq_bump_ms: AtomicU64::new(0),
            call_count: AtomicU64::new(0),
            agy_ask_inflight: AtomicUsize::new(0),
            ws_cmd_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_inflight: Arc::new(AtomicUsize::new(0)),
            code_exec_write_inflight: Arc::new(AtomicUsize::new(0)),
            rejected_busy_total: AtomicU64::new(0),
            spill_store: code_mode::spill::SpillStore::new(),
            ws_search_inflight: AtomicUsize::new(0),
            job_manager: Arc::new(workspace_tools::JobManager::new()),
            approval_broker: Arc::new(workspace_tools::approval_broker::ApprovalBroker::new()),
            cancelled_requests: Mutex::new(VecDeque::new()),
            last_tool_name: Mutex::new(String::new()),
            last_call_at: Mutex::new(0.0),
            last_activity_secs: AtomicU64::new(0),
            started_at: monotonic_origin(),
            last_activity_mono_secs: AtomicU64::new(0),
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
            bound_addr: Mutex::new(None),
            worker_pool: Mutex::new(None),
            acceptor_thread: Mutex::new(None),
            stop_flag: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        }
    }
}
}
