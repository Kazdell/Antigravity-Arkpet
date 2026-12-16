use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Map, Value};

use super::super::McpState;
use super::safety::{authorize_command, resolve_command_cwd};
use super::{active_workspace_and_roots, truncate_chars, try_acquire_ws_slot};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const MAX_CMD_OUTPUT_CHARS: usize = 16_000;
pub(super) const MAX_CMD_PIPE_BYTES: usize = 32_768;
const MAX_WS_CMD_INFLIGHT: usize = 3;

pub(super) type BoundedPipe = (std::thread::JoinHandle<()>, Arc<Mutex<Vec<u8>>>);

/// Drains `reader` until EOF while capping stored bytes at `MAX_CMD_PIPE_BYTES`
/// so large child outputs never trigger premature broken-pipe failures.
pub(super) fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(mut reader: R) -> BoundedPipe {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let buf_w = Arc::clone(&buf);
    let jh = std::thread::spawn(move || {
        let mut tmp = [0u8; 4096];
        let mut captured = 0usize;
        loop {
            match reader.read(&mut tmp) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if captured < MAX_CMD_PIPE_BYTES {
                        let take = n.min(MAX_CMD_PIPE_BYTES - captured);
                        let mut g = buf_w.lock().unwrap_or_else(|e| e.into_inner());
                        g.extend_from_slice(&tmp[..take]);
                        captured += take;
                    }
                }
            }
        }
    });
    (jh, buf)
}

#[cfg(windows)]
struct ChildJobGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl ChildJobGuard {
    /// Creates a Windows Job Object configured to kill all descendant processes on close.
    fn attach(child: &std::process::Child) -> Option<Self> {
        use std::mem::size_of;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok_info = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let proc_handle = child.as_raw_handle() as windows_sys::Win32::Foundation::HANDLE;
            if ok_info == 0 || AssignProcessToJobObject(job, proc_handle) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self { handle: job })
        }
    }

    fn terminate(&self) {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        unsafe {
            let _ = TerminateJobObject(self.handle, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for ChildJobGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

pub(super) fn run_powershell_bounded(
    cmd_str: &str,
    exec_cwd: &Path,
    cwd_str: &str,
    timeout_secs: u64,
    auth_verdict: &'static str,
) -> (Value, &'static str) {
    let mut command = Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", cmd_str])
        .current_dir(exec_cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => return (json!({ "ok": false, "error": format!("Failed to spawn powershell: {}", e) }), "error"),
    };

    #[cfg(windows)]
    let job_guard = ChildJobGuard::attach(&child);
    #[cfg(windows)]
    if job_guard.is_none() {
        crate::core::record_diagnostic("ws_cmd", "JobObject attach failed");
    }

    let out_pipe = child.stdout.take().map(spawn_bounded_pipe_reader);
    let err_pipe = child.stderr.take().map(spawn_bounded_pipe_reader);

    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    #[cfg(windows)]
                    if let Some(ref job) = job_guard {
                        job.terminate();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };
    #[cfg(windows)]
    drop(job_guard);

    let take_pipe = |pipe: Option<BoundedPipe>| -> String {
        let Some((jh, buf)) = pipe else { return String::new() };
        let _ = jh.join();
        let g = buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&g).into_owned()
    };

    let (stdout, out_trunc) = truncate_chars(&take_pipe(out_pipe), MAX_CMD_OUTPUT_CHARS);
    let (stderr, err_trunc) = truncate_chars(&take_pipe(err_pipe), MAX_CMD_OUTPUT_CHARS);

    if timed_out {
        return (
            json!({
                "ok": false,
                "error": format!("Command timed out after {}s", timeout_secs),
                "cwd": cwd_str,
                "stdout": stdout,
                "stderr": stderr,
            }),
            "error",
        );
    }

    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    let ok = exit_code == 0;
    (
        json!({
            "ok": ok,
            "exitCode": exit_code,
            "cwd": cwd_str,
            "truncated": out_trunc || err_trunc,
            "stdout": stdout,
            "stderr": stderr,
        }),
        if ok { auth_verdict } else { "error" },
    )
}

pub(super) fn tool_ws_run_command(state: &McpState, args: &Map<String, Value>) -> (Value, String, &'static str) {
    let Some(_slot) = try_acquire_ws_slot(&state.ws_cmd_inflight, MAX_WS_CMD_INFLIGHT) else {
        return (
            json!({ "ok": false, "error": "BUSY: max 3 concurrent workspace commands active; retry shortly" }),
            String::new(),
            "error",
        );
    };
    let cmd_str = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
    if cmd_str.is_empty() {
        return (json!({ "ok": false, "error": "command is required" }), String::new(), "error");
    }
    let log_target = cmd_str.to_string();
    let timeout_secs = args.get("timeout_secs").and_then(|v| v.as_u64()).unwrap_or(25).clamp(1, 90);

    let (ws, roots) = active_workspace_and_roots(state);
    let (resolved_cwd, verdict) = match resolve_command_cwd(args, &roots) {
        Ok(res) => res,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let cwd_str = resolved_cwd.to_string_lossy().to_string();
    let auth_verdict = match authorize_command(state, ws.as_ref(), verdict, cmd_str, &cwd_str) {
        Ok(v) => v,
        Err((msg, v)) => return (json!({ "ok": false, "error": msg }), log_target, v),
    };

    let exec_cwd = match cwd_str.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => resolved_cwd,
    };
    let (res, final_verdict) = run_powershell_bounded(cmd_str, &exec_cwd, &cwd_str, timeout_secs, auth_verdict);
    (res, log_target, final_verdict)
}
