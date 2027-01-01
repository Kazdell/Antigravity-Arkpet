//! Phase C split: POST /mcp JSON-RPC handler extracted from http_router/mod.rs.

use std::net::TcpStream;

use serde_json::{json, Value};

use crate::core::assistant::AssistantStore;

use super::super::code_mode;
use super::super::http_transport::{
    extract_rpc_error_info, get_header, read_bounded_body_with_limit,
    send_err, send_json, send_response, set_active_auth_us, HttpRequest, MAX_MCP_AUTH_BODY_BYTES,
};
use super::super::oauth::epoch::{
    send_insufficient_scope, send_unauthorized_epoch, wire_error_headers, AUTH_EPOCH_HEADER,
    AUTH_EPOCH_VALUE,
};
use super::super::rate_limit::SessionInflightGuard;
use super::super::tools::has_tool_scope;
use super::super::{McpState, RequestAuth};
use super::{
    ensure_active_or_rehydrate_session, handle_post_mcp_body, sessions,
    validate_mcp_protocol_version,
};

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

pub(super) fn handle_post_mcp(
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
            if code_mode::rpc::is_known_tool(tname) && !has_tool_scope(tname, &scopes) {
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
    let via_relay = !get_header(&req, "X-ArkPet-Relay").is_empty()
        || !get_header(&req, "CF-Connecting-IP").is_empty();
    if let Some(ref sid) = new_sess {
        sessions::record_session_meta_on_init(state, sid, &body, &ua_hdr, via_funnel, via_relay);
    } else if !is_init {
        sessions::touch_session_activity(state, sess_trimmed, Some(&body), &ua_hdr, via_funnel, via_relay);
    }
    let (rpc_code, tool_err_kind) = extract_rpc_error_info(resp_opt.as_ref());
    let mut resp_hdrs: Vec<(&str, &str)> = Vec::with_capacity(6);
    if code_mode::guard::is_busy_retry_response(resp_opt.as_ref()) {
        status = 503;
        resp_hdrs.push(("Retry-After", code_mode::guard::BUSY_RETRY_AFTER_SECS_STR));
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

