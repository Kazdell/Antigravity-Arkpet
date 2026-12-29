//! Unified resource guard & concurrency ceilings for Code Mode execution (Sub-Plan 13C).
//!
//! Consolidates the former `CodeExecSlotGuard` into a single `ScriptExecutionPermit`
//! (zero duplicate counters) and owns structured `BUSY_RETRY` response helpers so
//! `http_router.rs` and `lifecycle.rs` stay compact.

use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Value};

use super::spill::MAX_SPILL_BYTES_TOTAL;
use super::super::{McpState, MAX_CONCURRENT_READ_EXEC};

/// Unified cap matching the existing Read-lane ceiling on the 48-worker pool,
/// preserving headroom for `mcp_search`, SSE streams, `/health`, and cancellation.
pub(super) const MAX_INFLIGHT_SCRIPTS: usize = MAX_CONCURRENT_READ_EXEC;

/// Hard input ceiling for JS source passed to `boa_engine`.
pub(super) const MAX_SCRIPT_SOURCE_BYTES: usize = 64 * 1024;

/// Structured JSON-RPC error code for temporary script-slot saturation.
pub(super) const BUSY_RETRY_RPC_CODE: i64 = -32008;
pub(super) const BUSY_RETRY_ERROR_CODE: &str = "BUSY_RETRY";
pub(super) const BUSY_RETRY_AFTER_MS: u64 = 500;
pub(crate) const BUSY_RETRY_AFTER_SECS_STR: &str = "1";

/// RAII execution permit backed by an atomic inflight counter.
/// Releases its slot automatically on normal return, error return, or unwind.
pub(crate) struct ScriptExecutionPermit<'a>(&'a AtomicUsize);

impl<'a> ScriptExecutionPermit<'a> {
    pub(super) fn try_acquire(counter: &'a AtomicUsize, limit: usize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= limit {
                return None;
            }
            match counter.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self(counter)),
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for ScriptExecutionPermit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Tool-level payload returned by `tool_mcp_execute` when all permits are busy.
pub(super) fn busy_retry_tool_payload() -> Value {
    json!({
        "ok": false,
        "code": BUSY_RETRY_ERROR_CODE,
        "error_code": BUSY_RETRY_ERROR_CODE,
        "retry_after_ms": BUSY_RETRY_AFTER_MS,
        "error": format!("MAX_INFLIGHT_SCRIPTS ({MAX_INFLIGHT_SCRIPTS}) reached; retry shortly")
    })
}

/// JSON-RPC 2.0 error envelope emitted when `mcp_execute` hits `BUSY_RETRY`.
pub(super) fn busy_retry_jsonrpc(req_id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {
            "code": BUSY_RETRY_RPC_CODE,
            "message": "Server busy: max inflight scripts reached",
            "data": {
                "error_code": BUSY_RETRY_ERROR_CODE,
                "retry_after_ms": BUSY_RETRY_AFTER_MS
            }
        }
    })
}

/// Returns `true` if a JSON-RPC response (single or batch) carries `BUSY_RETRY` (`-32008`).
pub(crate) fn is_busy_retry_response(resp: Option<&Value>) -> bool {
    let Some(val) = resp else {
        return false;
    };
    if let Some(arr) = val.as_array() {
        return arr.iter().any(|item| is_busy_retry_response(Some(item)));
    }
    val.get("error")
        .and_then(|e| e.get("code"))
        .and_then(|v| v.as_i64())
        == Some(BUSY_RETRY_RPC_CODE)
}

/// Read-only snapshot exposed in `pet://mcp/diagnostics` under `resourceGuard`.
pub(super) fn resource_guard_snapshot(state: &McpState) -> Value {
    let mut snap = json!({
        "inflightScripts": state.code_exec_inflight.load(Ordering::Acquire),
        "maxInflightScripts": MAX_INFLIGHT_SCRIPTS,
        "rejectedBusyTotal": state.rejected_busy_total.load(Ordering::Relaxed),
        "spillBytes": state.spill_store.total_bytes(),
        "maxSpillBytes": MAX_SPILL_BYTES_TOTAL,
    });
    // Contract B (14P2 #15): Attach live DynamicWorkerPool stats when wired into McpState.
    if let Some(wp) = state.worker_pool_stats() {
        snap["workerPool"] = worker_pool_stats_json(wp);
    }
    snap
}

fn worker_pool_stats_json(wp: super::super::http_transport::worker_pool::WorkerPoolStats) -> Value {
    json!({
        "total": wp.total,
        "idle": wp.idle,
        "core": wp.core,
        "max": wp.max,
        "queued": wp.queued,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_13c_script_execution_permit_caps_and_releases_on_drop() {
        let counter = AtomicUsize::new(0);
        let p1 = ScriptExecutionPermit::try_acquire(&counter, 2);
        let p2 = ScriptExecutionPermit::try_acquire(&counter, 2);
        assert!(p1.is_some());
        assert!(p2.is_some());
        assert_eq!(counter.load(Ordering::Acquire), 2);

        // Third attempt fails fast when ceiling is reached.
        assert!(ScriptExecutionPermit::try_acquire(&counter, 2).is_none());

        drop(p1);
        assert_eq!(counter.load(Ordering::Acquire), 1);
        let p3 = ScriptExecutionPermit::try_acquire(&counter, 2);
        assert!(p3.is_some());
        assert_eq!(counter.load(Ordering::Acquire), 2);

        drop(p2);
        drop(p3);
        assert_eq!(counter.load(Ordering::Acquire), 0);
    }

    #[test]
    fn test_13c_busy_retry_envelope_and_detection() {
        let tool = busy_retry_tool_payload();
        assert_eq!(tool["ok"], false);
        assert_eq!(tool["error_code"], "BUSY_RETRY");
        assert_eq!(tool["retry_after_ms"], 500);

        let rpc = busy_retry_jsonrpc(json!(42));
        assert_eq!(rpc["error"]["code"], -32008);
        assert_eq!(rpc["error"]["data"]["error_code"], "BUSY_RETRY");
        assert_eq!(rpc["error"]["data"]["retry_after_ms"], 500);
        assert!(is_busy_retry_response(Some(&rpc)));

        let batch = json!([{"jsonrpc": "2.0", "id": 1, "result": {}}, rpc]);
        assert!(is_busy_retry_response(Some(&batch)));
        assert!(!is_busy_retry_response(Some(&json!({"jsonrpc": "2.0", "id": 1, "result": {}}))));
        assert!(!is_busy_retry_response(None));
    }

    #[test]
    fn test_14p2_15_worker_pool_stats_json_schema() {
        use super::super::super::http_transport::worker_pool::WorkerPoolStats;
        let v = worker_pool_stats_json(WorkerPoolStats {
            total: 12,
            idle: 8,
            core: 8,
            max: 48,
            queued: 2,
        });
        assert_eq!(v["total"], 12);
        assert_eq!(v["idle"], 8);
        assert_eq!(v["core"], 8);
        assert_eq!(v["max"], 48);
        assert_eq!(v["queued"], 2);
    }
}
