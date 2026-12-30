//! Wave M4 deterministic tests: Clean-Slate legacy removal, authEpoch=2 & force-upgrade protocol.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::core::assistant::{
    new_id, now_epoch_f64, AssistantStore, RefreshTokenLookup, CURRENT_AUTH_EPOCH,
    MCP_SESSION_TTL_SEC,
};

use super::super::http_router::handle_post_mcp_body;
use super::super::lifecycle::McpServerHandle;
use super::super::oauth::epoch::AUTH_EPOCH_VALUE;
use super::super::tools::execute_leaf_tool_with_session;
use super::super::{is_pure_loopback_request, McpState};

fn alloc_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    l.local_addr().expect("local_addr").port()
}

fn http_send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).expect("write request");
    let mut raw = String::new();
    let _ = s.read_to_string(&mut raw);
    let (head, resp_body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    (status, head.to_string(), resp_body.to_string())
}

fn header_value(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
    })
}

fn head_has(head: &str, needle_lower: &str) -> bool {
    head.to_ascii_lowercase().contains(needle_lower)
}

fn start_live(tag: &str) -> (McpServerHandle, Arc<AssistantStore>, std::path::PathBuf, String) {
    let port = alloc_port();
    let dir = std::env::temp_dir().join(format!("rust_pet_m4_{tag}_{}", new_id("m4")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    store.update_mcp_config(&json!({ "enabled": true, "port": port }));
    let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
    let (tx, _rx) = mpsc::channel();
    let srv = McpServerHandle::start(Arc::clone(&store), dir.clone(), tx, json!({ "petId": "amiya" }));
    (srv, store, dir, tok)
}

#[test]
fn test_m4_auth_epoch_bump_wipes_persisted_mcp_sessions_before_load() {
    assert_eq!(AUTH_EPOCH_VALUE, CURRENT_AUTH_EPOCH.to_string());
    let dir = std::env::temp_dir().join(format!("rust_pet_m4_epoch_{}", new_id("e")));
    let _ = std::fs::create_dir_all(&dir);
    let future = now_epoch_f64() + 3600.0;
    let redirect_ok = concat!("https", "://", "gemini.", "google", ".com/cb");
    let redirect_bad = concat!("http", "://", "evil.", "example", ".com/cb");
    std::fs::write(
        dir.join("mcp_sessions.json"),
        serde_json::to_string(&json!({ "pet_legacy_sess": future })).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("assistant.json"),
        serde_json::to_string(&json!({
            "version": 1,
            "mcp": {
                "enabled": false,
                "scopesMigratedV0814": true,
                "oauthCodes": { "old_code": { "scope": "pet:read" } },
                "oauthTokens": [{
                    "accessToken": "pet_at_old",
                    "refreshToken": "pet_rt_old",
                    "clientId": "cli_valid",
                    "scope": "pet:read pet:write",
                    "authEpoch": 1,
                    "expiresAt": future
                }],
                "oauthClients": {
                    "cli_valid": { "client_id": "cli_valid", "redirect_uris": [redirect_ok] },
                    "cli_bad": { "client_id": "cli_bad", "redirect_uris": [redirect_bad] }
                },
                "mcpSessions": { "legacy_inline": future }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let store = AssistantStore::load(&dir);
    assert!(store.load_mcp_sessions().contains_key("pet_legacy_sess"));
    let wiped = store.ensure_current_auth_epoch();
    assert!(wiped >= 3, "expected tokens + codes + sessions + bad client wiped, got {wiped}");
    assert!(store.load_mcp_sessions().is_empty());
    assert!(store.verify_bearer_token("pet_at_old").is_none());
    assert!(store.find_oauth_client("cli_valid").is_some());
    assert!(store.find_oauth_client("cli_bad").is_none());
    assert_eq!(store.ensure_current_auth_epoch(), 0);

    let disk_json: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("assistant.json")).unwrap()).unwrap();
    assert_eq!(disk_json["mcp"]["authEpoch"], json!(CURRENT_AUTH_EPOCH));
    assert!(disk_json["mcp"].get("scopesMigratedV0814").is_none());
    assert!(disk_json["mcp"].get("oauthCodes").is_none());
    assert!(disk_json["mcp"].get("mcpSessions").is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_stale_epoch_token_rejected_401_and_refresh_returns_invalid_grant() {
    let (srv, store, dir, _tok) = start_live("stale_tok");
    let port = srv.bound_port();
    let future = now_epoch_f64() + 3600.0;
    let redirect_ok = concat!("https", "://", "gemini.", "google", ".com/cb");
    store
        .register_oauth_client(json!({
            "client_id": "cli_m4",
            "redirect_uris": [redirect_ok],
            "token_endpoint_auth_method": "none"
        }))
        .unwrap();

    // Inject a legacy authEpoch=1 token directly on disk and reload.
    let stale_dir = std::env::temp_dir().join(format!("rust_pet_m4_rt_{}", new_id("r")));
    let _ = std::fs::create_dir_all(&stale_dir);
    std::fs::write(
        stale_dir.join("assistant.json"),
        serde_json::to_string(&json!({
            "version": 1,
            "mcp": {
                "authEpoch": CURRENT_AUTH_EPOCH,
                "oauthClients": {
                    "cli_m4": { "client_id": "cli_m4", "redirect_uris": [redirect_ok] }
                },
                "oauthTokens": [{
                    "accessToken": "pet_at_epoch1",
                    "refreshToken": "pet_rt_epoch1",
                    "clientId": "cli_m4",
                    "scope": "pet:read",
                    "authEpoch": 1,
                    "expiresAt": future
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let stale_store = AssistantStore::load(&stale_dir);
    assert!(stale_store.verify_bearer_token("pet_at_epoch1").is_none());
    assert_eq!(stale_store.lookup_refresh_token_client("pet_rt_epoch1"), RefreshTokenLookup::StaleEpoch);
    assert!(stale_store.refresh_access_token("pet_rt_epoch1", "cli_m4").is_none());

    // Valid epoch=2 refresh preserves authEpoch=2.
    let pair = store.create_token_pair("cli_m4", "pet:read");
    let rt2 = pair["refresh_token"].as_str().unwrap().to_string();
    let rotated = store.refresh_access_token(&rt2, "cli_m4").expect("epoch 2 refresh must succeed");
    assert!(store.verify_bearer_token(rotated["access_token"].as_str().unwrap()).is_some());

    // HTTP /mcp rejects invalid/stale Bearer token with 401 + error="invalid_token" + X-ArkPet-Auth-Epoch: 2.
    let (st, hdrs, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", "Bearer pet_at_epoch1"), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
    );
    assert_eq!(st, 401);
    assert!(head_has(&hdrs, "error=\"invalid_token\""));
    assert!(head_has(&hdrs, "x-arkpet-auth-epoch: 2"));

    // HTTP /oauth/token with stale epoch refresh token returns 400 invalid_grant.
    let stale_port = alloc_port();
    stale_store.update_mcp_config(&json!({ "enabled": true, "port": stale_port }));
    let (tx, _rx) = mpsc::channel();
    let stale_srv = McpServerHandle::start(
        Arc::new(stale_store),
        stale_dir.clone(),
        tx,
        json!({ "petId": "amiya" }),
    );
    let body = "grant_type=refresh_token&refresh_token=pet_rt_epoch1&client_id=cli_m4";
    let (st_ref, _, body_ref) = http_send(
        stale_port,
        "POST",
        "/oauth/token",
        &[("Content-Type", "application/x-www-form-urlencoded")],
        body,
    );
    assert_eq!(st_ref, 400);
    assert!(body_ref.contains("invalid_grant"));
    stale_srv.stop();

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&stale_dir);
}

#[test]
fn test_m4_local_master_token_exempt_and_x_api_key_loopback_only() {
    let loopback: std::net::IpAddr = "127.0.0.1".parse().unwrap();
    let remote: std::net::IpAddr = "10.0.0.2".parse().unwrap();
    assert!(is_pure_loopback_request(Some(loopback), "", "", "", ""));
    assert!(!is_pure_loopback_request(Some(loopback), "203.0.113.1", "", "", ""));
    assert!(!is_pure_loopback_request(Some(loopback), "", "", "", "?1"));
    assert!(!is_pure_loopback_request(Some(remote), "", "", "", ""));

    let (srv, _store, dir, tok) = start_live("loopback");
    let port = srv.bound_port();

    // Master token (Bearer) is exempt from authEpoch.
    let (st_bearer, hdrs_bearer, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok}")), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st_bearer, 200);
    assert!(head_has(&hdrs_bearer, "x-arkpet-auth-epoch: 2"));

    // X-API-Key accepted on pure loopback.
    let (st_local, _, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("X-API-Key", &tok), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st_local, 200);

    // X-API-Key rejected when X-Forwarded-For / Tailscale Funnel header is present.
    let (st_fwd, _, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("X-API-Key", &tok),
            ("X-Forwarded-For", "203.0.113.9"),
            ("Tailscale-Funnel-Request", "?1"),
            ("Content-Type", "application/json"),
        ],
        r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st_fwd, 401);

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_query_key_removed_returns_401_and_still_redacted_in_log() {
    let (srv, _store, dir, _tok) = start_live("qkey");
    let port = srv.bound_port();
    let url_tok = "tok_legacy_query_key_0001".to_string();
    let path = format!("/mcp?key={url_tok}");
    let (st, hdrs, _) = http_send(
        port,
        "POST",
        &path,
        &[("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st, 401);
    assert!(head_has(&hdrs, "www-authenticate: bearer"));
    assert!(head_has(&hdrs, "x-arkpet-auth-epoch: 2"));

    srv.stop();
    let logs = srv.access_logs();
    let joined = logs.join("\n");
    assert!(joined.contains("key=***"), "expected key masked in access log: {joined}");
    assert!(!joined.contains(&url_tok), "url token leaked in access log: {joined}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_initialize_with_stale_session_and_2025_03_26_still_succeeds() {
    let (srv, _store, dir, tok) = start_live("init_upgrade");
    let port = srv.bound_port();

    let (st, hdrs, body) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", "pet_revoked_legacy"),
            ("MCP-Protocol-Version", "2025-03-26"),
        ],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
    );
    assert_eq!(st, 200);
    assert!(head_has(&hdrs, "x-arkpet-auth-epoch: 2"));
    assert!(head_has(&hdrs, "mcp-session-id: pet_"));
    assert!(!head_has(&hdrs, "mcp-session-id: pet_revoked_legacy"));
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["result"]["protocolVersion"], "2025-06-18");

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_missing_protocol_version_header_defaults_to_2025_06_18() {
    let (srv, _store, dir, tok) = start_live("default_proto");
    let port = srv.bound_port();

    let (st_init, hdrs_init, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok}")), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st_init, 200);
    assert!(head_has(&hdrs_init, "mcp-protocol-version: 2025-06-18"));
    let sid = header_value(&hdrs_init, "Mcp-Session-Id").expect("session header");

    let (st_ping, hdrs_ping, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &sid),
        ],
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    );
    assert_eq!(st_ping, 200);
    assert!(head_has(&hdrs_ping, "mcp-protocol-version: 2025-06-18"));

    // GET /mcp SSE without Mcp-Session-Id or MCP-Protocol-Version defaults to 2025-06-18.
    {
        use std::io::{BufRead, BufReader};
        let mut sse = TcpStream::connect(("127.0.0.1", port)).expect("connect sse");
        let _ = sse.set_read_timeout(Some(Duration::from_secs(2)));
        write!(
            sse,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .expect("write sse");
        let mut br = BufReader::new(sse);
        let mut status_line = String::new();
        br.read_line(&mut status_line).expect("read sse status");
        assert!(status_line.starts_with("HTTP/1.1 200"), "Expected 200 SSE, got {status_line}");
        let mut saw_proto = false;
        let mut saw_epoch = false;
        let mut saw_connected = false;
        for _ in 0..24 {
            let mut line = String::new();
            if br.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if lower.contains("mcp-protocol-version: 2025-06-18") {
                saw_proto = true;
            }
            if lower.contains("x-arkpet-auth-epoch: 2") {
                saw_epoch = true;
            }
            if line.contains(": connected") {
                saw_connected = true;
                break;
            }
        }
        assert!(saw_proto && saw_epoch && saw_connected, "SSE missing default proto/epoch/connected");
    }

    let (st_del, hdrs_del, _) = http_send(
        port,
        "DELETE",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok}")), ("Mcp-Session-Id", &sid)],
        "",
    );
    assert_eq!(st_del, 204);
    assert!(head_has(&hdrs_del, "mcp-protocol-version: 2025-06-18"));

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_stale_session_returns_404_never_400_and_no_stateless_rehydrate() {
    let (srv, _store, dir, tok) = start_live("stale_404");
    let port = srv.bound_port();

    // 1. Valid-format evicted session ID with valid epoch=2 token rehydrates seamlessly (Option B).
    let (st_ok, _, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", "pet_evicted_valid_01"),
        ],
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
    );
    assert_eq!(st_ok, 200);

    // 2. Malformed session ID -> 404 + reconnect headers.
    let (st, hdrs, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", "bad/sid"),
        ],
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
    );
    assert_eq!(st, 404);
    assert!(head_has(&hdrs, "x-arkpet-reconnect: reinitialize"));
    assert!(head_has(&hdrs, "x-arkpet-auth-epoch: 2"));

    // 3. Active session with stale epoch in session_epochs -> 404.
    let exp = now_epoch_f64() + MCP_SESSION_TTL_SEC;
    {
        let mut sec = super::super::write_rwlock(&srv.state.session_security);
        sec.active_sessions.insert("pet_old_epoch_sid".into(), exp);
        sec.session_epochs.insert("pet_old_epoch_sid".into(), 1);
    }
    let (st2, hdrs2, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", "pet_old_epoch_sid"),
        ],
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    );
    assert_eq!(st2, 404);
    assert!(head_has(&hdrs2, "x-arkpet-reconnect: reinitialize"));
    assert!(head_has(&hdrs2, "x-arkpet-auth-epoch: 2"));

    // 4. Explicitly deleted session (DELETE /mcp) -> 404 + reconnect headers.
    let (st_del, _, _) = http_send(
        port,
        "DELETE",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Mcp-Session-Id", "pet_evicted_valid_01"),
        ],
        "",
    );
    assert_eq!(st_del, 204);
    let (st3, hdrs3, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", "pet_evicted_valid_01"),
        ],
        r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
    );
    assert_eq!(st3, 404);
    assert!(head_has(&hdrs3, "x-arkpet-reconnect: reinitialize"));
    assert!(head_has(&hdrs3, "x-arkpet-auth-epoch: 2"));

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_funnel_request_forces_connection_close_to_avoid_502_race() {
    let (srv, _store, dir, tok) = start_live("funnel_close");
    let port = srv.bound_port();
    let send_raw = |funnel: bool| -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect loopback");
        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let extra = if funnel { "Tailscale-Funnel-Request: ?1\r\n" } else { "" };
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\n{extra}Content-Type: application/json\r\nConnection: keep-alive\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).expect("write request");
        let mut buf = [0u8; 4096];
        let n = s.read(&mut buf).expect("read response");
        String::from_utf8_lossy(&buf[..n]).into_owned()
    };

    let funnel_resp = send_raw(true);
    let funnel_head = funnel_resp.split_once("\r\n\r\n").map(|(h, _)| h).unwrap_or(&funnel_resp);
    assert!(funnel_head.starts_with("HTTP/1.1 200"));
    assert!(head_has(funnel_head, "connection: close"), "expected Connection: close for Funnel req: {funnel_head}");

    let local_resp = send_raw(false);
    let local_head = local_resp.split_once("\r\n\r\n").map(|(h, _)| h).unwrap_or(&local_resp);
    assert!(local_head.starts_with("HTTP/1.1 200"));
    assert!(head_has(local_head, "connection: keep-alive"), "expected Connection: keep-alive for local req: {local_head}");

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_protocol_2024_and_batch_rejected_400_with_reconnect_headers() {
    let (srv, store, dir, tok) = start_live("proto_batch_400");
    let port = srv.bound_port();

    // Batch array rejected 400 + reconnect headers.
    let (st_batch, hdrs_batch, body_batch) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok}")), ("Content-Type", "application/json")],
        r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
    );
    assert_eq!(st_batch, 400);
    assert!(head_has(&hdrs_batch, "x-arkpet-min-protocol: 2025-06-18"));
    assert!(head_has(&hdrs_batch, "x-arkpet-supported-versions: 2025-11-25,2025-06-18"));
    assert!(head_has(&hdrs_batch, "x-arkpet-reconnect: reinitialize"));
    assert_eq!(serde_json::from_str::<Value>(&body_batch).unwrap()["error"]["code"], -32600);

    // 2024-11-05 rejected 400 + reconnect headers.
    let (st_2024, hdrs_2024, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok}")),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", "2024-11-05"),
        ],
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    );
    assert_eq!(st_2024, 400);
    assert!(head_has(&hdrs_2024, "x-arkpet-min-protocol: 2025-06-18"));
    assert!(head_has(&hdrs_2024, "x-arkpet-reconnect: reinitialize"));

    // Missing Mcp-Session-Id on non-initialize POST rejected 400 + reconnect headers.
    let (st_nosess, hdrs_nosess, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok}")), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#,
    );
    assert_eq!(st_nosess, 400);
    assert!(head_has(&hdrs_nosess, "x-arkpet-reconnect: reinitialize"));

    // ws_approval_status accepts only approvalId (rejects legacy id-only).
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(Arc::clone(&store), tx);
    let scopes = vec!["ws:read".to_string()];
    let mut legacy_args = Map::new();
    legacy_args.insert("id".into(), json!("apr_test_1"));
    let legacy_res = execute_leaf_tool_with_session(&state, "ws_approval_status", &legacy_args, &scopes, "s1");
    assert_eq!(legacy_res["ok"], false);
    let mut ok_args = Map::new();
    ok_args.insert("approvalId".into(), json!("apr_nonexistent"));
    let new_res = execute_leaf_tool_with_session(&state, "ws_approval_status", &ok_args, &scopes, "s1");
    assert!(new_res.get("error").is_some());
    let _ = handle_post_mcp_body(&state, "", &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }), &scopes);

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_empty_client_id_and_empty_scope_fail_closed() {
    let dir = std::env::temp_dir().join(format!("rust_pet_m4_failclosed_{}", new_id("f")));
    let _ = std::fs::create_dir_all(&dir);
    let future = now_epoch_f64() + 3600.0;
    std::fs::write(
        dir.join("assistant.json"),
        serde_json::to_string(&json!({
            "version": 1,
            "mcp": {
                "authEpoch": CURRENT_AUTH_EPOCH,
                "oauthTokens": [
                    {
                        "accessToken": "pet_at_noscope",
                        "refreshToken": "pet_rt_noscope",
                        "clientId": "cli_a",
                        "scope": "",
                        "authEpoch": CURRENT_AUTH_EPOCH,
                        "expiresAt": future
                    },
                    {
                        "accessToken": "pet_at_nocid",
                        "refreshToken": "pet_rt_nocid",
                        "clientId": "",
                        "scope": "pet:read",
                        "authEpoch": CURRENT_AUTH_EPOCH,
                        "expiresAt": future
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let store = AssistantStore::load(&dir);

    // Empty scope yields Vec::new() (fail-closed).
    assert_eq!(store.verify_bearer_token("pet_at_noscope"), Some(Vec::new()));
    // Empty clientId fails refresh_access_token even if caller passes empty client_id.
    assert!(store.refresh_access_token("pet_rt_nocid", "").is_none());

    let port = alloc_port();
    store.update_mcp_config(&json!({ "enabled": true, "port": port }));
    let (tx, _rx) = mpsc::channel();
    let srv = McpServerHandle::start(Arc::new(store), dir.clone(), tx, json!({ "petId": "amiya" }));
    let (_, hdrs_init, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", "Bearer pet_at_noscope"), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    let sid = header_value(&hdrs_init, "Mcp-Session-Id").expect("session header");
    let (st_403, hdrs_403, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", "Bearer pet_at_noscope"),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &sid),
        ],
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    );
    assert_eq!(st_403, 403);
    assert!(head_has(&hdrs_403, "error=\"insufficient_scope\""));

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_cross_principal_delete_mcp_returns_403_and_keeps_session_active() {
    let (srv, store, dir, _tok) = start_live("del_xprin");
    let port = srv.bound_port();
    let pair_a = store.create_token_pair("cli_a", "pet:read pet:write");
    let tok_a = pair_a["access_token"].as_str().unwrap().to_string();
    let pair_b = store.create_token_pair("cli_b", "pet:read pet:write");
    let tok_b = pair_b["access_token"].as_str().unwrap().to_string();

    let (st_init, hdrs_init, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok_a}")), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st_init, 200);
    let sid = header_value(&hdrs_init, "Mcp-Session-Id").expect("session header");

    let (st_del_b, _, _) = http_send(
        port,
        "DELETE",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok_b}")), ("Mcp-Session-Id", &sid)],
        "",
    );
    assert_eq!(st_del_b, 403, "cross-principal DELETE /mcp must return 403");

    let (st_ping_a, _, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok_a}")),
            ("Content-Type", "application/json"),
            ("Mcp-Session-Id", &sid),
        ],
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
    );
    assert_eq!(st_ping_a, 200, "victim session must remain active after rejected DELETE");

    let (st_del_a, _, _) = http_send(
        port,
        "DELETE",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok_a}")), ("Mcp-Session-Id", &sid)],
        "",
    );
    assert_eq!(st_del_a, 204, "owner DELETE /mcp must succeed");

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m4_cross_principal_or_empty_scope_get_sse_returns_403() {
    let dir = std::env::temp_dir().join(format!("rust_pet_m4_sse403_{}", new_id("sse")));
    let _ = std::fs::create_dir_all(&dir);
    let future = now_epoch_f64() + 3600.0;
    std::fs::write(
        dir.join("assistant.json"),
        serde_json::to_string(&json!({
            "version": 1,
            "mcp": {
                "authEpoch": CURRENT_AUTH_EPOCH,
                "oauthTokens": [{
                    "accessToken": "pet_at_sse_empty",
                    "refreshToken": "pet_rt_sse_empty",
                    "clientId": "cli_empty",
                    "scope": "",
                    "authEpoch": CURRENT_AUTH_EPOCH,
                    "expiresAt": future
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let store = Arc::new(AssistantStore::load(&dir));
    let port = alloc_port();
    store.update_mcp_config(&json!({ "enabled": true, "port": port }));
    let pair_a = store.create_token_pair("cli_a", "pet:read");
    let tok_a = pair_a["access_token"].as_str().unwrap().to_string();
    let pair_b = store.create_token_pair("cli_b", "pet:read");
    let tok_b = pair_b["access_token"].as_str().unwrap().to_string();
    let (tx, _rx) = mpsc::channel();
    let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));

    let (st_empty, hdrs_empty, _) = http_send(
        port,
        "GET",
        "/mcp",
        &[("Authorization", "Bearer pet_at_sse_empty"), ("Accept", "text/event-stream")],
        "",
    );
    assert_eq!(st_empty, 403, "empty-scope GET /mcp SSE must return 403");
    assert!(head_has(&hdrs_empty, "error=\"insufficient_scope\""));

    let (st_init, hdrs_init, _) = http_send(
        port,
        "POST",
        "/mcp",
        &[("Authorization", &format!("Bearer {tok_a}")), ("Content-Type", "application/json")],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
    );
    assert_eq!(st_init, 200);
    let sid = header_value(&hdrs_init, "Mcp-Session-Id").expect("session header");

    let (st_xprin, _, _) = http_send(
        port,
        "GET",
        "/mcp",
        &[
            ("Authorization", &format!("Bearer {tok_b}")),
            ("Accept", "text/event-stream"),
            ("Mcp-Session-Id", &sid),
        ],
        "",
    );
    assert_eq!(st_xprin, 403, "cross-principal GET /mcp SSE must return 403");

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}