use super::*;

    #[test]
    fn test_http_get_mcp_sse_and_405_without_accept() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};

        let free_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let dir = std::env::temp_dir().join(format!("rust_pet_sse_test_{}", crate::core::assistant::new_id("se")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
        let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
        let (tx, _rx) = mpsc::channel();

        let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
        let port = srv.state.bound_port.load(Ordering::Relaxed);

        let mut s405 = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s405.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            s405,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ).unwrap();
        let mut r405 = String::new();
        std::io::Read::read_to_string(&mut s405, &mut r405).unwrap();
        assert!(r405.starts_with("HTTP/1.1 405"), "Expected 405, got: {r405}");

        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(
            sse,
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nAccept: text/event-stream\r\n\r\n"
        ).unwrap();
        let mut br = BufReader::new(sse);
        let mut status_line = String::new();
        br.read_line(&mut status_line).unwrap();
        assert!(status_line.starts_with("HTTP/1.1 200"), "Expected 200 SSE, got: {status_line}");
        let mut saw_ct = false;
        let mut saw_connected = false;
        for _ in 0..16 {
            let mut line = String::new();
            if br.read_line(&mut line).unwrap_or(0) == 0 { break; }
            if line.to_ascii_lowercase().contains("text/event-stream") { saw_ct = true; }
            if line.contains(": connected") { saw_connected = true; break; }
        }
        assert!(saw_ct && saw_connected, "Expected text/event-stream & ': connected' comment");
        drop(br);

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_status_json_reports_code_mode_and_tunnel_wave8_flags() {
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_status_json_{}",
            crate::core::assistant::new_id("s")
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.set_tunnel_desired(true);
        let (tx, _rx) = mpsc::channel();
        let srv = McpServerHandle::start_with_enabled(store, dir.clone(), tx, json!({}), false);
        let st = srv.status_json();
        assert_eq!(st["toolCount"], 2);
        let names: Vec<&str> = st["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(names, vec!["mcp_search", "mcp_execute"]);
        assert!(st.get("compactTools").is_none());
        assert_eq!(st["tunnel"]["opInflight"], false);
        assert_eq!(st["tunnel"]["tunnelDesired"], true);
        assert_eq!(st["lastPublicProbeOk"], false);
        assert_eq!(st["lastPublicProbeMs"], 0);
        assert_eq!(st["consecutivePublicFails"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_m2_queue_wait_expiry_boundary() {
        assert!(!is_queue_wait_expired(0));
        assert!(!is_queue_wait_expired(7_999));
        assert!(!is_queue_wait_expired(8_000));
        assert!(is_queue_wait_expired(8_001));
    }

    #[test]
    fn test_m15_single_instance_funnel_guard_logic() {
        assert!(is_pet_mcp_health_response(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true,\"server\":\"antigravity-pet-assistant\"}"
        ));
        assert!(!is_pet_mcp_health_response("HTTP/1.1 200 OK\r\n\r\n{\"ok\":true,\"server\":\"other\"}"));
        assert!(!is_pet_mcp_health_response("HTTP/1.1 503 Service Unavailable\r\n\r\n"));
        assert!(should_start_tunnel_warmup(false, false));
        assert!(should_start_tunnel_warmup(false, true));
        assert!(should_start_tunnel_warmup(true, false));
        assert!(!should_start_tunnel_warmup(true, true));
    }

    #[test]
    fn test_m21_health_public_vs_detail_requires_auth_and_sets_request_id() {
        let free_port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_health_detail_{}",
            crate::core::assistant::new_id("hd")
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        store.update_mcp_config(&json!({ "enabled": true, "port": free_port }));
        let tok = store.get_mcp_config()["token"].as_str().unwrap().to_string();
        let (tx, _rx) = mpsc::channel();
        let srv = McpServerHandle::start(store, dir.clone(), tx, json!({ "petId": "amiya" }));
        let port = srv.state.bound_port.load(Ordering::Relaxed);

        let send_raw = |raw_req: &str| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(raw_req.as_bytes()).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };

        // 1. Public /health stays 200 without auth and includes X-Request-Id.
        let r_pub = send_raw(&format!(
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r_pub.starts_with("HTTP/1.1 200"), "got: {r_pub}");
        assert!(r_pub.contains("X-Request-Id: r0"), "missing X-Request-Id: {r_pub}");
        assert!(r_pub.contains("antigravity-pet-assistant"));

        // 2. /health?detail=1 MUST return 401 without token even from 127.0.0.1.
        let r_unauth = send_raw(&format!(
            "GET /health?detail=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r_unauth.starts_with("HTTP/1.1 401"), "expected 401, got: {r_unauth}");

        // 3. /health?detail=1 with valid Bearer token returns 200 with structured telemetry.
        let r_auth = send_raw(&format!(
            "GET /health?detail=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
        ));
        assert!(r_auth.starts_with("HTTP/1.1 200"), "expected 200, got: {r_auth}");
        assert!(r_auth.contains("\"workerPoolSize\":48"), "missing workerPoolSize: {r_auth}");
        assert!(r_auth.contains("\"recentRequests\":["), "missing recentRequests: {r_auth}");

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

#[test]
fn test_m0_r1_keep_alive_backpressure_cutoff() {
    assert!(should_allow_keep_alive(0, 64, false, false));
    assert!(!should_allow_keep_alive(63, 64, false, false), "last request must close");
    assert!(!should_allow_keep_alive(0, 64, true, false), "stopping must close");
    assert!(!should_allow_keep_alive(0, 64, false, true), "saturated pool (active >= max && queued > 0) must close");
}

#[test]
fn test_m0_r2_abort_mid_startup_clears_bound_addr_and_port() {
    let dir = std::env::temp_dir().join(format!("rust_pet_m0r2_{}", crate::core::assistant::new_id("r2")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let (tx, _rx) = mpsc::channel();
    let state = Arc::new(McpState::new_for_test(Arc::clone(&store), tx));
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    state.bound_port.store(port, Ordering::SeqCst);
    *lock_mutex(&state.bound_addr) = Some(listener.local_addr().unwrap());
    state.stop_flag.store(true, Ordering::SeqCst);

    McpServerHandle::finish_listener_startup(&state, listener, port, false);
    assert!(!state.running.load(Ordering::Acquire));
    assert_eq!(state.bound_port.load(Ordering::Acquire), 0);
    assert!(lock_mutex(&state.bound_addr).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
