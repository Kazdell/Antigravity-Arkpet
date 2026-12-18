use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::platform::sys::find_agy_executable;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MAX_BLOCKING_REPLY_BYTES: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyBlockingResult {
    pub conversation_id: String,
    pub reply: String,
    pub truncated: bool,
}

/// Truncate `s` to at most `max_bytes` along a valid UTF-8 character boundary.
pub fn cap_reply_utf8(s: &str, max_bytes: usize) -> (String, bool) {
    if s.len() <= max_bytes {
        return (s.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum AgyStreamEvent {
    Chunk(String),
    Tool(String),
    Status(String),
    Done(bool, String),
}

pub fn extract_stream_text(v: &serde_json::Value) -> Option<String> {
    let obj = v.as_object()?;
    for key in ["delta", "text", "result", "content", "message"] {
        let Some(val) = obj.get(key) else {
            continue;
        };
        if let Some(s) = val.as_str().filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        let Some(inner) = val.as_object() else {
            continue;
        };
        if let Some(s) = inner
            .get("text")
            .or_else(|| inner.get("content"))
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_string());
        }
        if let Some(arr) = inner.get("content").and_then(|x| x.as_array()) {
            let joined: String = arr
                .iter()
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                .collect();
            if !joined.is_empty() {
                return Some(joined);
            }
        }
    }
    None
}

fn send_and_notify(
    tx: &mpsc::Sender<AgyStreamEvent>,
    notify_ptr: usize,
    notify_msg: u32,
    ev: AgyStreamEvent,
) {
    let _ = tx.send(ev);
    if notify_ptr != 0 {
        unsafe {
            PostMessageW(notify_ptr as HWND, notify_msg, 0, 0);
        }
    }
}

fn build_agy_command(agy_exe: &Path, prompt: &str, conversation_id: &str, cwd: &str) -> Command {
    let mut args = Vec::new();
    if !conversation_id.trim().is_empty() {
        args.push("--conversation".to_string());
        args.push(conversation_id.to_string());
    }
    args.push("-p".to_string());
    args.push(prompt.to_string());
    args.push("--output-format".to_string());
    args.push("stream-json".to_string());

    let mut cmd = Command::new(agy_exe);
    cmd.args(&args)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if !cwd.trim().is_empty() && Path::new(cwd).is_dir() {
        cmd.current_dir(cwd);
    }
    cmd
}

fn handle_stream_line(
    trimmed: &str,
    last_chunk: &mut String,
    tx: &mpsc::Sender<AgyStreamEvent>,
    notify_ptr: usize,
    notify_msg: u32,
) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        let _ = tx.send(AgyStreamEvent::Chunk(format!("{trimmed}\n")));
        return;
    };
    let ev_type = val
        .get("type")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ev_type.contains("tool") {
        if let Some(name) = val.get("name").and_then(|x| x.as_str()) {
            send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Tool(name.to_string()));
            return;
        }
    }
    let Some(txt) = extract_stream_text(&val) else {
        return;
    };
    if txt == *last_chunk {
        return;
    }
    let delta = if !last_chunk.is_empty() && txt.starts_with(last_chunk.as_str()) {
        txt[last_chunk.len()..].to_string()
    } else {
        txt.clone()
    };
    *last_chunk = txt;
    send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Chunk(delta));
}

fn pump_child_stdout(
    child: &mut Child,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<AgyStreamEvent>,
    notify_ptr: usize,
    notify_msg: u32,
) -> bool {
    let Some(stdout) = child.stdout.take() else {
        return false;
    };
    let mut last_chunk = String::new();
    for line_res in BufReader::new(stdout).lines() {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            send_and_notify(tx, notify_ptr, notify_msg, AgyStreamEvent::Done(false, "Cancelled".to_string()));
            return true;
        }
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            handle_stream_line(trimmed, &mut last_chunk, tx, notify_ptr, notify_msg);
        }
    }
    false
}

/// Spawns `agy.exe [--conversation <id>] -p <prompt> --output-format stream-json` asynchronously
/// and streams parsed text/tool/completion events back over `tx`.
pub fn spawn_agy_stream(
    prompt: String,
    conversation_id: String,
    cwd: String,
    tx: mpsc::Sender<AgyStreamEvent>,
    notify_hwnd: HWND,
    notify_msg: u32,
) -> Option<Arc<AtomicBool>> {
    let agy_exe = find_agy_executable()?;
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_cl = Arc::clone(&cancel);
    let notify_ptr = notify_hwnd as usize;

    std::thread::spawn(move || {
        let mut cmd = build_agy_command(&agy_exe, &prompt, &conversation_id, &cwd);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                send_and_notify(&tx, notify_ptr, notify_msg, AgyStreamEvent::Done(false, format!("Spawn failed: {e}")));
                return;
            }
        };
        let _job = crate::platform::sys::attach_child_kill_on_close(&child);

        if pump_child_stdout(&mut child, &cancel_cl, &tx, notify_ptr, notify_msg) {
            return;
        }

        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let msg = if ok { "Done" } else { "agy exited with error" }.to_string();
        send_and_notify(&tx, notify_ptr, notify_msg, AgyStreamEvent::Done(ok, msg));
    });

    Some(cancel)
}

fn process_stream_line(
    trimmed: &str,
    tx: &mpsc::Sender<String>,
    last_chunk: &mut String,
    out_conv_id: &mut String,
) -> bool {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return tx.send(format!("{trimmed}\n")).is_ok();
    };
    if out_conv_id.is_empty() {
        if let Some(cid) = val
            .get("conversationId")
            .or_else(|| val.get("conversation_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *out_conv_id = cid.to_string();
        }
    }
    let ev_type = val.get("type").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
    if ev_type.contains("tool") && val.get("name").and_then(|x| x.as_str()).is_some() {
        return true;
    }
    let Some(txt) = extract_stream_text(&val) else {
        return true;
    };
    if txt == *last_chunk {
        return true;
    }
    let delta = if !last_chunk.is_empty() && txt.starts_with(last_chunk.as_str()) {
        txt[last_chunk.len()..].to_string()
    } else {
        txt.clone()
    };
    *last_chunk = txt;
    delta.is_empty() || tx.send(delta).is_ok()
}

fn collect_child_output(mut child: Child, timeout: std::time::Duration) -> Result<(String, String, bool), String> {
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Failed to capture agy stdout".to_string());
    };

    let timed_out = Arc::new(AtomicBool::new(false));
    let timed_out_reader = Arc::clone(&timed_out);
    let (tx, rx) = mpsc::channel::<String>();

    let reader_handle = std::thread::spawn(move || {
        let mut last_chunk = String::new();
        let mut out_conv_id = String::new();
        for line_res in BufReader::new(stdout).lines() {
            if timed_out_reader.load(Ordering::Relaxed) {
                break;
            }
            let Ok(line) = line_res else { break; };
            let trimmed = line.trim();
            if !trimmed.is_empty() && !process_stream_line(trimmed, &tx, &mut last_chunk, &mut out_conv_id) {
                break;
            }
        }
        out_conv_id
    });

    let deadline = std::time::Instant::now() + timeout;
    let mut collected = String::new();
    loop {
        let rem = deadline.checked_duration_since(std::time::Instant::now());
        let recv = rem.map(|r| rx.recv_timeout(r));
        match recv {
            Some(Ok(chunk)) => {
                if collected.len() <= MAX_BLOCKING_REPLY_BYTES {
                    collected.push_str(&chunk);
                }
            }
            Some(Err(mpsc::RecvTimeoutError::Disconnected)) => break,
            None | Some(Err(mpsc::RecvTimeoutError::Timeout)) => {
                timed_out.store(true, Ordering::Relaxed);
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader_handle.join();
                return Err(format!("agy timed out after {}s", timeout.as_secs()));
            }
        }
    }

    let out_conv_id = reader_handle.join().unwrap_or_default();
    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for agy: {e}"))?;
    let (reply, truncated) = cap_reply_utf8(&collected, MAX_BLOCKING_REPLY_BYTES);
    if !status.success() && reply.trim().is_empty() {
        return Err(format!("agy exited with status {status}"));
    }
    Ok((out_conv_id, reply, truncated))
}

/// Runs `agy.exe` synchronously with a bounded timeout and UTF-8 output cap.
pub fn run_agy_prompt_blocking(
    prompt: &str,
    conversation_id: &str,
    cwd: &str,
    timeout_secs: u64,
) -> Result<AgyBlockingResult, String> {
    let agy_exe = find_agy_executable().ok_or_else(|| "agy.exe executable not found".to_string())?;
    let mut cmd = build_agy_command(&agy_exe, prompt, conversation_id, cwd);
    let child = cmd.spawn().map_err(|e| format!("Failed to spawn agy: {e}"))?;
    let _job = crate::platform::sys::attach_child_kill_on_close(&child);
    let timeout = std::time::Duration::from_secs(timeout_secs.clamp(10, 90));
    let (out_conv_id, reply, truncated) = collect_child_output(child, timeout)?;
    let final_conv = if out_conv_id.is_empty() {
        conversation_id.trim().to_string()
    } else {
        out_conv_id
    };
    Ok(AgyBlockingResult {
        conversation_id: final_conv,
        reply,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_stream_text_variants() {
        let v1 = serde_json::json!({"delta": "hello "});
        assert_eq!(extract_stream_text(&v1).as_deref(), Some("hello "));

        let v2 = serde_json::json!({"message": {"content": [{"text": "a"}, {"text": "b"}]}});
        assert_eq!(extract_stream_text(&v2).as_deref(), Some("ab"));
    }

    #[test]
    fn test_cap_reply_utf8_boundary() {
        assert_eq!(cap_reply_utf8("hello", 10), ("hello".to_string(), false));
        assert_eq!(cap_reply_utf8("hello", 5), ("hello".to_string(), false));
        assert_eq!(cap_reply_utf8("hello world", 5), ("hello".to_string(), true));

        // '🦀' is 4 bytes; capping at 5 bytes after "ab" (2 bytes) should keep "ab" (2 bytes)
        let s = "ab🦀cd";
        let (capped, truncated) = cap_reply_utf8(s, 5);
        assert!(truncated);
        assert_eq!(capped, "ab");
    }

    #[test]
    fn test_collect_child_output_timeout_cancels_child() {
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "ping -n 10 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let child = cmd.spawn().expect("spawn ping");
        let err = collect_child_output(child, std::time::Duration::from_millis(120)).unwrap_err();
        assert!(err.contains("timed out"), "unexpected err: {err}");
    }
}
