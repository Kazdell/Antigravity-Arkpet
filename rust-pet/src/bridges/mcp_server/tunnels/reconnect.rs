//! Non-blocking 1-click Force Reconnect for MCP local listener + Public Tunnel (M23).

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;

use serde_json::{json, Value};

use crate::core::assistant::DEFAULT_MCP_PORT;

use super::super::{lock_mutex, McpState};

struct ReconnectOpGuard(Arc<McpState>);

impl Drop for ReconnectOpGuard {
    fn drop(&mut self) {
        self.0.tunnel.release_op();
        self.0.bump_status_seq();
    }
}

pub(crate) fn spawn_force_reconnect<F>(state: Arc<McpState>, ensure_listener: F) -> Value
where
    F: FnOnce() -> u16 + Send + 'static,
{
    if !state.tunnel.try_acquire_op() {
        return json!({
            "ok": false,
            "error": "Reconnect or tunnel operation already in progress"
        });
    }
    state.bump_status_seq();
    let st = Arc::clone(&state);
    let spawned = thread::Builder::new()
        .name("PetMcpForceReconnect".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let _guard = ReconnectOpGuard(Arc::clone(&st));
            // 1. Ensure local MCP listener is alive (restart if needed).
            let port = ensure_listener();
            let eff_port = if port > 0 { port } else { DEFAULT_MCP_PORT };

            // 2. Reset probe failure state & trigger fast startup/resume probe ramp.
            st.note_mcp_activity();
            st.consecutive_public_fails.store(0, Ordering::Release);
            st.last_public_probe_ok.store(false, Ordering::Release);
            st.fast_probe_gen.fetch_add(1, Ordering::AcqRel);
            {
                let _g = lock_mutex(&st.sse_wake_lock);
                st.sse_wake_cv.notify_all();
            }

            // 3. Force reconnect active tunnel provider + wake FunnelWatchdog immediately.
            let res = st.tunnel.force_reconnect(eff_port);
            let ok = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            crate::core::record_diagnostic(
                "mcp",
                &format!("force_reconnect completed (port={eff_port}, ok={ok})"),
            );
        });
    if spawned.is_err() {
        state.tunnel.release_op();
        state.bump_status_seq();
        return json!({
            "ok": false,
            "error": "Failed to spawn force reconnect worker thread"
        });
    }
    json!({ "ok": true, "pending": true })
}


/// P18: Build a redacted diagnostics JSON bundle safe to copy/share.
pub(crate) fn build_redacted_diagnostics_bundle(
    mut status: Value,
    recent_requests: Vec<super::super::http_transport::StructuredRequestLog>,
) -> String {
    if let Some(obj) = status.as_object_mut() {
        obj.remove("token");
        obj.remove("urlToken");
        if let Some(arr) = obj.get_mut("accessLogs").and_then(|v| v.as_array_mut()) {
            for item in arr.iter_mut() {
                if let Some(s) = item.as_str() {
                    *item = Value::String(crate::core::redact_diagnostic_secrets(s));
                }
            }
        }
        if let Some(arr) = obj.get_mut("diagnostics").and_then(|v| v.as_array_mut()) {
            for item in arr.iter_mut() {
                if let Some(s) = item.as_str() {
                    *item = Value::String(crate::core::redact_diagnostic_secrets(s));
                }
            }
        }
        let reqs: Vec<Value> = recent_requests.iter().filter_map(|r| serde_json::to_value(r).ok()).collect();
        obj.insert("recentRequests".into(), Value::Array(reqs));
    }
    let raw = serde_json::to_string_pretty(&status).unwrap_or_else(|_| "{}".to_string());
    crate::core::redact_diagnostic_secrets(&raw)
}

fn probe_local_http(port: u16, req: &str) -> (bool, u64) {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::{Duration, Instant};

    let t0 = Instant::now();
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else {
        return (false, t0.elapsed().as_millis() as u64);
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    if stream.write_all(req.as_bytes()).is_err() {
        return (false, t0.elapsed().as_millis() as u64);
    }
    let mut buf = [0u8; 1024];
    let mut total = 0usize;
    while total < buf.len() {
        match stream.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if buf[..total].windows(2).any(|w| w == b"\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let ms = t0.elapsed().as_millis() as u64;
    if total == 0 {
        return (false, ms);
    }
    let text = String::from_utf8_lossy(&buf[..total]);
    let ok = text.starts_with("HTTP/1.1 200") || text.starts_with("HTTP/1.0 200");
    (ok, ms)
}

struct SelfTestOpGuard(Arc<McpState>);

impl Drop for SelfTestOpGuard {
    fn drop(&mut self) {
        self.0.self_test_inflight.store(false, Ordering::Release);
        self.0.bump_status_seq();
    }
}

/// P19: Non-blocking 3-stage MCP self-test (local /health, public HTTPS /health, authenticated JSON-RPC ping).
pub(crate) fn spawn_self_test(state: Arc<McpState>) -> Value {
    if state
        .self_test_inflight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return json!({ "ok": false, "error": "Self-test already in progress" });
    }
    *lock_mutex(&state.last_self_test) = "Testing MCP (local -> public -> ping)...".to_string();
    state.bump_status_seq();

    let st = Arc::clone(&state);
    let spawned = thread::Builder::new()
        .name("PetMcpSelfTest".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let _guard = SelfTestOpGuard(Arc::clone(&st));
            let port = st.bound_port.load(Ordering::Relaxed);
            let eff_port = if port > 0 { port } else { DEFAULT_MCP_PORT };

            // Stage 1: Local /health
            let local_req = format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{eff_port}\r\nConnection: close\r\n\r\n");
            let (local_ok, local_ms) = probe_local_http(eff_port, &local_req);
            let s1 = if local_ok { format!("Local OK {local_ms}ms") } else { "Local FAIL".to_string() };

            // Stage 2: Public HTTPS /health (if tunnel active)
            let hosts = st.tunnel.allowed_public_hosts(eff_port);
            let s2 = if let Some(host) = super::keep_warm::select_public_probe_host(&hosts) {
                let t0 = std::time::Instant::now();
                let pub_ok = super::keep_warm::probe_public_health_https(&host).is_ok();
                let pub_ms = t0.elapsed().as_millis() as u64;
                if pub_ok { format!("Public OK {pub_ms}ms") } else { format!("Public FAIL {pub_ms}ms") }
            } else {
                "Public OFF".to_string()
            };

            // Stage 3: Authenticated local JSON-RPC ping
            let tok = st
                .store
                .get_mcp_config()
                .get("token")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
            let ping_req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{eff_port}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let (ping_ok, ping_ms) = probe_local_http(eff_port, &ping_req);
            let s3 = if ping_ok { format!("Ping OK {ping_ms}ms") } else { "Ping FAIL".to_string() };

            let summary = format!("{s1} · {s2} · {s3}");
            *lock_mutex(&st.last_self_test) = summary.clone();
            crate::core::record_diagnostic("mcp_test", &summary);
        });

    if spawned.is_err() {
        st_reset_self_test(&state);
        return json!({ "ok": false, "error": "Failed to spawn self-test thread" });
    }
    json!({ "ok": true, "pending": true })
}

fn st_reset_self_test(state: &McpState) {
    state.self_test_inflight.store(false, Ordering::Release);
    state.bump_status_seq();
}


#[cfg(test)]
mod tests {
    use std::sync::{mpsc, Arc};

    use crate::core::assistant::{new_id, AssistantStore};

    use super::super::super::McpState;
    use super::spawn_force_reconnect;

    #[test]
    fn test_m23_force_reconnect_rejects_concurrent_spam_via_atomic_guard() {
        let dir = std::env::temp_dir().join(format!("rust_pet_m23_guard_{}", new_id("rc")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = Arc::new(McpState::new_for_test(store, tx));

        // Simulate an in-flight tunnel/reconnect operation.
        assert!(state.tunnel.try_acquire_op());
        let res = spawn_force_reconnect(Arc::clone(&state), || 37918);
        assert_eq!(res["ok"], false);
        assert!(res["error"].as_str().unwrap_or("").contains("already in progress"));

        state.tunnel.release_op();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_b2_38_self_test_op_guard_resets_flag_on_panic() {
        let dir = std::env::temp_dir().join(format!("rust_pet_b2_38_guard_{}", new_id("st")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = Arc::new(McpState::new_for_test(store, tx));

        state.self_test_inflight.store(true, std::sync::atomic::Ordering::Release);
        let st_clone = Arc::clone(&state);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = super::SelfTestOpGuard(st_clone);
            panic!("simulated panic during self-test");
        }));
        assert!(res.is_err());
        assert!(!state.self_test_inflight.load(std::sync::atomic::Ordering::Acquire));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
