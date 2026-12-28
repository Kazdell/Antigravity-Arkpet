use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::assistant::{
    now_epoch_f64, random_urlsafe_token, MAX_MCP_SESSIONS, MCP_SESSION_TTL_SEC,
};

use super::http_transport::{
    extract_rpc_error_info, get_header, is_valid_mcp_host, next_request_id, parse_query_params,
    read_bounded_body_with_limit, send_err, send_json, send_response, send_unauthorized,
    session_prefix_of, HttpRequest, StructuredRequestLog, MAX_BODY_BYTES, MAX_MCP_AUTH_BODY_BYTES,
};
use super::rate_limit::SessionInflightGuard;
use super::oauth::{
    handle_oauth_auth_server_metadata, handle_oauth_authorize_get,
    handle_oauth_authorize_post, handle_oauth_protected_resource, handle_oauth_register_post,
    handle_oauth_revoke_post, handle_oauth_token_post,
};
use super::sse::{spawn_mcp_sse_stream, SseSlotGuard};
use super::code_mode::handle_jsonrpc_with_session;
use super::{lock_mutex, McpState};

fn extra_allowed_origins(state: &McpState, origin_hdr: &str) -> Vec<String> {
    if origin_hdr.trim().is_empty() {
        return Vec::new();
    }
    state.store.allowed_origins()
}

const REVOKED_SESSION_TTL_SEC: f64 = 60.0;
const MAX_REVOKED_SESSIONS: usize = 64;

pub(super) fn validate_mcp_protocol_version(hdr: &str) -> Result<Option<&'static str>, &'static str> {
    match hdr.trim() {
        "" => Ok(None),
        "2025-11-25" => Ok(Some("2025-11-25")),
        "2025-06-18" => Ok(Some("2025-06-18")),
        "2025-03-26" => Ok(Some("2025-03-26")),
        "2024-11-05" => Ok(Some("2024-11-05")),
        _ => Err("Unsupported MCP-Protocol-Version"),
    }
}

pub(super) fn record_revoked_session_at(
    ring: &mut std::collections::VecDeque<(String, f64)>,
    sid: &str,
    now: f64,
) {
    ring.retain(|(_, ts)| now - *ts < REVOKED_SESSION_TTL_SEC);
    ring.retain(|(k, _)| k != sid);
    while ring.len() >= MAX_REVOKED_SESSIONS {
        ring.pop_front();
    }
    ring.push_back((sid.to_string(), now));
}

pub(super) fn is_session_revoked_at(
    ring: &mut std::collections::VecDeque<(String, f64)>,
    sid: &str,
    now: f64,
) -> bool {
    ring.retain(|(_, ts)| now - *ts < REVOKED_SESSION_TTL_SEC);
    ring.iter().any(|(k, _)| k == sid)
}

fn is_session_revoked(state: &McpState, sid: &str) -> bool {
    let mut ring = lock_mutex(&state.revoked_sessions);
    is_session_revoked_at(&mut ring, sid, now_epoch_f64())
}

fn is_mcp_path(path: &str) -> bool {
    path == "/mcp" || path == "/mcp/"
}

fn resolve_get_mcp_sse_session(state: &McpState, sess: &str) -> Result<(), (u16, &'static str)> {
    if sess.is_empty() || is_session_active(state, sess) {
        return Ok(());
    }
    if is_session_revoked(state, sess) {
        return Err((404, "Session not found or expired"));
    }
    if state.store.mcp_stateless_fallback() {
        if !is_valid_session_id(sess) {
            return Err((400, "Invalid Mcp-Session-Id"));
        }
        rehydrate_or_init_session(state, sess);
        Ok(())
    } else {
        Err((404, "Session not found or expired"))
    }
}

fn handle_get_head(
    req: HttpRequest,
    state: &Arc<McpState>,
    port: u16,
    path: &str,
    query_str: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>) {
    if path == "/" || path == "/health" {
        state.note_mcp_activity();
        let wants_detail = !query_str.is_empty()
            && parse_query_params(query_str)
                .get("detail")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if wants_detail {
            if state.verify_request_token(&req, query_str).is_none() {
                return (401, send_unauthorized(req, state, port, origin_hdr, extra_origins));
            }
            let detail = json!({
                "ok": true,
                "server": "antigravity-pet-assistant",
                "workerPoolSize": super::WORKER_POOL_SIZE,
                "activeSseStreams": state.sse_streams.load(Ordering::Relaxed),
                "codeExecInflight": state.code_exec_inflight.load(Ordering::Relaxed),
                "wsCmdInflight": state.ws_cmd_inflight.load(Ordering::Relaxed),
                "lastPublicProbeOk": state.last_public_probe_ok.load(Ordering::Relaxed),
                "lastPublicProbeMs": state.last_public_probe_ms.load(Ordering::Relaxed),
                "consecutivePublicFails": state.consecutive_public_fails.load(Ordering::Relaxed),
                "recentRequests": state.structured_logs_snapshot(),
            });
            let s = send_json(req, 200, &detail, origin_hdr, extra_origins, &[]);
            return (200, s);
        }
        let s = send_json(
            req,
            200,
            &json!({ "ok": true, "server": "antigravity-pet-assistant" }),
            origin_hdr,
            extra_origins,
            &[],
        );
        (200, s)
    } else if path == "/.well-known/oauth-protected-resource"
        || path.starts_with("/.well-known/oauth-protected-resource/")
    {
        (200, handle_oauth_protected_resource(req, state, port, origin_hdr, extra_origins))
    } else if path == "/.well-known/oauth-authorization-server"
        || path.starts_with("/.well-known/oauth-authorization-server/")
        || path == "/.well-known/openid-configuration"
        || path.starts_with("/.well-known/openid-configuration/")
    {
        (200, handle_oauth_auth_server_metadata(req, state, port, origin_hdr, extra_origins))
    } else if path == "/oauth/authorize" {
        state.note_mcp_activity();
        (200, handle_oauth_authorize_get(req, state, port, query_str, origin_hdr, extra_origins))
    } else if is_mcp_path(path) {
        if state.verify_request_token(&req, query_str).is_none() {
            return (401, send_unauthorized(req, state, port, origin_hdr, extra_origins));
        }
        let accepts_sse = get_header(&req, "Accept")
            .to_ascii_lowercase()
            .contains("text/event-stream");
        let proto_ver = match validate_mcp_protocol_version(&get_header(&req, "MCP-Protocol-Version")) {
            Ok(v) => v,
            Err(msg) => return (400, send_err(req, 400, msg, origin_hdr, extra_origins)),
        };
        if req.method().eq_ignore_ascii_case("GET") && accepts_sse {
            let sess = get_header(&req, "Mcp-Session-Id").trim().to_string();
            if let Err((st, msg)) = resolve_get_mcp_sse_session(state, &sess) {
                return (st, send_err(req, st, msg, origin_hdr, extra_origins));
            }
            let Some(guard) = SseSlotGuard::try_acquire(state) else {
                return (429, send_err(req, 429, "Too many concurrent SSE streams", origin_hdr, extra_origins));
            };
            spawn_mcp_sse_stream(
                req,
                Arc::clone(state),
                sess,
                guard,
                origin_hdr.to_string(),
                extra_origins.to_vec(),
                proto_ver,
            );
            (200, None)
        } else {
            (405, send_err(req, 405, "Use POST /mcp for JSON-RPC requests", origin_hdr, extra_origins))
        }
    } else {
        (404, send_err(req, 404, "Not found", origin_hdr, extra_origins))
    }
}

fn is_valid_session_id(sid: &str) -> bool {
    (1..=128).contains(&sid.len())
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_session_active(state: &McpState, sid: &str) -> bool {
    let now = now_epoch_f64();
    lock_mutex(&state.active_sessions)
        .get(sid)
        .is_some_and(|exp| *exp > now)
}

fn should_persist_session_refresh(prev_exp: Option<f64>, new_exp: f64) -> bool {
    prev_exp.is_none_or(|old_exp| new_exp - old_exp > super::SESSION_DISK_REFRESH_THROTTLE_SECS)
}

use super::touch_session_if_active;

fn rehydrate_or_init_session(state: &McpState, sid: &str) {
    let now = now_epoch_f64();
    let new_exp = now + MCP_SESSION_TTL_SEC;
    let mut active_sessions = lock_mutex(&state.active_sessions);
    let prev_exp = active_sessions.get(sid).copied();
    prune_and_insert_session(&mut active_sessions, sid, now);
    drop(active_sessions);
    if should_persist_session_refresh(prev_exp, new_exp) {
        state.store.record_mcp_session(sid);
    }
}

fn invalid_session_err(req_id: Value) -> (u16, Option<Value>, Option<String>) {
    let err = json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "error": { "code": -32600, "message": "Invalid Mcp-Session-Id" }
    });
    (400, Some(err), None)
}

pub(super) fn handle_post_mcp_body(
    state: &McpState,
    session_hdr: &str,
    body: &Value,
    scopes: &[String],
) -> (u16, Option<Value>, Option<String>) {
    let sess_trimmed = session_hdr.trim();
    if let Some(arr) = body.as_array() {
        let has_init = arr
            .iter()
            .any(|i| i.get("method").and_then(|v| v.as_str()) == Some("initialize"));
        let mut rehydrated_sid = None;
        if !has_init && !sess_trimmed.is_empty() && !touch_session_if_active(state, sess_trimmed) {
            if !is_session_revoked(state, sess_trimmed) && state.store.mcp_stateless_fallback() {
                if !is_valid_session_id(sess_trimmed) {
                    return invalid_session_err(Value::Null);
                }
                rehydrate_or_init_session(state, sess_trimmed);
                rehydrated_sid = Some(sess_trimmed.to_string());
            } else {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32001, "message": "Session not found or expired" }
                });
                return (404, Some(err), None);
            }
        }
        let init_sid = if has_init {
            if !sess_trimmed.is_empty() && !is_valid_session_id(sess_trimmed) {
                return invalid_session_err(Value::Null);
            }
            let sid = if sess_trimmed.is_empty() {
                format!("pet_{}", random_urlsafe_token(8))
            } else {
                sess_trimmed.to_string()
            };
            rehydrate_or_init_session(state, &sid);
            Some(sid)
        } else {
            None
        };
        let out_sid = init_sid.or(rehydrated_sid);
        let eff_sess = out_sid.as_deref().unwrap_or(sess_trimmed);
        let responses: Vec<Value> = arr
            .iter()
            .filter(|i| i.is_object())
            .filter_map(|i| handle_jsonrpc_with_session(state, i, scopes, eff_sess))
            .collect();
        if responses.is_empty() {
            return (202, None, out_sid);
        }
        return (200, Some(Value::Array(responses)), out_sid);
    }
    if !body.is_object() {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "Invalid Request" } });
        return (400, Some(err), None);
    }
    let is_init = body.get("method").and_then(|v| v.as_str()) == Some("initialize");
    let req_id = body.get("id").cloned().unwrap_or(Value::Null);
    let mut rehydrated_sid = None;
    if !is_init && !sess_trimmed.is_empty() && !touch_session_if_active(state, sess_trimmed) {
        if !is_session_revoked(state, sess_trimmed) && state.store.mcp_stateless_fallback() {
            if !is_valid_session_id(sess_trimmed) {
                return invalid_session_err(req_id);
            }
            rehydrate_or_init_session(state, sess_trimmed);
            rehydrated_sid = Some(sess_trimmed.to_string());
        } else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32001, "message": "Session not found or expired" }
            });
            return (404, Some(err), None);
        }
    }
    let sess_id = if is_init {
        if !sess_trimmed.is_empty() && !is_valid_session_id(sess_trimmed) {
            return invalid_session_err(req_id);
        }
        let sid = if sess_trimmed.is_empty() {
            format!("pet_{}", random_urlsafe_token(8))
        } else {
            sess_trimmed.to_string()
        };
        rehydrate_or_init_session(state, &sid);
        sid
    } else {
        sess_trimmed.to_string()
    };
    let out_sid = if is_init {
        Some(sess_id.clone())
    } else {
        rehydrated_sid
    };
    match handle_jsonrpc_with_session(state, body, scopes, &sess_id) {
        None => (202, None, out_sid),
        Some(resp) => (200, Some(resp), out_sid),
    }
}

fn prune_and_insert_session(
    sessions: &mut std::collections::HashMap<String, f64>,
    sid: &str,
    now: f64,
) {
    sessions.retain(|_, exp| *exp > now);
    if !sessions.contains_key(sid) && sessions.len() >= MAX_MCP_SESSIONS {
        if let Some(oldest_k) = sessions
            .iter()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .map(|(k, _)| k.clone())
        {
            sessions.remove(&oldest_k);
        }
    }
    sessions.insert(sid.to_string(), now + MCP_SESSION_TTL_SEC);
}

fn count_tool_calls(body: &Value) -> usize {
    if let Some(arr) = body.as_array() {
        arr.iter()
            .filter(|i| i.get("method").and_then(|v| v.as_str()) == Some("tools/call"))
            .count()
    } else if body.get("method").and_then(|v| v.as_str()) == Some("tools/call") {
        1
    } else {
        0
    }
}

fn handle_post_mcp(
    req: HttpRequest,
    state: &McpState,
    port: u16,
    query_str: &str,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>, Option<i64>, Option<String>) {
    let Some(scopes) = state.verify_request_token(&req, query_str) else {
        return (401, send_unauthorized(req, state, port, origin_hdr, extra_origins), None, Some("unauthorized".into()));
    };
    let proto_ver = match validate_mcp_protocol_version(&get_header(&req, "MCP-Protocol-Version")) {
        Ok(v) => v,
        Err(msg) => {
            return (400, send_err(req, 400, msg, origin_hdr, extra_origins), None, Some("invalid_protocol_version".into()));
        }
    };
    state.note_mcp_activity();
    let session_hdr = get_header(&req, "Mcp-Session-Id");
    let _inflight_guard = match SessionInflightGuard::try_acquire(state, &session_hdr) {
        Ok(g) => g,
        Err((msg, retry_after)) => {
            let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32029, "message": msg } });
            let retry_hdr = retry_after.to_string();
            let s = send_json(req, 429, &err, origin_hdr, extra_origins, &[("Retry-After", retry_hdr.as_str())]);
            return (429, s, Some(-32029), Some("session_concurrency_limit".into()));
        }
    };
    let raw = match read_bounded_body_with_limit(req.body(), content_encoding, MAX_MCP_AUTH_BODY_BYTES) {
        Ok(b) => b,
        Err((st, msg)) => {
            return (st, send_err(req, st, msg, origin_hdr, extra_origins), None, Some("body_error".into()));
        }
    };
    let Ok(body) = serde_json::from_slice::<Value>(&raw) else {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } });
        return (400, send_json(req, 400, &err, origin_hdr, extra_origins, &[]), Some(-32700), Some("parse_error".into()));
    };
    if let Err((rate_msg, retry_after)) = state.check_tool_cmd_rate(&session_hdr, count_tool_calls(&body)) {
        let req_id = body.get("id").cloned().unwrap_or(Value::Null);
        let err = json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32029, "message": rate_msg } });
        let retry_hdr = retry_after.to_string();
        let s = send_json(req, 429, &err, origin_hdr, extra_origins, &[("Retry-After", retry_hdr.as_str())]);
        return (429, s, Some(-32029), Some("rate_limited".into()));
    }
    let (status, resp_opt, new_sess) = handle_post_mcp_body(state, &session_hdr, &body, &scopes);
    let (rpc_code, tool_err_kind) = extract_rpc_error_info(resp_opt.as_ref());
    let mut resp_hdrs: Vec<(&str, &str)> = Vec::with_capacity(2);
    if let Some(ref sid) = new_sess {
        resp_hdrs.push(("Mcp-Session-Id", sid.as_str()));
    }
    if let Some(ver) = proto_ver {
        resp_hdrs.push(("MCP-Protocol-Version", ver));
    }
    let next_stream = match resp_opt {
        None => send_response(req, status, Vec::new(), "text/plain", origin_hdr, extra_origins, &resp_hdrs),
        Some(resp) => send_json(req, status, &resp, origin_hdr, extra_origins, &resp_hdrs),
    };
    (status, next_stream, rpc_code, tool_err_kind)
}

pub(super) fn route_max_body_bytes(method: &str, url: &str) -> usize {
    if method.eq_ignore_ascii_case("POST") {
        let path = url.split_once('?').map(|(p, _)| p).unwrap_or(url);
        if matches!(path, "/mcp" | "/mcp/" | "/") {
            return MAX_MCP_AUTH_BODY_BYTES;
        }
    }
    MAX_BODY_BYTES
}

pub(super) fn handle_http_request(mut req: HttpRequest, state: &Arc<McpState>) -> Option<TcpStream> {
    let started_at = std::time::Instant::now();
    let req_id = next_request_id(state.req_id_seq.fetch_add(1, Ordering::Relaxed) + 1);
    req.set_req_id(req_id.clone());
    let origin_hdr = get_header(&req, "Origin");
    let host_hdr = get_header(&req, "Host");
    let session_prefix = session_prefix_of(&get_header(&req, "Mcp-Session-Id"));
    let extra_origins = extra_allowed_origins(state, &origin_hdr);
    let port = state.bound_port.load(Ordering::Relaxed);
    let allow_tun = state.tunnel.is_any_tunnel_allowed(port);
    let extra_hosts = state.tunnel.allowed_public_hosts(port);

    if !is_valid_mcp_host(&host_hdr, allow_tun, &extra_hosts) {
        let safe_host: String = host_hdr.chars().take(64).collect();
        let ms = started_at.elapsed().as_millis() as u64;
        let method_str = req.method().to_ascii_uppercase();
        let url_str = req.url().to_string();
        state.record_access_log_with_ms(
            &method_str,
            &format!("{} [Host:{}]", url_str, safe_host),
            403,
            Some(ms),
        );
        state.record_structured_log(StructuredRequestLog {
            req_id,
            method: method_str,
            path: url_str.split_once('?').map(|(p, _)| p).unwrap_or(&url_str).to_string(),
            http_status: 403,
            rpc_code: None,
            tool_err_kind: Some("invalid_host".into()),
            duration_ms: ms,
            session_prefix,
        });
        return send_err(req, 403, "Forbidden: invalid Host header", &origin_hdr, &extra_origins);
    }

    let url = req.url().to_string();
    let method_str = req.method().to_ascii_uppercase();
    let (path_str, query_str) = url.split_once('?').unwrap_or((&url, ""));
    let path = path_str.to_string();
    let query = query_str.to_string();

    let (status, next_stream, rpc_code, tool_err_kind) = match method_str.as_str() {
        "OPTIONS" => (
            204,
            send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]),
            None,
            None,
        ),
        "GET" | "HEAD" => {
            let (st, ns) = handle_get_head(req, state, port, &path, &query, &origin_hdr, &extra_origins);
            (st, ns, None, None)
        }
        "DELETE" => {
            let (st, ns) = if is_mcp_path(&path) && state.verify_request_token(&req, &query).is_none() {
                (401, send_unauthorized(req, state, port, &origin_hdr, &extra_origins))
            } else if is_mcp_path(&path) {
                match validate_mcp_protocol_version(&get_header(&req, "MCP-Protocol-Version")) {
                    Err(msg) => (400, send_err(req, 400, msg, &origin_hdr, &extra_origins)),
                    Ok(proto_ver) => {
                        let sess = get_header(&req, "Mcp-Session-Id");
                        let st = sess.trim();
                        if !st.is_empty() {
                            lock_mutex(&state.active_sessions).remove(st);
                            record_revoked_session_at(&mut lock_mutex(&state.revoked_sessions), st, now_epoch_f64());
                            state.store.remove_mcp_session(st);
                            state.job_manager.reap_session_jobs(st);
                            state.approval_broker.reap_session(st);
                            let _g = lock_mutex(&state.sse_wake_lock);
                            state.sse_wake_cv.notify_all();
                        }
                        let hdrs: Vec<(&str, &str)> = proto_ver
                            .map(|v| vec![("MCP-Protocol-Version", v)])
                            .unwrap_or_default();
                        (204, send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &hdrs))
                    }
                }
            } else {
                (404, send_response(req, 404, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &[]))
            };
            (st, ns, None, None)
        }
        "POST" => {
            let enc = get_header(&req, "Content-Encoding");
            match path.as_str() {
                "/oauth/register" => {
                    state.note_mcp_activity();
                    let (st, ns) = handle_oauth_register_post(req, state, &enc, &origin_hdr, &extra_origins);
                    (st, ns, None, None)
                }
                "/oauth/authorize" => {
                    state.note_mcp_activity();
                    let (st, ns) = handle_oauth_authorize_post(req, state, port, &enc, &origin_hdr, &extra_origins);
                    (st, ns, None, None)
                }
                "/oauth/token" => {
                    state.note_mcp_activity();
                    let (st, ns) = handle_oauth_token_post(req, state, &enc, &origin_hdr, &extra_origins);
                    (st, ns, None, None)
                }
                "/oauth/revoke" => {
                    state.note_mcp_activity();
                    let (st, ns) = handle_oauth_revoke_post(req, state, &enc, &origin_hdr, &extra_origins);
                    (st, ns, None, None)
                }
                "/mcp" | "/mcp/" | "/" => handle_post_mcp(req, state, port, &query, &enc, &origin_hdr, &extra_origins),
                _ => (404, send_err(req, 404, "Not found", &origin_hdr, &extra_origins), None, None),
            }
        }
        _ => (405, send_err(req, 405, "Method not allowed", &origin_hdr, &extra_origins), None, None),
    };

    let ms = started_at.elapsed().as_millis() as u64;
    if is_mcp_path(&path) || path == "/" || path.starts_with("/oauth/") || path.starts_with("/.well-known/") {
        state.record_access_log_with_ms(&method_str, &url, status, Some(ms));
    }
    state.record_structured_log(StructuredRequestLog {
        req_id,
        method: method_str,
        path,
        http_status: status,
        rpc_code,
        tool_err_kind,
        duration_ms: ms,
        session_prefix,
    });
    next_stream
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn startup_hydration_preserves_lru_eviction_order_by_expires_at() {
        const NOW: f64 = 1_700_000_000.0;
        // Simulate persisted_sessions hydrated from assistant.json (stored as expires_at = t + 7d).
        let mut sessions: HashMap<String, f64> = HashMap::new();
        sessions.insert("persisted_oldest".to_string(), NOW + 100.0);
        sessions.insert("persisted_mid".to_string(), NOW + 3_600.0);
        for i in 0..(MAX_MCP_SESSIONS - 2) {
            sessions.insert(format!("persisted_{i}"), NOW + 10_000.0 + (i as f64) * 10.0);
        }
        assert_eq!(sessions.len(), MAX_MCP_SESSIONS);

        // Inserting a brand-new session must evict persisted_oldest (smallest exp), not a newer one.
        prune_and_insert_session(&mut sessions, "fresh_session", NOW);
        assert_eq!(sessions.len(), MAX_MCP_SESSIONS);
        assert!(!sessions.contains_key("persisted_oldest"));
        assert!(sessions.contains_key("persisted_mid"));
        assert_eq!(sessions.get("fresh_session").copied(), Some(NOW + MCP_SESSION_TTL_SEC));

        // A second insert must evict persisted_mid next, keeping fresh_session.
        prune_and_insert_session(&mut sessions, "fresh_session_2", NOW + 1.0);
        assert!(!sessions.contains_key("persisted_mid"));
        assert!(sessions.contains_key("fresh_session"));
        assert!(sessions.contains_key("fresh_session_2"));
    }

    #[test]
    fn prune_drops_expired_entries_and_throttle_matches_expires_at() {
        const NOW: f64 = 1_700_000_000.0;
        let mut sessions: HashMap<String, f64> = HashMap::new();
        sessions.insert("expired".to_string(), NOW - 1.0);
        sessions.insert("boundary_expired".to_string(), NOW);
        sessions.insert("alive".to_string(), NOW + 60.0);

        prune_and_insert_session(&mut sessions, "new_sid", NOW);
        assert!(!sessions.contains_key("expired"));
        assert!(!sessions.contains_key("boundary_expired"));
        assert!(sessions.contains_key("alive"));
        assert_eq!(sessions.get("new_sid").copied(), Some(NOW + MCP_SESSION_TTL_SEC));

        let new_exp = NOW + MCP_SESSION_TTL_SEC;
        assert!(should_persist_session_refresh(None, new_exp));
        assert!(!should_persist_session_refresh(Some(new_exp - 299.0), new_exp));
        assert!(!should_persist_session_refresh(Some(new_exp - 300.0), new_exp));
        assert!(should_persist_session_refresh(Some(new_exp - 301.0), new_exp));
    }

    #[test]
    fn get_mcp_sse_stateless_fallback_handles_stale_invalid_disabled_and_empty_session() {
        use std::sync::mpsc;
        use crate::core::assistant::{new_id, AssistantStore};

        let dir = std::env::temp_dir().join(format!("rust_pet_get_mcp_fb_{}", new_id("fb")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(Arc::clone(&store), tx);

        // 1. Empty Mcp-Session-Id -> always allowed (preserves headerless SSE).
        assert_eq!(resolve_get_mcp_sse_session(&state, ""), Ok(()));

        // 2. Stale session + mcpStatelessFallback = true -> rehydrates session (not 404).
        store.update_mcp_config(&json!({ "mcpStatelessFallback": true }));
        assert_eq!(resolve_get_mcp_sse_session(&state, "stale_sid_01"), Ok(()));
        assert!(is_session_active(&state, "stale_sid_01"));

        // 3. Invalid session ID (bad chars / >128 bytes) + fallback = true -> 400.
        assert_eq!(
            resolve_get_mcp_sse_session(&state, "bad sid/!@#"),
            Err((400, "Invalid Mcp-Session-Id"))
        );
        let too_long = "a".repeat(129);
        assert_eq!(
            resolve_get_mcp_sse_session(&state, &too_long),
            Err((400, "Invalid Mcp-Session-Id"))
        );

        // 4. Stale session + mcpStatelessFallback = false -> 404.
        store.update_mcp_config(&json!({ "mcpStatelessFallback": false }));
        assert_eq!(
            resolve_get_mcp_sse_session(&state, "stale_sid_02"),
            Err((404, "Session not found or expired"))
        );
        assert!(!is_session_active(&state, "stale_sid_02"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_m9_protocol_version_validation_accepts_all_4_and_missing() {
        assert_eq!(validate_mcp_protocol_version(""), Ok(None));
        assert_eq!(validate_mcp_protocol_version("   "), Ok(None));
        for v in ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"] {
            assert_eq!(validate_mcp_protocol_version(v), Ok(Some(v)));
        }
        assert!(validate_mcp_protocol_version("2020-01-01").is_err());
    }

    #[test]
    fn test_m18_revoked_sessions_ring_blocks_for_60s_and_caps_at_64() {
        let mut ring = std::collections::VecDeque::new();
        const T0: f64 = 1_700_000_000.0;
        record_revoked_session_at(&mut ring, "del_sid", T0);
        assert!(is_session_revoked_at(&mut ring, "del_sid", T0 + 1.0));
        assert!(is_session_revoked_at(&mut ring, "del_sid", T0 + 59.9));
        // After 60s TTL, session is no longer blocked and may be rehydrated.
        assert!(!is_session_revoked_at(&mut ring, "del_sid", T0 + 60.0));

        // Ring cap at 64 entries.
        for i in 0..80 {
            record_revoked_session_at(&mut ring, &format!("s_{i}"), T0 + 100.0);
        }
        assert_eq!(ring.len(), MAX_REVOKED_SESSIONS);
        assert!(!is_session_revoked_at(&mut ring, "s_0", T0 + 101.0));
        assert!(is_session_revoked_at(&mut ring, "s_79", T0 + 101.0));
    }
}
