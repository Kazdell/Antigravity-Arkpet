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

        if pump_child_stdout(&mut child, &cancel_cl, &tx, notify_ptr, notify_msg) {
            return;
        }

        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        let msg = if ok { "Done" } else { "agy exited with error" }.to_string();
        send_and_notify(&tx, notify_ptr, notify_msg, AgyStreamEvent::Done(ok, msg));
    });

    Some(cancel)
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
}
