use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::http_transport::resolve_allowed_origin;
use super::http_transport::HttpRequest;
use super::{lock_mutex, McpState};

pub(super) const MAX_SSE_STREAMS: usize = 128;

pub(super) struct SseSlotGuard {
    state: Arc<McpState>,
}

impl SseSlotGuard {
    pub(super) fn try_acquire(state: &Arc<McpState>) -> Option<Self> {
        state
            .sse_streams
            .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                (cur < MAX_SSE_STREAMS).then_some(cur + 1)
            })
            .ok()
            .map(|_| Self {
                state: Arc::clone(state),
            })
    }
}

impl Drop for SseSlotGuard {
    fn drop(&mut self) {
        self.state.sse_streams.fetch_sub(1, Ordering::AcqRel);
    }
}

fn write_sse_chunk(w: &mut dyn Write, chunked: bool, data: &[u8]) -> std::io::Result<()> {
    if chunked {
        write!(w, "{:x}\r\n", data.len())?;
        w.write_all(data)?;
        w.write_all(b"\r\n")?;
    } else {
        w.write_all(data)?;
    }
    w.flush()
}

#[cfg(windows)]
fn enable_tcp_keepalive(stream: &std::net::TcpStream) {
    use std::os::windows::io::AsRawSocket;
    #[repr(C)]
    struct TcpKeepalive {
        onoff: u32,
        keepalivetime: u32,
        keepaliveinterval: u32,
    }
    const SIO_KEEPALIVE_VALS: u32 = 0x9800_0004;
    #[link(name = "ws2_32")]
    extern "system" {
        fn WSAIoctl(
            s: usize,
            dw_io_control_code: u32,
            lpv_in_buffer: *const std::ffi::c_void,
            cb_in_buffer: u32,
            lpv_out_buffer: *mut std::ffi::c_void,
            cb_out_buffer: u32,
            lpcb_bytes_returned: *mut u32,
            lp_overlapped: *mut std::ffi::c_void,
            lp_completion_routine: *const std::ffi::c_void,
        ) -> i32;
    }
    let ka = TcpKeepalive {
        onoff: 1,
        keepalivetime: 15_000,
        keepaliveinterval: 5_000,
    };
    let mut bytes_returned: u32 = 0;
    // SAFETY: `ka` is valid for `size_of::<TcpKeepalive>()` bytes and outlives the synchronous ioctl.
    unsafe {
        let _ = WSAIoctl(
            stream.as_raw_socket() as usize,
            SIO_KEEPALIVE_VALS,
            (&ka as *const TcpKeepalive).cast(),
            std::mem::size_of::<TcpKeepalive>() as u32,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
            std::ptr::null(),
        );
    }
}

#[cfg(not(windows))]
fn enable_tcp_keepalive(_stream: &std::net::TcpStream) {}

pub(super) fn format_sse_message(seq: u64, data: &str) -> String {
    format!("id: {seq}\nevent: message\ndata: {data}\n\n")
}

pub(super) fn parse_last_event_id(hdr: &str) -> Option<u64> {
    let trimmed = hdr.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

pub(super) fn sse_event_matches_session(target_session: Option<&str>, stream_session: &str) -> bool {
    match target_session {
        None => true,
        Some(target) => !stream_session.is_empty() && target == stream_session,
    }
}

struct SseSessionCountGuard {
    state: Arc<McpState>,
    session_id: String,
}

impl SseSessionCountGuard {
    fn enter(state: Arc<McpState>, session_id: String) -> Option<Self> {
        let sid = session_id.trim();
        if sid.is_empty() {
            return None;
        }
        {
            let mut sec = super::write_rwlock(&state.session_security);
            sec.ensure_meta_entry(sid, crate::core::assistant::now_epoch_f64());
            if let Some(meta) = sec.session_meta.get_mut(sid) {
                meta.live_sse_count = meta.live_sse_count.saturating_add(1);
            }
        }
        Some(Self { state, session_id: sid.to_string() })
    }
}

impl Drop for SseSessionCountGuard {
    fn drop(&mut self) {
        let mut sec = super::write_rwlock(&self.state.session_security);
        if let Some(meta) = sec.session_meta.get_mut(&self.session_id) {
            meta.live_sse_count = meta.live_sse_count.saturating_sub(1);
        }
    }
}

pub(super) fn spawn_mcp_sse_stream(
    req: HttpRequest,
    state: Arc<McpState>,
    session_id: String,
    guard: SseSlotGuard,
    origin_hdr: String,
    extra_origins: Vec<String>,
    protocol_version: Option<&'static str>,
) -> bool {
    let chunked = req.version_minor() >= 1;
    let resume_from = parse_last_event_id(&super::http_transport::get_header(&req, "Last-Event-ID"));
    let Some(mut w) = req.into_stream() else {
        return false;
    };
    let _ = w.set_nodelay(true);
    enable_tcp_keepalive(&w);
    let _ = w.set_write_timeout(Some(Duration::from_secs(10)));
    let allowed_origin = resolve_allowed_origin(&origin_hdr, &extra_origins);
    let err_stream = w.try_clone().ok();
    let sess_count_guard = SseSessionCountGuard::enter(Arc::clone(&state), session_id.clone());
    let spawned = thread::Builder::new()
        .name("PetMcpSse".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let _guard = guard;
            let _sess_count_guard = sess_count_guard;
            let mut hdrs = String::from(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: text/event-stream; charset=utf-8\r\n\
                 Cache-Control: no-cache, no-store\r\n\
                 X-Accel-Buffering: no\r\n\
                 X-Content-Type-Options: nosniff\r\n\
                 X-ArkPet-Auth-Epoch: 2\r\n\
                 Access-Control-Expose-Headers: WWW-Authenticate, Mcp-Session-Id, MCP-Protocol-Version, X-ArkPet-Auth-Epoch, X-ArkPet-Reconnect, X-ArkPet-Min-Protocol\r\n",
            );
            if chunked {
                hdrs.push_str("Transfer-Encoding: chunked\r\n");
            } else {
                hdrs.push_str("Connection: close\r\n");
            }
            if let Some(allowed) = allowed_origin {
                hdrs.push_str(&format!("Access-Control-Allow-Origin: {allowed}\r\nVary: Origin\r\n"));
            }
            if !session_id.is_empty() {
                hdrs.push_str(&format!("Mcp-Session-Id: {session_id}\r\n"));
            }
            if let Some(ver) = protocol_version {
                hdrs.push_str(&format!("MCP-Protocol-Version: {ver}\r\n"));
            }
            hdrs.push_str("\r\n");
            if w.write_all(hdrs.as_bytes()).is_err()
                || write_sse_chunk(&mut w, chunked, b": connected\n\n").is_err()
            {
                return;
            }
            state.note_mcp_activity();
            let mut last_seq = resume_from.unwrap_or_else(|| state.sse_event_seq.load(Ordering::Acquire));
            let mut last_write = std::time::Instant::now();
            loop {
                {
                    let guard = lock_mutex(&state.sse_wake_lock);
                    if state.stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    if state.sse_event_seq.load(Ordering::Acquire) <= last_seq {
                        let _ = state.sse_wake_cv.wait_timeout(guard, Duration::from_secs(15));
                    }
                }
                if state.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                if !session_id.is_empty()
                    && !super::touch_session_if_active(&state, &session_id)
                {
                    break;
                }
                let (pending, cur_head): (Vec<super::SseEventEntry>, u64) = {
                    let q = lock_mutex(&state.sse_events);
                    let items = q
                        .iter()
                        .filter(|e| {
                            e.seq > last_seq
                                && sse_event_matches_session(e.target_session.as_deref(), &session_id)
                        })
                        .cloned()
                        .collect();
                    (items, state.sse_event_seq.load(Ordering::Acquire))
                };
                let mut failed = false;
                for entry in pending {
                    last_seq = entry.seq;
                    if write_sse_chunk(&mut w, chunked, format_sse_message(entry.seq, &entry.data).as_bytes()).is_err() {
                        failed = true;
                        break;
                    }
                    last_write = std::time::Instant::now();
                }
                if cur_head > last_seq {
                    last_seq = cur_head;
                }
                if failed {
                    break;
                }
                if last_write.elapsed() >= Duration::from_secs(15) {
                    if write_sse_chunk(&mut w, chunked, b": ping\n\n").is_err() {
                        break;
                    }
                    last_write = std::time::Instant::now();
                }
            }
            if chunked {
                let _ = w.write_all(b"0\r\n\r\n");
                let _ = w.flush();
            }
        });
    if spawned.is_err() {
        if let Some(mut ew) = err_stream {
            super::http_transport::send_plain_error(&mut ew, 503, "Failed to start SSE stream");
        }
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::{mpsc, Arc};

    use super::{format_sse_message, parse_last_event_id, sse_event_matches_session};
    use super::super::{read_rwlock, touch_session_if_active_at, write_rwlock, McpState};
    use crate::core::assistant::{new_id, AssistantStore, MCP_SESSION_TTL_SEC};

    #[test]
    fn sse_frame_format() {
        let data = r#"{"jsonrpc":"2.0","method":"notifications/bridge_updated","params":{}}"#;
        let f = format_sse_message(42, data);
        assert!(f.starts_with("id: 42\nevent: message\ndata: {"));
        assert!(f.ends_with("\n\n"));
        assert_eq!(parse_last_event_id(""), None);
        assert_eq!(parse_last_event_id("abc"), None);
        assert_eq!(parse_last_event_id(" 17 "), Some(17));
        assert!(sse_event_matches_session(None, ""));
        assert!(sse_event_matches_session(None, "s1"));
        assert!(sse_event_matches_session(Some("s1"), "s1"));
        assert!(!sse_event_matches_session(Some("s1"), "s2"));
        assert!(!sse_event_matches_session(Some("s1"), ""));
    }

    #[test]
    fn sse_session_guard_closes_on_expiry_or_delete_and_does_not_starve_disk_refresh() {
        const T0: f64 = 1_700_000_000.0;
        let dir = std::env::temp_dir().join(format!("rust_pet_sse_ttl_{}", new_id("s")));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);
        let sid = "sse_sess_1";
        let init_exp = T0 + MCP_SESSION_TTL_SEC;
        write_rwlock(&state.session_security).active_sessions.insert(sid.to_string(), init_exp);

        // Simulate 20 SSE 15s pings (total 300s): exp must NOT bump early (prevents disk-refresh starvation).
        for step in 1..=20 {
            assert!(touch_session_if_active_at(&state, sid, T0 + (step as f64) * 15.0));
            assert_eq!(read_rwlock(&state.session_security).active_sessions.get(sid).copied(), Some(init_exp));
        }
        // Next 15s ping at T0 + 315s (> 300s): exp bumps and triggers disk persist.
        assert!(touch_session_if_active_at(&state, sid, T0 + 315.0));
        assert_eq!(
            read_rwlock(&state.session_security).active_sessions.get(sid).copied(),
            Some(T0 + 315.0 + MCP_SESSION_TTL_SEC)
        );

        // Expired session must return false and be evicted so SSE stream closes.
        assert!(!touch_session_if_active_at(&state, sid, T0 + 315.0 + MCP_SESSION_TTL_SEC + 1.0));
        assert!(!read_rwlock(&state.session_security).active_sessions.contains_key(sid));

        // Deleted session (DELETE /mcp) must NEVER be resurrected.
        assert!(!touch_session_if_active_at(&state, sid, T0 + 320.0));
        assert!(!read_rwlock(&state.session_security).active_sessions.contains_key(sid));

        let _ = std::fs::remove_dir_all(&dir);
    }
}