//! Structured request telemetry, correlation IDs (M21), and latency tracing (13B).

use std::cell::RefCell;
use std::collections::VecDeque;

use serde::Serialize;
use serde_json::{json, Value};

pub const MAX_STRUCTURED_LOGS: usize = 200;
pub const MAX_TRACE_RING: usize = 128;
pub const MAX_TRACE_HIGHLIGHTS: usize = 10;
const SLOW_TRACE_THRESHOLD_US: u32 = 50_000;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StructuredRequestLog {
    pub req_id: String,
    pub method: String,
    pub path: String,
    pub http_status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rpc_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_err_kind: Option<String>,
    pub duration_ms: u64,
    pub session_prefix: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RequestTraceSpan {
    pub req_id: String,
    pub route: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub read_us: u32,
    pub parse_us: u32,
    pub auth_us: u32,
    pub exec_us: u32,
    pub boa_us: u32,
    pub os_tool_us: u32,
    pub write_us: u32,
    pub total_us: u32,
    pub status_code: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_err: Option<&'static str>,
}

thread_local! {
    static ACTIVE_TRACE: RefCell<RequestTraceSpan> = RefCell::new(RequestTraceSpan::default());
}

pub fn reset_active_trace() {
    ACTIVE_TRACE.with(|cell| {
        *cell.borrow_mut() = RequestTraceSpan::default();
    });
}

pub fn set_active_read_parse(read_us: u32, parse_us: u32) {
    ACTIVE_TRACE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.read_us = read_us;
        s.parse_us = parse_us;
    });
}

pub fn set_active_transport_err(err: &'static str) {
    ACTIVE_TRACE.with(|cell| {
        cell.borrow_mut().transport_err = Some(err);
    });
}

pub fn set_active_auth_us(auth_us: u32) {
    ACTIVE_TRACE.with(|cell| {
        cell.borrow_mut().auth_us = auth_us;
    });
}

pub fn set_active_tool_exec(tool_name: &str, exec_us: u32, boa_us: u32, os_tool_us: u32) {
    ACTIVE_TRACE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.tool_name = Some(tool_name.to_string());
        s.exec_us = exec_us;
        s.boa_us = boa_us;
        s.os_tool_us = os_tool_us;
    });
}

pub fn set_active_write_result(write_us: u32, transport_err: Option<&'static str>) {
    ACTIVE_TRACE.with(|cell| {
        let mut s = cell.borrow_mut();
        s.write_us = write_us;
        if let Some(e) = transport_err {
            s.transport_err = Some(e);
        }
    });
}

pub fn take_active_trace() -> RequestTraceSpan {
    ACTIVE_TRACE.with(|cell| std::mem::take(&mut *cell.borrow_mut()))
}

/// Separates `POST /mcp` (`"rpc_post"`) from `GET /mcp` SSE handshake (`"sse_stream"`)
/// so keep-alive SSE streams never pollute the RPC latency ring buffer (Sprint 1.5 + 3.1).
pub fn classify_mcp_latency_bucket(method: &str, path: &str) -> Option<&'static str> {
    let clean = path.split_once('?').map(|(p, _)| p).unwrap_or(path);
    if method.eq_ignore_ascii_case("POST") && matches!(clean, "/mcp" | "/mcp/" | "/") {
        Some("rpc_post")
    } else if method.eq_ignore_ascii_case("GET") && matches!(clean, "/mcp" | "/mcp/") {
        Some("sse_stream")
    } else {
        None
    }
}

pub fn classify_route_for_method(method: &str, path: &str) -> &'static str {
    let clean = path.split_once('?').map(|(p, _)| p).unwrap_or(path);
    if clean == "/mcp" || clean == "/mcp/" {
        "/mcp"
    } else if clean == "/" {
        if method.eq_ignore_ascii_case("POST") {
            "/mcp"
        } else {
            "/health"
        }
    } else if clean == "/health" {
        "/health"
    } else if clean.starts_with("/oauth/") {
        "/oauth"
    } else if clean.starts_with("/.well-known/") {
        "/.well-known"
    } else {
        "/other"
    }
}

#[cfg(test)]
pub fn classify_route(path: &str) -> &'static str {
    classify_route_for_method("GET", path)
}

/// Computes deterministic `(p50, p95, max)` percentiles in microseconds (nearest-rank).
pub fn summarize_percentiles(samples_us: &[u32]) -> (u32, u32, u32) {
    if samples_us.is_empty() {
        return (0, 0, 0);
    }
    let mut sorted = samples_us.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let rank = |p: usize| ((p * n).div_ceil(100)).saturating_sub(1).min(n - 1);
    (sorted[rank(50)], sorted[rank(95)], sorted[n - 1])
}

#[derive(Debug, Default)]
pub struct TraceRing {
    entries: VecDeque<RequestTraceSpan>,
    total_requests: u64,
    local_errors: u64,
    busy_rejects: u64,
    eof_drops: u64,
    last_req_us: u32,
}

impl TraceRing {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(MAX_TRACE_RING),
            total_requests: 0,
            local_errors: 0,
            busy_rejects: 0,
            eof_drops: 0,
            last_req_us: 0,
        }
    }

    pub fn push(&mut self, span: RequestTraceSpan) {
        if span.transport_err == Some("eof_before_headers") {
            self.eof_drops = self.eof_drops.saturating_add(1);
        } else {
            self.total_requests = self.total_requests.saturating_add(1);
            self.last_req_us = span.total_us;
            let is_busy = matches!(
                span.transport_err,
                Some("queue_timeout") | Some("queue_full") | Some("busy_retry")
            );
            if is_busy {
                self.busy_rejects = self.busy_rejects.saturating_add(1);
            } else if span.status_code >= 500 || span.transport_err.is_some() {
                self.local_errors = self.local_errors.saturating_add(1);
            }
        }
        while self.entries.len() >= MAX_TRACE_RING {
            self.entries.pop_front();
        }
        self.entries.push_back(span);
    }

    #[cfg(test)]
    pub fn total_requests(&self) -> u64 {
        self.total_requests
    }

    #[cfg(test)]
    pub fn local_errors(&self) -> u64 {
        self.local_errors
    }

    pub fn eof_drops(&self) -> u64 {
        self.eof_drops
    }

    pub fn last_req_us(&self) -> u32 {
        self.last_req_us
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn summary_json(&self) -> Value {
        let mut all_total = Vec::with_capacity(self.entries.len());
        let mut all_read = Vec::with_capacity(self.entries.len());
        let mut all_parse = Vec::with_capacity(self.entries.len());
        let mut all_auth = Vec::with_capacity(self.entries.len());
        let mut all_exec = Vec::with_capacity(self.entries.len());
        let mut all_boa = Vec::with_capacity(self.entries.len());
        let mut all_os_tool = Vec::with_capacity(self.entries.len());
        let mut all_write = Vec::with_capacity(self.entries.len());

        let mut mcp_total = Vec::new();
        let mut health_total = Vec::new();
        let mut oauth_total = Vec::new();

        for s in &self.entries {
            all_total.push(s.total_us);
            all_read.push(s.read_us);
            all_parse.push(s.parse_us);
            all_auth.push(s.auth_us);
            all_exec.push(s.exec_us);
            all_boa.push(s.boa_us);
            all_os_tool.push(s.os_tool_us);
            all_write.push(s.write_us);
            match s.route {
                "/mcp" => mcp_total.push(s.total_us),
                "/health" => health_total.push(s.total_us),
                "/oauth" => oauth_total.push(s.total_us),
                _ => {}
            }
        }

        let fmt_pct = |vals: &[u32]| {
            let (p50, p95, max) = summarize_percentiles(vals);
            json!({ "p50Us": p50, "p95Us": p95, "maxUs": max })
        };

        let highlights: Vec<Value> = self
            .entries
            .iter()
            .rev()
            .filter(|s| {
                let is_busy = matches!(
                    s.transport_err,
                    Some("queue_timeout") | Some("queue_full") | Some("busy_retry")
                );
                !is_busy
                    && (s.status_code >= 400
                        || s.transport_err.is_some()
                        || s.total_us >= SLOW_TRACE_THRESHOLD_US)
            })
            .take(MAX_TRACE_HIGHLIGHTS)
            .map(|s| {
                let mut safe = s.clone();
                safe.tool_name = safe
                    .tool_name
                    .map(|t| crate::core::redact_diagnostic_secrets(&t));
                json!(safe)
            })
            .collect();

        json!({
            "sampleCount": self.entries.len(),
            "totalRequests": self.total_requests,
            "localErrors": self.local_errors,
            "busyRejects": self.busy_rejects,
            "eofDrops": self.eof_drops,
            "lastReqUs": self.last_req_us,
            "total": fmt_pct(&all_total),
            "stages": {
                "read": fmt_pct(&all_read),
                "parse": fmt_pct(&all_parse),
                "auth": fmt_pct(&all_auth),
                "exec": fmt_pct(&all_exec),
                "boa": fmt_pct(&all_boa),
                "osTool": fmt_pct(&all_os_tool),
                "write": fmt_pct(&all_write),
            },
            "routes": {
                "/mcp": fmt_pct(&mcp_total),
                "/health": fmt_pct(&health_total),
                "/oauth": fmt_pct(&oauth_total),
            },
            "recentSlowOrErrors": highlights,
        })
    }
}

pub fn next_request_id(seq: u64) -> String {
    format!("r{seq:06x}")
}

pub fn session_prefix_of(session_id: &str) -> String {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        "__anon__".to_string()
    } else {
        trimmed.chars().take(12).collect()
    }
}

pub fn push_structured_log(ring: &mut VecDeque<StructuredRequestLog>, entry: StructuredRequestLog) {
    while ring.len() >= MAX_STRUCTURED_LOGS {
        ring.pop_front();
    }
    ring.push_back(entry);
}

pub fn extract_rpc_error_info(resp: Option<&Value>) -> (Option<i64>, Option<String>) {
    let Some(val) = resp else {
        return (None, None);
    };
    if let Some(arr) = val.as_array() {
        for item in arr {
            let info = extract_rpc_error_info(Some(item));
            if info.0.is_some() || info.1.is_some() {
                return info;
            }
        }
        return (None, None);
    }
    if let Some(err) = val.get("error") {
        let code = err.get("code").and_then(|v| v.as_i64());
        return (code, Some("jsonrpc_error".to_string()));
    }
    if val
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(|v| v.as_bool())
        == Some(true)
    {
        return (None, Some("tool_error".to_string()));
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_m21_ring_cap_200_request_id_and_rpc_error_extraction() {
        assert_eq!(next_request_id(1), "r000001");
        assert_eq!(next_request_id(255), "r0000ff");
        assert_eq!(session_prefix_of(""), "__anon__");
        assert_eq!(session_prefix_of("pet_1234567890abcdef"), "pet_12345678");

        let mut ring = VecDeque::new();
        for i in 1..=250u64 {
            push_structured_log(
                &mut ring,
                StructuredRequestLog {
                    req_id: next_request_id(i),
                    method: "POST".into(),
                    path: "/mcp".into(),
                    http_status: 200,
                    rpc_code: None,
                    tool_err_kind: None,
                    duration_ms: 5,
                    session_prefix: "__anon__".into(),
                },
            );
        }
        assert_eq!(ring.len(), MAX_STRUCTURED_LOGS);
        assert_eq!(ring.front().map(|e| e.req_id.as_str()), Some("r000033"));
        assert_eq!(ring.back().map(|e| e.req_id.as_str()), Some("r0000fa"));

        let rpc_err = json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad"}});
        assert_eq!(
            extract_rpc_error_info(Some(&rpc_err)),
            (Some(-32602), Some("jsonrpc_error".to_string()))
        );
        let tool_err = json!({"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[]}});
        assert_eq!(
            extract_rpc_error_info(Some(&tool_err)),
            (None, Some("tool_error".to_string()))
        );
        let ok_val = json!({"jsonrpc":"2.0","id":1,"result":{"content":[]}});
        assert_eq!(extract_rpc_error_info(Some(&ok_val)), (None, None));
    }

    #[test]
    fn test_13b_summarize_percentiles_empty_single_and_128() {
        assert_eq!(summarize_percentiles(&[]), (0, 0, 0));
        assert_eq!(summarize_percentiles(&[420]), (420, 420, 420));

        let samples: Vec<u32> = (1..=128).rev().collect();
        let (p50, p95, max) = summarize_percentiles(&samples);
        assert_eq!(p50, 64);
        assert_eq!(p95, 122);
        assert_eq!(max, 128);
    }

    #[test]
    fn test_13b_trace_ring_fifo_cap_128_and_counters() {
        let mut ring = TraceRing::new();
        for i in 1..=140u32 {
            ring.push(RequestTraceSpan {
                req_id: next_request_id(i as u64),
                route: classify_route(if i % 2 == 0 { "/mcp?x=1" } else { "/health?detail=1" }),
                total_us: i * 100,
                status_code: 200,
                ..RequestTraceSpan::default()
            });
        }
        assert_eq!(ring.len(), MAX_TRACE_RING);
        assert_eq!(ring.total_requests(), 140);
        assert_eq!(ring.last_req_us(), 14_000);
        assert_eq!(ring.eof_drops(), 0);
        assert_eq!(ring.local_errors(), 0);

        ring.push(RequestTraceSpan {
            req_id: "r_eof".into(),
            route: "/mcp",
            transport_err: Some("eof_before_headers"),
            ..RequestTraceSpan::default()
        });
        ring.push(RequestTraceSpan {
            req_id: "r_busy".into(),
            route: "/mcp",
            status_code: 503,
            transport_err: Some("queue_timeout"),
            ..RequestTraceSpan::default()
        });
        ring.push(RequestTraceSpan {
            req_id: "r_err".into(),
            route: "/mcp",
            status_code: 503,
            transport_err: Some("write_broken_pipe"),
            tool_name: Some("token=secret_1234567890".into()),
            ..RequestTraceSpan::default()
        });
        assert_eq!(ring.len(), MAX_TRACE_RING);
        assert_eq!(ring.eof_drops(), 1);
        assert_eq!(ring.local_errors(), 1);

        let summary = ring.summary_json();
        assert_eq!(summary["totalRequests"], 142);
        assert_eq!(summary["eofDrops"], 1);
        assert_eq!(summary["busyRejects"], 1);
        assert_eq!(summary["localErrors"], 1);
        let serialized = summary.to_string();
        assert!(!serialized.contains("secret_1234567890"));
        assert!(!serialized.contains("queue_timeout"));
    }
}
