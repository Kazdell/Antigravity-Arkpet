use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use tiny_http::Request;

use super::http_router::resolve_allowed_origin;
use super::{lock_mutex, McpState};

pub(super) const MAX_SSE_STREAMS: usize = 32;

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

pub(super) fn spawn_mcp_sse_stream(
    req: Request,
    state: Arc<McpState>,
    session_id: String,
    guard: SseSlotGuard,
    origin_hdr: String,
    extra_origins: Vec<String>,
) {
    let chunked = req.http_version().0 > 1 || (req.http_version().0 == 1 && req.http_version().1 >= 1);
    let allowed_origin = resolve_allowed_origin(&origin_hdr, &extra_origins);
    let _ = thread::Builder::new()
        .name("PetMcpSse".into())
        .spawn(move || {
            let _guard = guard;
            let mut w = req.into_writer();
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
                || write_sse_chunk(&mut *w, chunked, b": connected\n\n").is_err()
            {
                return;
            }
            loop {
                let guard = lock_mutex(&state.sse_wake_lock);
                let _ = state.sse_wake_cv.wait_timeout(guard, Duration::from_secs(15));
                if state.stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                if !session_id.is_empty()
                    && !lock_mutex(&state.active_sessions).contains_key(&session_id)
                {
                    break;
                }
                if write_sse_chunk(&mut *w, chunked, b": ping\n\n").is_err() {
                    break;
                }
            }
            if chunked {
                let _ = w.write_all(b"0\r\n\r\n");
                let _ = w.flush();
            }
        });
}
