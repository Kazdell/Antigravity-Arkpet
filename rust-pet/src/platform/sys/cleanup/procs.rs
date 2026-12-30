//! Process memory & parent-child tree grouping and TOCTOU-safe termination.

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{
    QueryFullProcessImageNameW, TerminateProcess, PROCESS_TERMINATE,
};

use crate::platform::sys::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

const PROCESS_VM_READ: u32 = 0x0010;
const MIB: u64 = 1024 * 1024;
const MAX_GROUP_PIDS: usize = 256;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TopProcessGroup {
    pub exe_name: String,
    pub count: usize,
    pub working_set_mb: u64,
    pub private_mb: u64,
    pub pids: Vec<u32>,
    pub user_killable: bool,
    pub root_pid: Option<u32>,
    pub child_count: usize,
    pub tree_label: String,
}

#[derive(Debug, Clone, Default)]
pub struct ProcessScanResult {
    pub groups: Vec<TopProcessGroup>,
    pub wsl_running: bool,
    pub wsl_mb: u64,
}

/// Hardcoded process denylist (QA P1-4): system-critical, self, WSL, and IDE processes.
pub(crate) fn is_user_killable_exe(exe_lower: &str) -> bool {
    !matches!(
        exe_lower,
        "system"
            | "registry"
            | "memory compression"
            | "idle"
            | "smss.exe"
            | "csrss.exe"
            | "wininit.exe"
            | "winlogon.exe"
            | "services.exe"
            | "lsass.exe"
            | "svchost.exe"
            | "dwm.exe"
            | "explorer.exe"
            | "fontdrvhost.exe"
            | "sihost.exe"
            | "ctfmon.exe"
            | "audiodg.exe"
            | "vmmemwsl.exe"
            | "vmmem"
            | "rust-pet.exe"
            | "antigravity.exe"
    )
}

pub(crate) fn is_wsl_exe(exe_lower: &str) -> bool {
    exe_lower == "vmmemwsl.exe" || exe_lower == "vmmem" || exe_lower == "vmmemwsl"
}

static DENIED_VM_READ: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u32>>> =
    std::sync::OnceLock::new();

fn is_vm_read_denied(pid: u32) -> bool {
    DENIED_VM_READ
        .get()
        .and_then(|m| m.lock().ok())
        .is_some_and(|s| s.contains(&pid))
}

fn mark_vm_read_denied(pid: u32) {
    let m = DENIED_VM_READ.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()));
    if let Ok(mut s) = m.lock() {
        if s.len() >= 512 {
            s.clear();
        }
        s.insert(pid);
    }
}

fn query_process_mem_bytes(pid: u32) -> Option<(u64, u64)> {
    if pid == 0 || pid == 4 {
        return None;
    }
    unsafe {
        let h = if is_vm_read_denied(pid) {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
        } else {
            let full = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if full.is_null() {
                mark_vm_read_denied(pid);
                OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
            } else {
                full
            }
        };
        if h.is_null() {
            return None;
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(
            h,
            &mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
            pmc.cb,
        );
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        Some((pmc.WorkingSetSize as u64, pmc.PrivateUsage as u64))
    }
}

/// Pure deterministic parent-child process tree grouper over `(pid, ppid, exe_name, ws, priv)`.
pub(crate) fn group_process_tree(
    entries: &[(u32, u32, String, u64, u64)],
    limit: usize,
) -> ProcessScanResult {
    struct Accum {
        ws: u64,
        priv_b: u64,
        nodes: Vec<(u32, u32)>,
    }
    let mut by_exe: HashMap<String, Accum> = HashMap::new();
    let mut wsl_running = false;
    let mut wsl_bytes: u64 = 0;

    for (pid, ppid, exe, ws, priv_b) in entries {
        let lower = exe.trim().to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        if is_wsl_exe(&lower) {
            wsl_running = true;
            wsl_bytes = wsl_bytes.saturating_add((*ws).max(*priv_b));
        }
        let acc = by_exe.entry(lower).or_insert_with(|| Accum {
            ws: 0,
            priv_b: 0,
            nodes: Vec::new(),
        });
        acc.ws = acc.ws.saturating_add(*ws);
        acc.priv_b = acc.priv_b.saturating_add(*priv_b);
        acc.nodes.push((*pid, *ppid));
    }

    let mut groups: Vec<TopProcessGroup> = by_exe
        .into_iter()
        .map(|(exe_name, acc)| {
            let count = acc.nodes.len();
            let pid_set: HashSet<u32> = acc.nodes.iter().map(|(p, _)| *p).collect();
            let mut roots: Vec<u32> = acc
                .nodes
                .iter()
                .filter(|(pid, ppid)| *ppid == *pid || !pid_set.contains(ppid))
                .map(|(pid, _)| *pid)
                .collect();
            roots.sort_unstable();
            let root_count = if roots.is_empty() { 1 } else { roots.len() };
            let root_pid = roots
                .first()
                .copied()
                .or_else(|| acc.nodes.iter().map(|(p, _)| *p).min());
            let child_count = count.saturating_sub(root_count);
            let tree_label = if count <= 1 {
                exe_name.clone()
            } else if child_count > 0 {
                format!("{exe_name} ({root_count} root + {child_count} sub)")
            } else {
                format!("{exe_name} ({count})")
            };
            let pids: Vec<u32> = acc
                .nodes
                .iter()
                .take(MAX_GROUP_PIDS)
                .map(|(p, _)| *p)
                .collect();
            TopProcessGroup {
                user_killable: is_user_killable_exe(&exe_name),
                exe_name,
                count,
                working_set_mb: acc.ws / MIB,
                private_mb: acc.priv_b / MIB,
                pids,
                root_pid,
                child_count,
                tree_label,
            }
        })
        .collect();

    groups.sort_by(|a, b| {
        b.working_set_mb
            .cmp(&a.working_set_mb)
            .then_with(|| b.private_mb.cmp(&a.private_mb))
            .then_with(|| a.exe_name.cmp(&b.exe_name))
    });
    groups.truncate(limit);

    ProcessScanResult {
        groups,
        wsl_running,
        wsl_mb: wsl_bytes / MIB,
    }
}

/// Scans running processes, groups by parent-child process tree, and detects vmmemWSL.
/// Strictly read-only (never terminates or modifies any process).
pub fn scan_top_process_groups(limit: usize) -> ProcessScanResult {
    let snap = crate::platform::sys::proc_cache::global_process_cache().snapshot();
    let mut raw: Vec<(u32, u32, String, u64, u64)> = Vec::with_capacity(snap.len());
    for entry in snap.iter() {
        let (ws, priv_b) = query_process_mem_bytes(entry.pid).unwrap_or((0, 0));
        raw.push((entry.pid, entry.parent_pid, entry.exe().to_string(), ws, priv_b));
    }
    group_process_tree(&raw, limit)
}

/// Terminates user-mode processes in a group after re-verifying denylist and PID identity
/// via QueryFullProcessImageNameW to prevent PID-reuse TOCTOU (QA P1-4).
pub fn terminate_user_process_group(exe_name: &str, pids: &[u32]) -> Result<usize, String> {
    let expected = exe_name.trim().to_ascii_lowercase();
    if expected.is_empty() || !is_user_killable_exe(&expected) {
        return Err(format!("Protected process cannot be terminated: {exe_name}"));
    }
    let self_pid = std::process::id();
    let mut killed = 0usize;

    for &pid in pids {
        if pid == 0 || pid == self_pid {
            continue;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, pid);
            if h.is_null() {
                continue;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok_name = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
            if ok_name && len > 0 {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                let base = full
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if base == expected && is_user_killable_exe(&base) && TerminateProcess(h, 1) != 0 {
                    killed += 1;
                }
            }
            CloseHandle(h);
        }
    }
    if killed > 0 {
        crate::platform::sys::proc_cache::global_process_cache().invalidate();
    }
    Ok(killed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wsl_and_killable_classification_and_denylist() {
        assert!(is_wsl_exe("vmmemwsl.exe"));
        assert!(is_wsl_exe("vmmem"));
        assert!(!is_wsl_exe("chrome.exe"));
        for protected in [
            "lsass.exe",
            "rust-pet.exe",
            "explorer.exe",
            "dwm.exe",
            "csrss.exe",
            "antigravity.exe",
            "audiodg.exe",
            "vmmemwsl.exe",
        ] {
            assert!(!is_user_killable_exe(protected), "{protected} must be protected");
            assert!(terminate_user_process_group(protected, &[12345]).is_err());
        }
        assert!(is_user_killable_exe("msedge.exe"));
        let killed = terminate_user_process_group("msedge.exe", &[std::process::id(), 0]).unwrap();
        assert_eq!(killed, 0);
    }

    #[test]
    fn test_group_process_tree_parent_child_and_wsl() {
        let raw = vec![
            (100, 10, "msedge.exe".into(), 200 * MIB, 180 * MIB),
            (101, 100, "msedge.exe".into(), 300 * MIB, 250 * MIB),
            (102, 100, "msedge.exe".into(), 150 * MIB, 120 * MIB),
            (103, 101, "msedge.exe".into(), 100 * MIB, 90 * MIB),
            (200, 10, "notepad.exe".into(), 20 * MIB, 15 * MIB),
            (300, 4, "vmmemWSL.exe".into(), 512 * MIB, 512 * MIB),
        ];
        let res = group_process_tree(&raw, 10);
        assert!(res.wsl_running);
        assert_eq!(res.wsl_mb, 512);
        assert_eq!(res.groups.len(), 3);
        // Top group is msedge.exe with 750 MB WS (1 root + 3 sub)
        let edge = &res.groups[0];
        assert_eq!(edge.exe_name, "msedge.exe");
        assert_eq!(edge.count, 4);
        assert_eq!(edge.root_pid, Some(100));
        assert_eq!(edge.child_count, 3);
        assert_eq!(edge.tree_label, "msedge.exe (1 root + 3 sub)");
        assert_eq!(edge.working_set_mb, 750);
        assert!(edge.user_killable);

        let wsl = &res.groups[1];
        assert_eq!(wsl.exe_name, "vmmemwsl.exe");
        assert!(!wsl.user_killable);

        let note = &res.groups[2];
        assert_eq!(note.tree_label, "notepad.exe");
        assert_eq!(note.child_count, 0);
    }
}
