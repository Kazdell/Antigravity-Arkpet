//! Wave 8 integration & stress tests: 5 concurrent high-intensity chats,
//! immediate Windows port re-bind after shutdown, and rate-limit anti-double-counting.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Barrier};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::core::assistant::{new_id, AssistantStore};

use super::http_router::handle_post_mcp_body;
use super::rate_limit::{MAX_ANON_CMDS_PER_MIN, MAX_CMDS_PER_CHAT_PER_MIN};
use super::{McpServerHandle, McpState};

fn http_post_json(
    port: u16,
    token: &str,
    session_id: Option<&str>,
    body: &Value,
) -> Result<(u16, Option<String>, Value), String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| format!("connect failed: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let payload = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let mut req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        payload.len()
    );
    if let Some(sid) = session_id {
        req.push_str(&format!("Mcp-Session-Id: {sid}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).map_err(|e| format!("write hdr: {e}"))?;
    stream.write_all(&payload).map_err(|e| format!("write body: {e}"))?;
    stream.flush().map_err(|e| format!("flush: {e}"))?;

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| format!("read resp: {e}"))?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| format!("missing header terminator in {} bytes", raw.len()))?;
    let head_str = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head_str.lines();
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("invalid status line: {status_line}"))?;
    let mut resp_sid = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("Mcp-Session-Id") {
                resp_sid = Some(v.trim().to_string());
            }
        }
    }
    let json_body: Value = serde_json::from_slice(&raw[split + 4..])
        .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&raw[split + 4..]).to_string() }));
    Ok((status, resp_sid, json_body))
}

#[test]
fn test_5_concurrent_high_intensity_chats_with_sse_and_fast_shutdown() {
    let free_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dir = std::env::temp_dir().join(format!("rust_pet_stress5_{}", new_id("s5")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
    let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
    let (tx, _rx) = mpsc::channel();

    let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
    let port = srv.bound_port();
    assert_eq!(port, free_port);

    // 1. Initialize 5 distinct chat sessions + hold 5 concurrent SSE streams open.
    let mut sessions = Vec::with_capacity(5);
    let mut sse_streams = Vec::with_capacity(5);
    let stop_sse = Arc::new(AtomicBool::new(false));
    for c in 0..5 {
        let (st, sid_opt, _) = http_post_json(
            port,
            &tok,
            None,
            &json!({ "jsonrpc": "2.0", "id": c + 1, "method": "initialize", "params": {} }),
        )
        .unwrap();
        assert_eq!(st, 200);
        let sid = sid_opt.expect("initialize must return Mcp-Session-Id");
        sessions.push(sid.clone());

        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            sse,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nMcp-Session-Id: {sid}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();
        let mut br = BufReader::new(sse);
        let mut status_line = String::new();
        br.read_line(&mut status_line).unwrap();
        assert!(status_line.starts_with("HTTP/1.1 200"), "SSE {c} failed: {status_line}");
        let mut connected = false;
        for _ in 0..16 {
            let mut line = String::new();
            if br.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if line.contains(": connected") {
                connected = true;
                break;
            }
        }
        assert!(connected, "SSE stream {c} never received : connected");
        let stop_flag = Arc::clone(&stop_sse);
        sse_streams.push(thread::spawn(move || {
            let _ = br.get_ref().set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; 256];
            while !stop_flag.load(Ordering::Acquire) {
                let _ = br.read(&mut buf);
            }
        }));
    }

    // 2. Fire 3 parallel request workers per chat = 15 simultaneous POST workers (+ 5 SSE = 20 conns).
    let barrier = Arc::new(Barrier::new(15));
    let ok_execs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut workers = Vec::with_capacity(15);
    for (c_idx, sid) in sessions.iter().enumerate() {
        for w_idx in 0..3 {
            let b = Arc::clone(&barrier);
            let ok_ctr = Arc::clone(&ok_execs);
            let t = tok.clone();
            let s = sid.clone();
            workers.push(thread::spawn(move || {
                b.wait();
                for round in 0..3 {
                    // Alternate tools/list and mcp_execute running JS calling api.pet.status()
                    let req = if round == 0 && w_idx == 0 {
                        json!({ "jsonrpc": "2.0", "id": 100 + round, "method": "tools/list" })
                    } else {
                        json!({
                            "jsonrpc": "2.0",
                            "id": c_idx * 100 + w_idx * 10 + round,
                            "method": "tools/call",
                            "params": {
                                "name": "mcp_execute",
                                "arguments": {
                                    "code": "const p = api.pet.status(); return { pet: p.petId, ok: true };"
                                }
                            }
                        })
                    };
                    let (status, _, body) = http_post_json(port, &t, Some(&s), &req)
                        .unwrap_or_else(|e| panic!("chat {c_idx} worker {w_idx} round {round}: {e}"));
                    assert_eq!(status, 200, "unexpected HTTP {status} body={body}");
                    if let Some(text) = body["result"]["content"][0]["text"].as_str() {
                        let inner: Value = serde_json::from_str(text).unwrap_or(Value::Null);
                        if inner["ok"] == true {
                            ok_ctr.fetch_add(1, Ordering::Relaxed);
                        } else {
                            // M1 lowers MAX_CONCURRENT_CODE_EXEC to 10 (< 15 concurrent workers),
                            // so overflow calls must fail fast with structured BUSY rather than hanging.
                            assert_eq!(inner["code"], "BUSY", "unexpected tool error: {inner}");
                        }
                    }
                }
            }));
        }
    }

    for w in workers {
        w.join().unwrap();
    }
    assert!(
        ok_execs.load(Ordering::Relaxed) >= 20,
        "expected majority of mcp_execute calls to succeed under 15-worker burst"
    );

    stop_sse.store(true, Ordering::Release);
    let (done_tx, done_rx) = mpsc::channel();
    thread::spawn(move || {
        srv.stop();
        let _ = done_tx.send(());
    });
    assert!(
        done_rx.recv_timeout(Duration::from_millis(1500)).is_ok(),
        "shutdown exceeded 1.5s"
    );

    for s in sse_streams {
        let _ = s.join();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_shutdown_listener_releases_exact_port_immediately_no_fallback_to_zero() {
    let free_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dir = std::env::temp_dir().join(format!("rust_pet_rebind_{}", new_id("rb")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
    let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
    let (tx, _rx) = mpsc::channel();

    let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
    assert_eq!(srv.bound_port(), free_port);

    // Send an initialize request to ensure the listener is actively serving
    let (st, _, _) = http_post_json(
        free_port,
        &tok,
        None,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    )
    .unwrap();
    assert_eq!(st, 200);

    // Restart listener twice and confirm it re-binds the EXACT same port immediately
    for _ in 0..2 {
        assert!(srv.restart_listener(), "restart_listener failed");
        assert_eq!(
            srv.bound_port(),
            free_port,
            "listener fell back to random port instead of re-binding {free_port}"
        );
    }

    srv.stop();
    // Port must be free immediately for a fresh TcpListener::bind
    let rebound = TcpListener::bind(("127.0.0.1", free_port));
    assert!(rebound.is_ok(), "port {free_port} still occupied after stop()");
    drop(rebound);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_rate_limit_no_double_counting_zero_api_costs_1_five_api_costs_5() {
    let dir = std::env::temp_dir().join(format!("rust_pet_rl_exact_{}", new_id("re")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(store, tx);
    let scopes = vec!["pet:read".into(), "pet:write".into()];

    // Case 1: 0 api.* calls in mcp_execute -> router charges 1, bindings charges 0 (total = 1)
    let (_, _, sid0_opt) = handle_post_mcp_body(
        &state,
        "",
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        &scopes,
    );
    let sid0 = sid0_opt.expect("init sid0");
    // Simulate router charging 1 + running mcp_execute with 0 api.* calls
    assert!(state.check_tool_cmd_rate(&sid0, 1).is_ok());
    let (st0, resp0, _) = handle_post_mcp_body(
        &state,
        &sid0,
        &json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "mcp_execute", "arguments": { "code": "return 40 + 2;" } }
        }),
        &scopes,
    );
    assert_eq!(st0, 200);
    assert_eq!(resp0.unwrap()["result"]["isError"], false);
    // Remaining budget for sid0 must be MAX_CMDS_PER_CHAT_PER_MIN - 1
    assert!(state.check_tool_cmd_rate(&sid0, MAX_CMDS_PER_CHAT_PER_MIN - 1).is_ok());
    assert!(state.check_tool_cmd_rate(&sid0, 1).is_err());

    // Case 2: 5 api.* calls in mcp_execute -> router charges 1, bindings charges 4 (total = 5, NOT 6)
    let (_, _, sid5_opt) = handle_post_mcp_body(
        &state,
        "",
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        &scopes,
    );
    let sid5 = sid5_opt.expect("init sid5");
    assert!(state.check_tool_cmd_rate(&sid5, 1).is_ok());
    let (st5, resp5, _) = handle_post_mcp_body(
        &state,
        &sid5,
        &json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {
                "name": "mcp_execute",
                "arguments": {
                    "code": "for (let i = 0; i < 5; i++) { api.pet.status(); } return { n: 5 };"
                }
            }
        }),
        &scopes,
    );
    assert_eq!(st5, 200);
    assert_eq!(resp5.unwrap()["result"]["isError"], false);
    // Remaining budget for sid5 must be EXACTLY MAX_CMDS_PER_CHAT_PER_MIN - 5
    assert!(
        state.check_tool_cmd_rate(&sid5, MAX_CMDS_PER_CHAT_PER_MIN - 5).is_ok(),
        "5 api.* calls must cost 5 points total, not 6"
    );
    assert!(state.check_tool_cmd_rate(&sid5, 1).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_anonymous_mcp_execute_charges_anon_bucket_for_all_api_calls() {
    let dir = std::env::temp_dir().join(format!("rust_pet_rl_anon_{}", new_id("ra")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = McpState::new_for_test(store, tx);
    let scopes = vec!["pet:read".into(), "pet:write".into()];

    let payload = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {
            "name": "mcp_execute",
            "arguments": {
                "code": "for (let i = 0; i < 5; i++) { api.pet.status(); } return { ok: true };"
            }
        }
    });
    // M4: HTTP POST /mcp without Mcp-Session-Id is rejected with 400.
    let (st_http, _, new_sid) = handle_post_mcp_body(&state, "", &payload, &scopes);
    assert_eq!(st_http, 400);
    assert!(new_sid.is_none());

    // Direct JSON-RPC dispatch with empty session still charges all 5 calls to __anon__.
    assert!(state.check_tool_cmd_rate("", 1).is_ok());
    let resp = super::code_mode::rpc::handle_jsonrpc_with_session(&state, &payload, &scopes, "");
    assert_eq!(resp.unwrap()["result"]["isError"], false);

    // Remaining __anon__ budget must be EXACTLY MAX_ANON_CMDS_PER_MIN - 5
    assert!(
        state.check_tool_cmd_rate("", MAX_ANON_CMDS_PER_MIN - 5).is_ok(),
        "anonymous 5-call script must leave MAX_ANON_CMDS_PER_MIN - 5"
    );
    assert!(
        state.check_tool_cmd_rate("", 1).is_err(),
        "anonymous 5-call script bypassed __anon__ bucket for calls 2..5"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_m22_8_parallel_clients_burst_sse_last_event_id_and_delete_race() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    let free_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let dir = std::env::temp_dir().join(format!("rust_pet_m22_{}", new_id("m22")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    store.update_mcp_config(&json!({
        "enabled": true,
        "port": free_port
    }));
    let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
    let (tx, _rx) = mpsc::channel();
    let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
    let port = srv.bound_port();

    // 1. 8 distinct client sessions + parallel barrier burst POST /mcp.
    let mut sessions = Vec::with_capacity(8);
    for idx in 0..8 {
        let init = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": { "name": format!("c{idx}"), "version": "1.0" } }
        });
        let (st, sid_opt, _) = http_post_json(port, &tok, None, &init).unwrap();
        assert_eq!(st, 200);
        sessions.push(sid_opt.expect("initialize must issue Mcp-Session-Id"));
    }
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::with_capacity(8);
    for sid in &sessions {
        let sid = sid.clone();
        let b = Arc::clone(&barrier);
        let t = tok.clone();
        handles.push(thread::spawn(move || {
            b.wait();
            for r in 0..3 {
                let ping = json!({ "jsonrpc": "2.0", "id": 10 + r, "method": "ping" });
                let (pst, _, _) = http_post_json(port, &t, Some(&sid), &ping).unwrap();
                assert_eq!(pst, 200);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(sessions.len(), 8);

    // 2. SSE Last-Event-ID resumability & targeted session isolation (M8) + protocol echo (M9).
    let target_sid = &sessions[0];
    let other_sid = &sessions[1];
    srv.state.push_sse_event_targeted("notifications/for_other", json!({ "k": 1 }), Some(other_sid));
    srv.state.push_sse_event_targeted("notifications/for_target", json!({ "k": 2 }), Some(target_sid));
    srv.state.push_sse_event("notifications/broadcast", json!({ "k": 3 }));

    let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
    sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    write!(
        sse,
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: text/event-stream\r\nMcp-Session-Id: {target_sid}\r\nMCP-Protocol-Version: 2025-11-25\r\nLast-Event-ID: 0\r\n\r\n"
    ).unwrap();
    let mut br = BufReader::new(sse);
    let mut saw_proto = false;
    let mut saw_target = false;
    let mut saw_broadcast = false;
    let mut saw_other = false;
    for _ in 0..40 {
        let mut line = String::new();
        if br.read_line(&mut line).unwrap_or(0) == 0 { break; }
        if line.contains("MCP-Protocol-Version: 2025-11-25") { saw_proto = true; }
        if line.contains("notifications/for_target") { saw_target = true; }
        if line.contains("notifications/broadcast") { saw_broadcast = true; }
        if line.contains("notifications/for_other") { saw_other = true; }
        if saw_target && saw_broadcast { break; }
    }
    assert!(saw_proto, "SSE must echo MCP-Protocol-Version");
    assert!(saw_target && saw_broadcast, "Last-Event-ID must replay missed targeted & broadcast events");
    assert!(!saw_other, "targeted event for other_sid must NOT leak to target_sid");
    drop(br);

    // 3. DELETE /mcp -> revoked_sessions returns 404 (M4: no stateless rehydration).
    let del_sid = &sessions[2];
    let mut s_del = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s_del.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    write!(
        s_del,
        "DELETE /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nMcp-Session-Id: {del_sid}\r\nConnection: close\r\n\r\n"
    ).unwrap();
    let mut del_resp = String::new();
    let _ = s_del.read_to_string(&mut del_resp);
    assert!(del_resp.starts_with("HTTP/1.1 204"), "DELETE /mcp failed: {del_resp}");

    let (post_after_del, _, _) = http_post_json(
        port,
        &tok,
        Some(del_sid),
        &json!({ "jsonrpc": "2.0", "id": 99, "method": "ping" }),
    ).unwrap();
    assert_eq!(post_after_del, 404, "revoked session must NOT resurrect immediately after DELETE /mcp");

    // 4. Per-session concurrency cap (M4) returns 429 + Retry-After: 2.
    let cap_sid = &sessions[3];
    let mut held = Vec::new();
    for _ in 0..super::rate_limit::MAX_INFLIGHT_PER_SESSION {
        held.push(super::rate_limit::SessionInflightGuard::try_acquire(&srv.state, cap_sid).unwrap());
    }
    let mut s429 = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s429.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let body429 = r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#;
    write!(
        s429,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nMcp-Session-Id: {cap_sid}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body429}",
        body429.len()
    ).unwrap();
    let mut resp429 = String::new();
    let _ = s429.read_to_string(&mut resp429);
    assert!(resp429.starts_with("HTTP/1.1 429"), "expected 429, got: {resp429}");
    assert!(resp429.contains("Retry-After: 2"), "missing Retry-After: {resp429}");
    drop(held);

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
