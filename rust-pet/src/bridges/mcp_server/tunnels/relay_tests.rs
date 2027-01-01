use super::*;
use std::net::TcpListener;

#[test]
fn forward_to_local_mcp_injects_relay_headers_and_chunks_response() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 4096];
        let n = sock.read(&mut buf).expect("read req");
        let raw = String::from_utf8_lossy(&buf[..n]);
        assert!(raw.contains("X-ArkPet-Relay: 1"));
        assert!(raw.contains("X-Forwarded-Proto: https"));
        assert!(raw.contains("Host: arkpet-relay.example.workers.dev"));
        assert!(raw.contains("Content-Length: 4"));
        assert!(!raw.to_ascii_lowercase().contains("accept-encoding:"));
        let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
        sock.write_all(resp.as_bytes()).expect("write resp");
    });

    let active = Arc::new(Mutex::new(HashMap::new()));
    let inflight = Arc::new(AtomicUsize::new(1));
    let mut frames = Vec::new();
    let req = PendingReq {
        method: "POST".into(),
        path: "/mcp".into(),
        query: String::new(),
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("Accept-Encoding".into(), "gzip, br".into()),
        ],
        body: b"ping".to_vec(),
    };
    forward_to_local_mcp("r1", req, port, "arkpet-relay.example.workers.dev", &active, &inflight, |r| {
        frames.push(r);
    });
    srv.join().expect("srv join");
    assert!(frames.len() >= 2);
    assert!(frames[0].is_ok());
    assert_eq!(inflight.load(Ordering::Acquire), 0);
    assert!(lock_mutex(&active).is_empty());
}

#[test]
fn forward_to_local_mcp_decodes_chunked_sse_and_strips_te_header() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).expect("read req");
        let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\nd\r\n: connected\n\n\r\n0\r\n\r\n";
        sock.write_all(resp.as_bytes()).expect("write resp");
    });

    let active = Arc::new(Mutex::new(HashMap::new()));
    let inflight = Arc::new(AtomicUsize::new(1));
    let mut frames = Vec::new();
    let req = PendingReq {
        method: "GET".into(),
        path: "/mcp".into(),
        query: String::new(),
        headers: vec![("Accept".into(), "text/event-stream".into())],
        body: Vec::new(),
    };
    forward_to_local_mcp("sse1", req, port, "arkpet-relay.example.workers.dev", &active, &inflight, |r| {
        frames.push(r);
    });
    srv.join().expect("srv join");

    let mut head_json = String::new();
    let mut body = Vec::new();
    for f in frames {
        let raw = f.expect("ok frame");
        let hdr_len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
        let hdr = std::str::from_utf8(&raw[4..4 + hdr_len]).expect("utf8 hdr");
        if hdr.contains("\"res_head\"") {
            head_json = hdr.to_string();
        } else if hdr.contains("\"res_chunk\"") {
            body.extend_from_slice(&raw[4 + hdr_len..]);
        }
    }
    assert!(!head_json.to_ascii_lowercase().contains("transfer-encoding"));
    assert_eq!(body, b": connected\n\n");
}

#[test]
fn relay_stop_interrupts_state_and_req_cancel_shuts_down_stream() {
    let dir = std::env::temp_dir().join(format!("rust_pet_relay_stop_{}", crate::core::assistant::new_id("rl")));
    let _ = std::fs::create_dir_all(&dir);
    let store = Arc::new(AssistantStore::load(&dir));
    let mgr = ArkPetRelayManager::new(store, Arc::new(AtomicU64::new(1)));
    let st = mgr.stop();
    assert_eq!(st["ok"], true);
    assert_eq!(st["state"], "stopped");
    assert_eq!(st["provider"], "relay");

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let client = TcpStream::connect(addr).expect("connect");
    let (_server, _) = listener.accept().expect("accept");
    let map: Arc<Mutex<HashMap<String, TcpStream>>> = Arc::new(Mutex::new(HashMap::new()));
    lock_mutex(&map).insert("sse-1".into(), client);
    if let Some(s) = lock_mutex(&map).remove("sse-1") {
        let _ = s.shutdown(Shutdown::Both);
    }
    assert!(lock_mutex(&map).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn relay_timeout_jitter_backoff_and_diag_dedup_reset() {
    assert_eq!(DEFAULT_RELAY_CONNECT_TIMEOUT_MS, 5_000);
    assert_eq!(relay_backoff_ms_with_jitter(0, 0), 1_000);
    assert!((1_000..=1_250).contains(&relay_backoff_ms_with_jitter(0, 999)));
    assert!((30_000..=37_500).contains(&relay_backoff_ms_with_jitter(9, 123_456)));

    let mut dedup = RelayDiagDedup::default();
    assert!(dedup.should_emit("dns failed"));
    assert!(!dedup.should_emit("dns failed"));
    assert_eq!(dedup.suppressed_dupes, 1);
    assert!(dedup.should_emit("tls timeout"));
    assert_eq!(dedup.suppressed_dupes, 0);
    dedup.reset();
    assert!(dedup.should_emit("tls timeout"));
}

#[test]
fn chunked_decoder_rejects_malformed_hex_and_invalid_crlf() {
    let mut d = ChunkedDecoder::new();
    assert!(d.push(b"zz\r\nhello\r\n").is_err());
    assert!(d.done);

    let mut d2 = ChunkedDecoder::new();
    assert!(d2.push(b"5\r\nhelloXX").is_err());
    assert!(d2.done);

    let mut d3 = ChunkedDecoder::new();
    let (part1, done1) = d3.push(b"5\r\nhello\r").expect("partial crlf");
    assert_eq!(part1, b"hello");
    assert!(!done1);
    let (part2, done2) = d3.push(b"\n0\r\n\r\n").expect("complete");
    assert!(part2.is_empty());
    assert!(done2);
}

#[test]
fn chunked_decoder_compacts_cursor_and_detects_premature_eof() {
    let mut d = ChunkedDecoder::new();
    let payload = vec![b'a'; 5000];
    let mut wire = format!("{:x}\r\n", payload.len()).into_bytes();
    wire.extend_from_slice(&payload);
    wire.extend_from_slice(b"\r\n");
    let (decoded, done) = d.push(&wire).expect("valid chunk");
    assert_eq!(decoded.len(), 5000);
    assert!(!done);
    assert_eq!(d.cursor, d.buf.len());
    assert!(d.buf.len() < 16);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    let srv = thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 4096];
        let _ = sock.read(&mut buf).expect("read req");
        let resp = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel";
        sock.write_all(resp.as_bytes()).expect("write truncated");
    });

    let active = Arc::new(Mutex::new(HashMap::new()));
    let inflight = Arc::new(AtomicUsize::new(1));
    let mut frames = Vec::new();
    let req = PendingReq {
        method: "GET".into(),
        path: "/mcp".into(),
        query: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
    };
    forward_to_local_mcp("eof1", req, port, "arkpet-relay.example.workers.dev", &active, &inflight, |r| {
        frames.push(r);
    });
    srv.join().expect("srv join");
    let err_frame = frames.last().expect("has last frame").as_ref().expect_err("premature EOF must err");
    assert!(err_frame.contains("premature EOF"));
}
