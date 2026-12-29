//! Process-tree termination and bounded watcher teardown helpers for background MCP jobs.

use std::process::Child;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(windows)]
fn filetime_to_u64(ft: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// Queries the OS creation timestamp (FILETIME as u64) for `pid`, used to prevent PID reuse races.
#[cfg(windows)]
pub(super) fn query_pid_creation_time(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut creation = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut exit = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut kernel = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut user = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        let _ = CloseHandle(handle);
        (ok != 0).then(|| filetime_to_u64(creation))
    }
}

/// Fallback termination ONLY when Job Object attachment failed at spawn (14P5-B7).
/// Verifies `GetProcessTimes` creation timestamp on the opened handle before calling `TerminateProcess`,
/// eliminating blind `taskkill /PID` PID-reuse races.
#[cfg(windows)]
pub(super) fn terminate_pid_verified(pid: u32, expected_creation_time: Option<u64>) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE,
    };

    let Some(expected) = expected_creation_time else {
        return false;
    };
    if pid == 0 {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut creation = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut exit = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut kernel = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let mut user = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        let terminated = if ok != 0 && filetime_to_u64(creation) == expected {
            TerminateProcess(handle, 1) != 0
        } else {
            false
        };
        let _ = CloseHandle(handle);
        terminated
    }
}

/// Polls `child.try_wait()` until exit or `max_wait` elapses, preventing unbounded `child.wait()` hangs.
pub(super) fn wait_child_bounded(
    child: &mut Child,
    max_wait: Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + max_wait;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// Waits up to `max_wait` for a pipe reader thread to finish before joining.
/// Returns `true` if joined, `false` if detached on timeout so teardown never deadlocks on stuck pipes.
pub(super) fn join_thread_bounded(jh: JoinHandle<()>, max_wait: Duration) -> bool {
    let deadline = Instant::now() + max_wait;
    while !jh.is_finished() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = jh.join();
    true
}
