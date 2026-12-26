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

fn format_sse_message(data: &str) -> String {
    format!("event: message\ndata: {data}\n\n")
}

pub(super) fn spawn_mcp_sse_stream(
    req: HttpRequest,
    state: Arc<McpState>,
    session_id: String,
    guard: SseSlotGuard,
    origin_hdr: String,
    extra_origins: Vec<String>,
) {
    let chunked = req.version_minor() >= 1;
    let Some(mut w) = req.into_stream() else {
        return;
    };
    let _ = w.set_nodelay(true);
    let _ = w.set_write_timeout(Some(Duration::from_secs(5)));
    let allowed_origin = resolve_allowed_origin(&origin_hdr, &extra_origins);
    let _ = thread::Builder::new()
        .name("PetMcpSse".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let _guard = guard;
            let mut hdrs = String::from(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: text/event-stream; charset=utf-8\r\n\
                 Cache-Control: no-cache, no-store\r\n\
                 X-Accel-Buffering: no\r\n\
                 X-Content-Type-Options: nosniff\r\n\
                 Access-Control-Expose-Headers: WWW-Authenticate, Mcp-Session-Id\r\n",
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
            hdrs.push_str("\r\n");
            if w.write_all(hdrs.as_bytes()).is_err()
                || write_sse_chunk(&mut w, chunked, b": connected\n\n").is_err()
            {
                return;
            }
            let mut last_seq = state.sse_event_seq.load(Ordering::Acquire);
            let mut last_write = std::time::Instant::now();
            loop {
                {
                    let guard = lock_mutex(&state.sse_wake_lock);
                    if state.stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    if state.sse_event_seq.load(Ordering::Acquire) == last_seq {
                        let _ = state.sse_wake_cv.wait_timeout(guard, Duration::from_secs(15));
                    }
                }
                if state.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                if !session_id.is_empty()
                    && !lock_mutex(&state.active_sessions).contains_key(&session_id)
                {
                    break;
                }
                let pending: Vec<(u64, String)> = lock_mutex(&state.sse_events)
                    .iter()
                    .filter(|(s, _)| *s > last_seq)
                    .cloned()
                    .collect();
                let mut failed = false;
                for (s, data) in pending {
                    last_seq = s;
                    if write_sse_chunk(&mut w, chunked, format_sse_message(&data).as_bytes()).is_err() {
                        failed = true;
                        break;
                    }
                    last_write = std::time::Instant::now();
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
}

#[cfg(test)]
mod tests {
    use super::format_sse_message;

    #[test]
    fn sse_frame_format() {
        let data = r#"{"jsonrpc":"2.0","method":"notifications/bridge_updated","params":{}}"#;
        let f = format_sse_message(data);
        assert!(f.starts_with("event: message\ndata: {"));
        assert!(f.ends_with("\n\n"));
    }
}
