//! Per-job state machine, output ring notification, and verified process teardown (Sub-Plan 14P5).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::core::assistant::now_epoch_f64;

use super::super::truncate_chars;
#[cfg(windows)]
use super::process::terminate_pid_verified;
use super::ring::JobOutputRing;
use super::JOB_RING_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum JobStatus {
    Running,
    Cancelling,
    Exited,
    Failed,
    Cancelled,
    AutoKilledIdle,
}

impl JobStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Cancelling => "cancelling",
            Self::Exited => "exited",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::AutoKilledIdle => "auto_killed_idle",
        }
    }

    pub(super) fn is_terminal(self) -> bool {
        !matches!(self, Self::Running | Self::Cancelling)
    }
}

struct JobInner {
    status: JobStatus,
    exit_code: Option<i32>,
    finished_at: Option<Instant>,
    last_output_at: Instant,
    last_polled_at: Instant,
    reaped: bool,
    output: JobOutputRing,
}

pub(super) struct JobEntry {
    pub(super) id: String,
    pub(super) session_id: String,
    pub(super) command: String,
    pub(super) cwd: String,
    pub(super) pid: u32,
    #[cfg(windows)]
    creation_time: Option<u64>,
    pub(super) idle_timeout_secs: u64,
    started_at: Instant,
    started_epoch: f64,
    pub(super) cancel_requested: AtomicBool,
    #[cfg(windows)]
    job_guard: Mutex<Option<crate::platform::sys::ChildJobGuard>>,
    inner: Mutex<JobInner>,
    cv: Condvar,
}

impl JobEntry {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        id: String,
        session_id: String,
        command: String,
        cwd: String,
        pid: u32,
        #[cfg(windows)] creation_time: Option<u64>,
        idle_timeout_secs: u64,
        started_at: Instant,
        #[cfg(windows)] job_guard: Option<crate::platform::sys::ChildJobGuard>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            session_id,
            command,
            cwd,
            pid,
            #[cfg(windows)]
            creation_time,
            idle_timeout_secs,
            started_at,
            started_epoch: now_epoch_f64(),
            cancel_requested: AtomicBool::new(false),
            #[cfg(windows)]
            job_guard: Mutex::new(job_guard),
            inner: Mutex::new(JobInner {
                status: JobStatus::Running,
                exit_code: None,
                finished_at: None,
                reaped: false,
                last_output_at: started_at,
                last_polled_at: started_at,
                output: JobOutputRing::new(JOB_RING_BYTES),
            }),
            cv: Condvar::new(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_now(
        id: String,
        session_id: String,
        command: String,
        cwd: String,
        pid: u32,
        #[cfg(windows)] creation_time: Option<u64>,
        idle_timeout_secs: u64,
        #[cfg(windows)] job_guard: Option<crate::platform::sys::ChildJobGuard>,
    ) -> Arc<Self> {
        Self::new(
            id,
            session_id,
            command,
            cwd,
            pid,
            #[cfg(windows)]
            creation_time,
            idle_timeout_secs,
            Instant::now(),
            #[cfg(windows)]
            job_guard,
        )
    }

    pub(super) fn is_running_in_session(&self, sid: &str) -> bool {
        self.session_id.trim() == sid && self.is_running()
    }

    /// Enforces session ownership (14P5-B5): session-scoped jobs are only visible to their owning session.
    pub(super) fn is_owned_by(&self, caller_session_id: Option<&str>) -> bool {
        if self.session_id.is_empty() {
            return true;
        }
        caller_session_id.is_some_and(|sid| sid == self.session_id.as_str())
    }

    pub(super) fn mark_terminal_if_running(
        &self,
        status: JobStatus,
        exit_code: Option<i32>,
        reaped: bool,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let changed = if matches!(inner.status, JobStatus::Running | JobStatus::Cancelling) {
            inner.status = status;
            inner.finished_at = Some(Instant::now());
            true
        } else {
            false
        };
        if exit_code.is_some() {
            inner.exit_code = exit_code;
        }
        if reaped {
            inner.reaped = true;
        }
        self.cv.notify_all();
        changed
    }

    /// Transitions `Running -> Cancelling` while process teardown is in progress, or directly to
    /// `Cancelled` if already reaped (14P5-I2).
    pub(super) fn mark_cancelled(&self) -> bool {
        self.cancel_requested.store(true, Ordering::SeqCst);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let changed = if inner.status == JobStatus::Running {
            if inner.reaped {
                inner.status = JobStatus::Cancelled;
                inner.finished_at = Some(Instant::now());
            } else {
                inner.status = JobStatus::Cancelling;
            }
            true
        } else {
            false
        };
        self.cv.notify_all();
        changed
    }

    /// Terminates the process tree via Windows Job Object (primary) or verified creation-time handle (fallback).
    /// Never invokes blind `taskkill /PID` (14P5-B7).
    pub(super) fn terminate_process_tree(&self) {
        self.mark_cancelled();
        if self.inner.lock().unwrap_or_else(|e| e.into_inner()).reaped {
            return;
        }
        #[cfg(windows)]
        {
            let guard = self
                .job_guard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            match guard {
                Some(job) => {
                    job.terminate();
                    drop(job);
                }
                None => {
                    let _ = terminate_pid_verified(self.pid, self.creation_time);
                }
            }
        }
    }

    pub(super) fn wait_reaped(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while !inner.reaped {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, res) = self
                .cv
                .wait_timeout(inner, rem)
                .unwrap_or_else(|e| e.into_inner());
            inner = guard;
            if res.timed_out() {
                break;
            }
        }
    }

    pub(super) fn drop_job_guard(&self) {
        #[cfg(windows)]
        {
            let _ = self
                .job_guard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
    }

    pub(super) fn is_running(&self) -> bool {
        matches!(
            self.inner.lock().unwrap_or_else(|e| e.into_inner()).status,
            JobStatus::Running | JobStatus::Cancelling
        )
    }

    pub(super) fn is_reaped(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).reaped
    }

    pub(super) fn terminal_finished_at(&self) -> Option<Instant> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.status.is_terminal() {
            inner.finished_at
        } else {
            None
        }
    }

    pub(super) fn push_output(&self, is_stderr: bool, bytes: &[u8]) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.last_output_at = Instant::now();
        inner.output.push(is_stderr, bytes);
        self.cv.notify_all();
    }

    pub(super) fn idle_durations_secs(&self) -> (u64, u64) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let now_t = Instant::now();
        (
            now_t.saturating_duration_since(inner.last_output_at).as_secs(),
            now_t.saturating_duration_since(inner.last_polled_at).as_secs(),
        )
    }

    /// Releases `slot_guard` first, then transitions `Running|Cancelling` to final terminal state (14P5-I2).
    pub(super) fn finalize_and_notify(
        &self,
        exit_code: Option<i32>,
        slot_guard: super::super::OwnedWsInflightGuard,
    ) {
        drop(slot_guard);
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            match inner.status {
                JobStatus::Cancelling => {
                    inner.status = JobStatus::Cancelled;
                    inner.finished_at = Some(Instant::now());
                }
                JobStatus::Running => {
                    inner.status = if self.cancel_requested.load(Ordering::Acquire) {
                        JobStatus::Cancelled
                    } else if exit_code == Some(0) {
                        JobStatus::Exited
                    } else {
                        JobStatus::Failed
                    };
                    inner.finished_at = Some(Instant::now());
                }
                _ => {}
            }
            inner.exit_code = exit_code;
            inner.reaped = true;
        }
        self.cv.notify_all();
    }

    pub(super) fn poll_wait(
        &self,
        eff_wait: u64,
        cursor: Option<u64>,
        tail_lines: usize,
        max_chars: usize,
    ) -> Value {
        let deadline = Instant::now() + Duration::from_secs(eff_wait);
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while !inner.status.is_terminal() && eff_wait > 0 {
            if let Some(c) = cursor {
                if inner.output.total_bytes > c {
                    break;
                }
            }
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let (guard, timeout_res) = self
                .cv
                .wait_timeout(inner, rem)
                .unwrap_or_else(|e| e.into_inner());
            inner = guard;
            if timeout_res.timed_out() {
                break;
            }
        }
        // 14P5-I1: refresh last_polled_at AFTER waiting so idle watchdog measures post-poll activity.
        inner.last_polled_at = Instant::now();
        let (stdout_delta, stderr_delta, next_cursor, truncated) = match cursor {
            Some(c) => inner.output.read_delta(c, max_chars),
            None => inner.output.read_tail_lines(tail_lines, max_chars),
        };
        let mut resp = json!({
            "ok": true, "jobId": self.id, "pid": self.pid, "status": inner.status.as_str(),
            "elapsedMs": self.elapsed_ms(inner.finished_at), "nextCursor": next_cursor,
            "stdoutDelta": stdout_delta, "stderrDelta": stderr_delta, "truncated": truncated,
        });
        if let Some(code) = inner.exit_code {
            resp["exitCode"] = json!(code);
        }
        resp
    }

    pub(super) fn cancel_response_json(&self, was_running: bool) -> Value {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        json!({
            "ok": true, "jobId": self.id, "pid": self.pid, "status": inner.status.as_str(),
            "wasRunning": was_running, "elapsedMs": self.elapsed_ms(inner.finished_at),
        })
    }

    pub(super) fn list_item(&self) -> (f64, Value) {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (cmd_preview, _) = truncate_chars(&self.command, 120);
        let mut item = json!({
            "jobId": self.id, "pid": self.pid, "command": cmd_preview, "cwd": self.cwd,
            "status": inner.status.as_str(), "elapsedMs": self.elapsed_ms(inner.finished_at),
            "cursor": inner.output.total_bytes,
        });
        if let Some(code) = inner.exit_code {
            item["exitCode"] = json!(code);
        }
        (self.started_epoch, item)
    }

    #[allow(dead_code)]
    pub(super) fn active_snapshot(&self) -> Option<(f64, super::super::super::ActiveJobSnapshot)> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.status != JobStatus::Running {
            return None;
        }
        let (cmd_preview, _) = truncate_chars(&self.command, 80);
        Some((
            self.started_epoch,
            super::super::super::ActiveJobSnapshot {
                job_id: self.id.clone(),
                command_preview: cmd_preview,
                elapsed_secs: self.elapsed_ms(inner.finished_at) / 1000,
                status: inner.status.as_str().to_string(),
            },
        ))
    }

    #[cfg(test)]
    pub(super) fn status(&self) -> JobStatus {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).status
    }

    #[cfg(test)]
    pub(super) fn mark_reaped(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.status == JobStatus::Cancelling {
            inner.status = JobStatus::Cancelled;
            inner.finished_at = Some(self.started_at);
        }
        inner.reaped = true;
        self.cv.notify_all();
    }

    #[cfg(test)]
    pub(super) fn wait_until_cancelled_then_reap(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        while !self.cancel_requested.load(Ordering::Acquire) {
            inner = self.cv.wait(inner).unwrap_or_else(|e| e.into_inner());
        }
        if inner.status == JobStatus::Cancelling {
            inner.status = JobStatus::Cancelled;
            inner.finished_at = Some(self.started_at);
        }
        inner.reaped = true;
        self.cv.notify_all();
    }

    fn elapsed_ms(&self, finished_at: Option<Instant>) -> u64 {
        finished_at
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started_at)
            .as_millis() as u64
    }
}
