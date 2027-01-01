//! Wave M4 deterministic tests (part 2): Funnel close, protocol/batch 400, scope & cross-principal guards.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::core::assistant::{new_id, now_epoch_f64, AssistantStore, CURRENT_AUTH_EPOCH};

use super::super::http_router::handle_post_mcp_body;
use super::super::lifecycle::McpServerHandle;
use super::super::tools::execute_leaf_tool_with_session;
use super::super::McpState;
use super::wave_m4::{alloc_port, head_has, header_value, http_send, start_live};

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
