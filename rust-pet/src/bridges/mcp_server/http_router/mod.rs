pub(in crate::bridges::mcp_server) mod sessions;

use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::core::assistant::{
    now_epoch_f64, random_urlsafe_token, AssistantStore, CURRENT_AUTH_EPOCH, MAX_MCP_SESSIONS,
    MCP_SESSION_TTL_SEC,
};

use super::http_transport::{
    classify_route_for_method, extract_rpc_error_info, get_header, is_valid_mcp_host, next_request_id, parse_query_params,
    read_bounded_body_with_limit, send_err, send_json, send_response, set_active_auth_us, take_active_trace,
    session_prefix_of, HttpRequest, StructuredRequestLog, MAX_BODY_BYTES, MAX_MCP_AUTH_BODY_BYTES,
};
use super::rate_limit::SessionInflightGuard;
use super::oauth::epoch::{
    send_insufficient_scope, send_unauthorized_epoch, wire_error_headers, AUTH_EPOCH_HEADER,
    AUTH_EPOCH_VALUE,
};
use super::oauth::{
    handle_oauth_auth_server_metadata, handle_oauth_authorize_get,
    handle_oauth_authorize_post, handle_oauth_protected_resource, handle_oauth_register_post,
    handle_oauth_revoke_post, handle_oauth_token_post,
};
use super::sse::{spawn_mcp_sse_stream, SseSlotGuard};
use super::code_mode::handle_jsonrpc_with_session;
use super::tools::has_tool_scope;
use super::{lock_mutex, McpState, RequestAuth};

fn extra_allowed_origins(state: &McpState, origin_hdr: &str) -> Vec<String> {
    if origin_hdr.trim().is_empty() {
        return Vec::new();
    }
    state.store.allowed_origins()
}

use crate::core::assistant::{MAX_REVOKED_SESSIONS, REVOKED_SESSION_TTL_SEC};

/// Supported MCP protocol versions (M4-1.3):
/// - Missing header defaults to `2025-06-18` (prevents locking out gateways on secondary calls).
/// - Explicit header accepts only `2025-11-25` and `2025-06-18`.
pub(super) fn validate_mcp_protocol_version(hdr: &str) -> Result<&'static str, &'static str> {
    match hdr.trim() {
        "" | "2025-06-18" => Ok("2025-06-18"),
        "2025-11-25" => Ok("2025-11-25"),
        _ => Err("Unsupported MCP-Protocol-Version"),
    }
}

pub(super) fn record_revoked_session_at(
    map: &mut std::collections::HashMap<String, f64>,
    sid: &str,
    now: f64,
) {
    map.retain(|_, exp| exp.is_finite() && *exp > now);
    if !map.contains_key(sid) && map.len() >= MAX_REVOKED_SESSIONS {
        if let Some(oldest) = map.iter().min_by(|a, b| a.1.total_cmp(b.1)).map(|(k, _)| k.clone()) {
            map.remove(&oldest);
        }
    }
    map.insert(sid.to_string(), now + REVOKED_SESSION_TTL_SEC);
}

pub(super) fn is_session_revoked_at(
    map: &mut std::collections::HashMap<String, f64>,
    sid: &str,
    now: f64,
) -> bool {
    map.retain(|_, exp| exp.is_finite() && *exp > now);
    map.get(sid).is_some_and(|&exp| exp > now)
}

fn is_mcp_path(path: &str) -> bool {
    path == "/mcp" || path == "/mcp/"
}

fn is_valid_session_id_format(sid: &str) -> bool {
    let b = sid.as_bytes();
    (16..=128).contains(&b.len())
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

/// M4-3.2b + P1-07: Single-lock session check/rehydration under `SessionSecurityState`.
/// Allows valid-format (16..=128) evicted/expired sessions to seamlessly rehydrate under a
/// verified epoch=2 Bearer token, while strictly rejecting revoked, stale-epoch, and malformed IDs.
fn ensure_active_or_rehydrate_session(state: &McpState, sid: &str) -> bool {
    if !is_valid_session_id_format(sid) {
        return false;
    }
    let now = now_epoch_f64();
    let new_exp = now + MCP_SESSION_TTL_SEC;
    let (ok, should_persist) = {
        let mut sec = super::write_rwlock(&state.session_security);
        if is_session_revoked_at(&mut sec.revoked_sessions, sid, now)
            || sec.session_epochs.get(sid).is_some_and(|&ep| ep != CURRENT_AUTH_EPOCH)
        {
            (false, false)
        } else if let Some(exp) = sec.active_sessions.get_mut(sid) {
            if *exp > now {
                if new_exp - *exp > super::SESSION_DISK_REFRESH_THROTTLE_SECS {
                    *exp = new_exp;
                    (true, true)
                } else {
                    (true, false)
                }
            } else {
                let evicted = prune_and_insert_session(&mut sec.active_sessions, sid, now);
                if let Some(old_k) = evicted {
                    sec.session_epochs.remove(&old_k);
                    sec.session_principals.remove(&old_k);
                    sec.session_meta.remove(&old_k);
                }
                sec.session_epochs.insert(sid.to_string(), CURRENT_AUTH_EPOCH);
                (true, true)
            }
        } else {
            let evicted = prune_and_insert_session(&mut sec.active_sessions, sid, now);
            if let Some(old_k) = evicted {
                sec.session_epochs.remove(&old_k);
                sec.session_principals.remove(&old_k);
                sec.session_meta.remove(&old_k);
            }
            sec.session_epochs.insert(sid.to_string(), CURRENT_AUTH_EPOCH);
            (true, true)
        }
    };
    if should_persist {
        state.store.record_mcp_session(sid);
    }
    ok
}

fn resolve_get_mcp_sse_session(state: &McpState, sess: &str) -> Result<(), (u16, &'static str)> {
    if sess.is_empty() {
        return Ok(());
    }
    if !ensure_active_or_rehydrate_session(state, sess) {
        return Err((404, "Session not found or expired"));
    }
    Ok(())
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
        let wants_detail = !query_str.is_empty()
            && parse_query_params(query_str)
                .get("detail")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if wants_detail {
            match state.verify_request_token(&req) {
                RequestAuth::Authorized(_) => {}
                RequestAuth::MissingToken => {
                    return (401, send_unauthorized_epoch(req, state, port, false, origin_hdr, extra_origins));
                }
                RequestAuth::InvalidToken => {
                    return (401, send_unauthorized_epoch(req, state, port, true, origin_hdr, extra_origins));
                }
            }
            let (last_req_us, eof_drops) = state.trace_health_metrics();
            let detail = json!({
                "ok": true,
                "server": "antigravity-pet-assistant",
                "lastReqUs": last_req_us,
                "eofDrops": eof_drops,
                "workerPoolSize": super::WORKER_POOL_SIZE,
                "activeSseStreams": state.sse_streams.load(Ordering::Relaxed),
                "codeExecInflight": state.code_exec_inflight.load(Ordering::Relaxed),
                "wsCmdInflight": state.ws_cmd_inflight.load(Ordering::Relaxed),
                "lastPublicProbeOk": state.last_public_probe_ok.load(Ordering::Relaxed),
                "lastPublicProbeMs": state.last_public_probe_ms.load(Ordering::Relaxed),
                "consecutivePublicFails": state.consecutive_public_fails.load(Ordering::Relaxed),
                "recentRequests": state.structured_logs_snapshot(),
            });
            let s = send_json(req, 200, &detail, origin_hdr, extra_origins, &[(AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE)]);
            return (200, s);
        }
        let (last_req_us, eof_drops) = state.trace_health_metrics();
        let s = send_json(
            req,
            200,
            &json!({ "ok": true, "server": "antigravity-pet-assistant", "lastReqUs": last_req_us, "eofDrops": eof_drops }),
            origin_hdr,
            extra_origins,
            &[(AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE)],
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
        let scopes = match state.verify_request_token(&req) {
            RequestAuth::Authorized(s) => s,
            RequestAuth::MissingToken => {
                return (401, send_unauthorized_epoch(req, state, port, false, origin_hdr, extra_origins));
            }
            RequestAuth::InvalidToken => {
                return (401, send_unauthorized_epoch(req, state, port, true, origin_hdr, extra_origins));
            }
        };
        if scopes.is_empty() {
            return (
                403,
                send_insufficient_scope(
                    req,
                    state,
                    port,
                    AssistantStore::full_mcp_oauth_scope(),
                    origin_hdr,
                    extra_origins,
                ),
            );
        }
        let accepts_sse = get_header(&req, "Accept")
            .to_ascii_lowercase()
            .contains("text/event-stream");
        let proto_ver = match validate_mcp_protocol_version(&get_header(&req, "MCP-Protocol-Version")) {
            Ok(v) => v,
            Err(msg) => {
                let hdrs = wire_error_headers(false);
                return (400, send_json(req, 400, &json!({ "error": msg }), origin_hdr, extra_origins, &hdrs));
            }
        };
        if req.method().eq_ignore_ascii_case("GET") && accepts_sse {
            let sess = get_header(&req, "Mcp-Session-Id").trim().to_string();
            if let Err((st, msg)) = resolve_get_mcp_sse_session(state, &sess) {
                let hdrs = wire_error_headers(true);
                return (st, send_json(req, st, &json!({ "error": msg }), origin_hdr, extra_origins, &hdrs));
            }
            if !sess.is_empty() {
                let principal_id = state.request_principal_id(&req);
                if !state.verify_or_bind_session_principal(&sess, &principal_id) {
                    let err = json!({ "error": "Session belongs to another principal" });
                    return (403, send_json(req, 403, &err, origin_hdr, extra_origins, &[]));
                }
            }
            let Some(guard) = SseSlotGuard::try_acquire(state) else {
                return (429, send_err(req, 429, "Too many concurrent SSE streams", origin_hdr, extra_origins));
            };
            if spawn_mcp_sse_stream(
                req,
                Arc::clone(state),
                sess,
                guard,
                origin_hdr.to_string(),
                extra_origins.to_vec(),
                Some(proto_ver),
            ) {
                (200, None)
            } else {
                (503, None)
            }
        } else {
            (405, send_err(req, 405, "Use POST /mcp for JSON-RPC requests", origin_hdr, extra_origins))
        }
    } else {
        (404, send_err(req, 404, "Not found", origin_hdr, extra_origins))
    }
}

#[cfg(test)]
fn is_session_active(state: &McpState, sid: &str) -> bool {
    let now = now_epoch_f64();
    super::read_rwlock(&state.session_security)
        .active_sessions
        .get(sid)
        .is_some_and(|exp| *exp > now)
}

fn should_persist_session_refresh(prev_exp: Option<f64>, new_exp: f64) -> bool {
    prev_exp.is_none_or(|old_exp| new_exp - old_exp > super::SESSION_DISK_REFRESH_THROTTLE_SECS)
}

fn init_session(state: &McpState, sid: &str) {
    let now = now_epoch_f64();
    let new_exp = now + MCP_SESSION_TTL_SEC;
    let prev_exp = {
        let mut sec = super::write_rwlock(&state.session_security);
        let prev = sec.active_sessions.get(sid).copied();
        if let Some(old_k) = prune_and_insert_session(&mut sec.active_sessions, sid, now) {
            sec.session_epochs.remove(&old_k);
            sec.session_principals.remove(&old_k);
            sec.session_meta.remove(&old_k);
        }
        sec.session_epochs.insert(sid.to_string(), CURRENT_AUTH_EPOCH);
        prev
    };
    if should_persist_session_refresh(prev_exp, new_exp) {
        state.store.record_mcp_session(sid);
    }
}

pub(super) fn handle_post_mcp_body(
    state: &McpState,
    session_hdr: &str,
    body: &Value,
    scopes: &[String],
) -> (u16, Option<Value>, Option<String>) {
    let sess_trimmed = session_hdr.trim();
    if body.is_array() {
        let err = json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": {
                "code": -32600,
                "message": "Invalid Request: JSON-RPC batching removed in MCP 2025-06-18"
            }
        });
        return (400, Some(err), None);
    }
    if !body.is_object() {
        let err = json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request" }
        });
        return (400, Some(err), None);
    }
    let is_init = body.get("method").and_then(|v| v.as_str()) == Some("initialize");
    let req_id = body.get("id").cloned().unwrap_or(Value::Null);
    if is_init {
        // L3-20 / M4-3.2: Always ignore stale session headers and mint a fresh server-side CSPRNG session ID.
        let sid = format!("pet_{}", random_urlsafe_token(16));
        init_session(state, &sid);
        return match handle_jsonrpc_with_session(state, body, scopes, &sid) {
            None => (202, None, Some(sid)),
            Some(resp) => (200, Some(resp), Some(sid)),
        };
    }
    if sess_trimmed.is_empty() {
        let err = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32600, "message": "Missing Mcp-Session-Id header; call initialize first" }
        });
        return (400, Some(err), None);
    }
    if !ensure_active_or_rehydrate_session(state, sess_trimmed) {
        let err = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32001, "message": "Session not found or expired" }
        });
        return (404, Some(err), None);
    }
    match handle_jsonrpc_with_session(state, body, scopes, sess_trimmed) {
        None => (202, None, None),
        Some(resp) => (200, Some(resp), None),
    }
}

fn prune_and_insert_session(
    sessions: &mut std::collections::HashMap<String, f64>,
    sid: &str,
    now: f64,
) -> Option<String> {
    sessions.retain(|_, exp| *exp > now);
    let mut evicted = None;
    if !sessions.contains_key(sid) && sessions.len() >= MAX_MCP_SESSIONS {
        if let Some(oldest_k) = sessions
            .iter()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .map(|(k, _)| k.clone())
        {
            sessions.remove(&oldest_k);
            evicted = Some(oldest_k);
        }
    }
    sessions.insert(sid.to_string(), now + MCP_SESSION_TTL_SEC);
    evicted
}

fn count_tool_calls(body: &Value) -> usize {
    if body.get("method").and_then(|v| v.as_str()) == Some("tools/call") {
        1
    } else {
        0
    }
}

fn required_scope_for_tool(name: &str) -> &'static str {
    if name.starts_with("ws_job_") {
        if matches!(name, "ws_job_poll" | "ws_job_list") { "ws:read" } else { "ws:write" }
    } else if name.starts_with("ws_") {
        if matches!(
            name,
            "ws_project_info" | "ws_list_dir" | "ws_stat" | "ws_glob" | "ws_read_spill"
                | "ws_read_file" | "ws_search_text" | "ws_read_batch" | "ws_git_inspect"
                | "ws_approval_status"
        ) { "ws:read" } else { "ws:write" }
    } else if name.starts_with("desktop_") || name == "overlay_annotate" {
        if matches!(name, "desktop_status" | "desktop_sys_health" | "desktop_observe" | "desktop_windows" | "desktop_inspect_ui" | "desktop_reflex_status") {
            "desktop:read"
        } else {
            "desktop:write"
        }
    } else if name.starts_with("bridge_") {
        if name == "bridge_list_tasks" { "bridge:read" } else { "bridge:write" }
    } else if name.starts_with("agy_") {
        if name == "agy_list_conversations" { "agy:read" } else { "agy:write" }
    } else if matches!(name, "get_pet_status" | "list_pets" | "list_notes" | "list_reminders") {
        "pet:read"
    } else if matches!(name, "notify_pet" | "add_note" | "delete_note" | "set_reminder" | "complete_reminder" | "switch_pet") {
        "pet:write"
    } else {
        AssistantStore::full_mcp_oauth_scope()
    }
}

fn handle_post_mcp(
    req: HttpRequest,
    state: &McpState,
    port: u16,
    _query_str: &str,
    content_encoding: &str,
    origin_hdr: &str,
    extra_origins: &[String],
) -> (u16, Option<TcpStream>, Option<i64>, Option<String>) {
    // Guard 1 (before reading body): Bearer + authEpoch (or loopback-only X-API-Key).
    let auth_t0 = std::time::Instant::now();
    let scopes = match state.verify_request_token(&req) {
        RequestAuth::Authorized(s) => s,
        RequestAuth::MissingToken => {
            set_active_auth_us(auth_t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
            return (401, send_unauthorized_epoch(req, state, port, false, origin_hdr, extra_origins), None, Some("unauthorized".into()));
        }
        RequestAuth::InvalidToken => {
            set_active_auth_us(auth_t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
            return (401, send_unauthorized_epoch(req, state, port, true, origin_hdr, extra_origins), None, Some("invalid_token".into()));
        }
    };
    set_active_auth_us(auth_t0.elapsed().as_micros().min(u32::MAX as u128) as u32);
    state.note_mcp_activity();

    // Read & parse JSON body (bounded 2 MB) BEFORE session/protocol guards so `initialize` is never blocked.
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
    if body.is_array() {
        let err = json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32600, "message": "Invalid Request: JSON-RPC batching removed in MCP 2025-06-18" }
        });
        let hdrs = wire_error_headers(false);
        return (400, send_json(req, 400, &err, origin_hdr, extra_origins, &hdrs), Some(-32600), Some("batch_removed".into()));
    }
    if !body.is_object() {
        let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "Invalid Request" } });
        return (400, send_json(req, 400, &err, origin_hdr, extra_origins, &[]), Some(-32600), Some("invalid_request".into()));
    }

    let is_init = body.get("method").and_then(|v| v.as_str()) == Some("initialize");
    let session_hdr = get_header(&req, "Mcp-Session-Id");
    let sess_trimmed = session_hdr.trim();
    let principal_id = state.request_principal_id(&req);

    let (inflight_key, proto_ver) = if is_init {
        ("__init__", "2025-06-18")
    } else {
        // Guard 2: MCP-Protocol-Version (missing defaults to 2025-06-18; rejects 2024-11-05 / 2025-03-26 / unknown).
        let proto = match validate_mcp_protocol_version(&get_header(&req, "MCP-Protocol-Version")) {
            Ok(v) => v,
            Err(msg) => {
                let err = json!({ "jsonrpc": "2.0", "id": body.get("id").cloned().unwrap_or(Value::Null), "error": { "code": -32600, "message": msg } });
                let hdrs = wire_error_headers(false);
                return (400, send_json(req, 400, &err, origin_hdr, extra_origins, &hdrs), Some(-32600), Some("invalid_protocol_version".into()));
            }
        };
        // Guard 3: scope + session + epoch + principal checks.
        if scopes.is_empty() {
            return (403, send_insufficient_scope(req, state, port, AssistantStore::full_mcp_oauth_scope(), origin_hdr, extra_origins), None, Some("insufficient_scope".into()));
        }
        if sess_trimmed.is_empty() {
            let err = json!({
                "jsonrpc": "2.0",
                "id": body.get("id").cloned().unwrap_or(Value::Null),
                "error": { "code": -32600, "message": "Missing Mcp-Session-Id header; call initialize first" }
            });
            let hdrs = wire_error_headers(false);
            return (400, send_json(req, 400, &err, origin_hdr, extra_origins, &hdrs), Some(-32600), Some("missing_session".into()));
        }
        if !ensure_active_or_rehydrate_session(state, sess_trimmed) {
            let err = json!({
                "jsonrpc": "2.0",
                "id": body.get("id").cloned().unwrap_or(Value::Null),
                "error": { "code": -32001, "message": "Session not found or expired" }
            });
            let hdrs = wire_error_headers(true);
            return (404, send_json(req, 404, &err, origin_hdr, extra_origins, &hdrs), Some(-32001), Some("session_expired".into()));
        }
        if !state.verify_or_bind_session_principal(sess_trimmed, &principal_id) {
            let err = json!({
                "jsonrpc": "2.0",
                "id": body.get("id").cloned().unwrap_or(Value::Null),
                "error": { "code": -32001, "message": "Session belongs to another principal" }
            });
            return (403, send_json(req, 403, &err, origin_hdr, extra_origins, &[]), Some(-32001), Some("session_principal_mismatch".into()));
        }
        if body.get("method").and_then(|v| v.as_str()) == Some("tools/call") {
            let tname = body.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("");
            if super::code_mode::rpc::is_known_tool(tname) && !has_tool_scope(tname, &scopes) {
                return (403, send_insufficient_scope(req, state, port, required_scope_for_tool(tname), origin_hdr, extra_origins), None, Some("insufficient_scope".into()));
            }
        }
        (sess_trimmed, proto)
    };

    let _inflight_guard = match SessionInflightGuard::try_acquire(state, inflight_key) {
        Ok(g) => g,
        Err((msg, retry_after)) => {
            let err = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32029, "message": msg } });
            let retry_hdr = retry_after.to_string();
            let s = send_json(req, 429, &err, origin_hdr, extra_origins, &[("Retry-After", retry_hdr.as_str())]);
            return (429, s, Some(-32029), Some("session_concurrency_limit".into()));
        }
    };
    if !is_init {
        if let Err((rate_msg, retry_after)) = state.check_tool_cmd_rate(sess_trimmed, count_tool_calls(&body)) {
            let req_id = body.get("id").cloned().unwrap_or(Value::Null);
            let err = json!({ "jsonrpc": "2.0", "id": req_id, "error": { "code": -32029, "message": rate_msg } });
            let retry_hdr = retry_after.to_string();
            let s = send_json(req, 429, &err, origin_hdr, extra_origins, &[("Retry-After", retry_hdr.as_str())]);
            return (429, s, Some(-32029), Some("rate_limited".into()));
        }
    }
    let (mut status, resp_opt, new_sess) = handle_post_mcp_body(state, &session_hdr, &body, &scopes);
    let ua_hdr = get_header(&req, "User-Agent");
    let via_funnel = !get_header(&req, "Tailscale-Funnel-Request").is_empty();
    if let Some(ref sid) = new_sess {
        sessions::record_session_meta_on_init(state, sid, &body, &ua_hdr, via_funnel);
    } else if !is_init && status < 400 {
        sessions::touch_session_meta_on_call(state, sess_trimmed, &body, &ua_hdr, via_funnel);
    }
    let (rpc_code, tool_err_kind) = extract_rpc_error_info(resp_opt.as_ref());
    let mut resp_hdrs: Vec<(&str, &str)> = Vec::with_capacity(6);
    if super::code_mode::guard::is_busy_retry_response(resp_opt.as_ref()) {
        status = 503;
        resp_hdrs.push(("Retry-After", super::code_mode::guard::BUSY_RETRY_AFTER_SECS_STR));
    }
    let out_proto = if is_init {
        resp_opt
            .as_ref()
            .and_then(|v| v.pointer("/result/protocolVersion"))
            .and_then(|v| v.as_str())
            .unwrap_or("2025-06-18")
    } else {
        proto_ver
    };
    if let Some(ref sid) = new_sess {
        let _ = state.verify_or_bind_session_principal(sid, &principal_id);
        resp_hdrs.push(("Mcp-Session-Id", sid.as_str()));
    }
    if status == 404 {
        resp_hdrs.extend_from_slice(&wire_error_headers(true));
    } else if status == 400 {
        resp_hdrs.extend_from_slice(&wire_error_headers(false));
    } else {
        resp_hdrs.push(("MCP-Protocol-Version", out_proto));
        resp_hdrs.push((AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE));
    }
    let next_stream = match &resp_opt {
        None => send_response(req, status, Vec::new(), "text/plain", origin_hdr, extra_origins, &resp_hdrs),
        Some(resp) => send_json(req, status, resp, origin_hdr, extra_origins, &resp_hdrs),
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
    req.set_started_at(started_at);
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
        state.record_trace_span(super::http_transport::RequestTraceSpan {
            req_id: req_id.clone(),
            route: classify_route_for_method(&method_str, &url_str),
            status_code: 403,
            transport_err: Some("invalid_host"),
            total_us: started_at.elapsed().as_micros().min(u32::MAX as u128) as u32,
            ..super::http_transport::RequestTraceSpan::default()
        });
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
            let (st, ns) = if is_mcp_path(&path) {
                match state.verify_request_token(&req) {
                    RequestAuth::MissingToken => {
                        (401, send_unauthorized_epoch(req, state, port, false, &origin_hdr, &extra_origins))
                    }
                    RequestAuth::InvalidToken => {
                        (401, send_unauthorized_epoch(req, state, port, true, &origin_hdr, &extra_origins))
                    }
                    RequestAuth::Authorized(scopes) => {
                        if scopes.is_empty() {
                            (
                                403,
                                send_insufficient_scope(
                                    req,
                                    state,
                                    port,
                                    AssistantStore::full_mcp_oauth_scope(),
                                    &origin_hdr,
                                    &extra_origins,
                                ),
                            )
                        } else {
                            match validate_mcp_protocol_version(&get_header(&req, "MCP-Protocol-Version")) {
                                Err(msg) => {
                                    let hdrs = wire_error_headers(false);
                                    (400, send_json(req, 400, &json!({ "error": msg }), &origin_hdr, &extra_origins, &hdrs))
                                }
                                Ok(proto_ver) => {
                                    let sess = get_header(&req, "Mcp-Session-Id");
                                    let st = sess.trim();
                                    if !st.is_empty() {
                                        let principal_id = state.request_principal_id(&req);
                                        if !state.verify_existing_session_principal(st, &principal_id) {
                                            let err = json!({ "error": "Session belongs to another principal" });
                                            (403, send_json(req, 403, &err, &origin_hdr, &extra_origins, &[]))
                                        } else {
                                            {
                                                let mut sec = super::write_rwlock(&state.session_security);
                                                sec.active_sessions.remove(st);
                                                sec.session_epochs.remove(st);
                                                sec.session_principals.remove(st);
                                                sec.session_meta.remove(st);
                                                record_revoked_session_at(&mut sec.revoked_sessions, st, now_epoch_f64());
                                            }
                                            state.store.record_revoked_mcp_session(st);
                                            state.spill_store.remove_by_session(st);
                                            state.job_manager.reap_session_jobs(st);
                                            state.approval_broker.reap_session(st);
                                            state.record_tool_log("session_revoke", &sessions::mask_session_id(st), "ok");
                                            let _g = lock_mutex(&state.sse_wake_lock);
                                            state.sse_wake_cv.notify_all();
                                            let hdrs = [("MCP-Protocol-Version", proto_ver), (AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE)];
                                            (204, send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &hdrs))
                                        }
                                    } else {
                                        let hdrs = [("MCP-Protocol-Version", proto_ver), (AUTH_EPOCH_HEADER, AUTH_EPOCH_VALUE)];
                                        (204, send_response(req, 204, Vec::new(), "text/plain", &origin_hdr, &extra_origins, &hdrs))
                                    }
                                }
                            }
                        }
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

    let total_us = started_at.elapsed().as_micros().min(u32::MAX as u128) as u32;
    let ms = (total_us / 1000) as u64;
    let mut span = take_active_trace();
    span.req_id = req_id.clone();
    span.route = classify_route_for_method(&method_str, &path);
    span.total_us = total_us;
    span.status_code = status;
    state.record_trace_span(span);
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
mod tests;