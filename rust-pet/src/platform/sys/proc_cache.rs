//! SP-1: Shared ProcessSnapshotCache for CreateToolhelp32Snapshot callers (P2-01 & P5-23).
//! Caches `Arc<[ProcEntry]>` with a 250-500ms TTL and supports immediate invalidation
//! when a process is terminated or the foreground PID changes.

#![allow(dead_code)] // W0 shared primitive (SP-1); consumers wire in W1.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

/// Default TTL in milliseconds (within the 250-500ms shared-primitive budget).
pub const DEFAULT_PROC_CACHE_TTL_MS: u64 = 350;
const MIN_PROC_CACHE_TTL_MS: u64 = 250;
const MAX_PROC_CACHE_TTL_MS: u64 = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcEntry {
    pub pid: u32,
    pub parent_pid: u32,
    pub exe_lower: Box<str>,
}

impl ProcEntry {
    pub fn new(pid: u32, parent_pid: u32, exe_name: &str) -> Self {
        Self {
            pid,
            parent_pid,
            exe_lower: exe_name.to_ascii_lowercase().into_boxed_str(),
        }
    }

    #[inline]
    pub fn exe(&self) -> &str {
        &self.exe_lower
    }
}

struct CachedSnapshot {
    captured_ms: u64,
    valid: bool,
    entries: Arc<[ProcEntry]>,
}

pub struct ProcessSnapshotCache {
    ttl_ms: u64,
    epoch_start: Instant,
    last_fg_pid: AtomicU32,
    generation: AtomicU64,
    inner: Mutex<CachedSnapshot>,
}

static GLOBAL_PROC_CACHE: OnceLock<ProcessSnapshotCache> = OnceLock::new();

pub fn global_process_cache() -> &'static ProcessSnapshotCache {
    GLOBAL_PROC_CACHE.get_or_init(|| ProcessSnapshotCache::new(DEFAULT_PROC_CACHE_TTL_MS))
}

impl ProcessSnapshotCache {
    pub fn new(ttl_ms: u64) -> Self {
        Self {
            ttl_ms: ttl_ms.clamp(MIN_PROC_CACHE_TTL_MS, MAX_PROC_CACHE_TTL_MS),
            epoch_start: Instant::now(),
            last_fg_pid: AtomicU32::new(0),
            generation: AtomicU64::new(0),
            inner: Mutex::new(CachedSnapshot {
                captured_ms: 0,
                valid: false,
                entries: Arc::from([]),
            }),
        }
    }

    #[inline]
    pub fn ttl_ms(&self) -> u64 {
        self.ttl_ms
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Invalidates the cached process snapshot immediately (call after terminating a process).
    pub fn invalidate(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.valid = false;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// Invalidates the cache if the observed foreground PID changed. Returns `true` if invalidated.
    pub fn invalidate_if_fg_changed(&self, fg_pid: u32) -> bool {
        let prev = self.last_fg_pid.swap(fg_pid, Ordering::AcqRel);
        if prev != fg_pid {
            self.invalidate();
            true
        } else {
            false
        }
    }

    /// Returns a cached `Arc<[ProcEntry]>` if within TTL, otherwise captures a fresh Win32 snapshot.
    pub fn snapshot(&self) -> Arc<[ProcEntry]> {
        let now_ms = self.epoch_start.elapsed().as_millis() as u64;
        self.snapshot_with_loader(now_ms, capture_win32_process_snapshot)
    }

    /// Deterministic snapshot accessor using caller-provided monotonic `now_ms` and `loader`.
    pub fn snapshot_with_loader<F>(&self, now_ms: u64, loader: F) -> Arc<[ProcEntry]>
    where
        F: FnOnce() -> Vec<ProcEntry>,
    {
        if let Ok(g) = self.inner.lock() {
            if g.valid && now_ms.saturating_sub(g.captured_ms) < self.ttl_ms {
                return Arc::clone(&g.entries);
            }
        }
        let fresh: Arc<[ProcEntry]> = Arc::from(loader());
        if let Ok(mut g) = self.inner.lock() {
            g.captured_ms = now_ms;
            g.valid = true;
            g.entries = Arc::clone(&fresh);
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        fresh
    }

    pub fn find_exe_by_pid(&self, pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        let snap = self.snapshot();
        snap.iter()
            .find(|e| e.pid == pid)
            .map(|e| e.exe().to_string())
    }

    pub fn contains_exe(&self, exe_lower: &str) -> bool {
        let snap = self.snapshot();
        snap.iter().any(|e| e.exe() == exe_lower)
    }
}

pub fn capture_win32_process_snapshot() -> Vec<ProcEntry> {
    let mut out = Vec::with_capacity(256);
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return out;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let len = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                if len > 0 {
                    let name = String::from_utf16_lossy(&pe.szExeFile[..len]);
                    if !name.trim().is_empty() {
                        out.push(ProcEntry::new(
                            pe.th32ProcessID,
                            pe.th32ParentProcessID,
                            &name,
                        ));
                    }
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sp1_cache_hits_within_ttl_and_refreshes_after_ttl() {
        let cache = ProcessSnapshotCache::new(300);
        assert_eq!(cache.ttl_ms(), 300);
        let mut loads = 0usize;

        let s1 = cache.snapshot_with_loader(1000, || {
            loads += 1;
            vec![ProcEntry::new(42, 1, "Antigravity.EXE")]
        });
        assert_eq!(loads, 1);
        assert_eq!(s1[0].exe(), "antigravity.exe");

        // Within TTL (1000 + 299 < 1300) -> cache hit, same Arc pointer.
        let s2 = cache.snapshot_with_loader(1299, || {
            loads += 1;
            vec![ProcEntry::new(99, 1, "other.exe")]
        });
        assert_eq!(loads, 1);
        assert!(Arc::ptr_eq(&s1, &s2));

        // At TTL boundary (1300 - 1000 == 300) -> cache miss, reload.
        let s3 = cache.snapshot_with_loader(1300, || {
            loads += 1;
            vec![ProcEntry::new(99, 1, "other.exe")]
        });
        assert_eq!(loads, 2);
        assert_eq!(s3[0].pid, 99);
    }

    #[test]
    fn sp1_invalidate_and_fg_pid_change_bust_cache() {
        let cache = ProcessSnapshotCache::new(400);
        let mut loads = 0usize;

        let _ = cache.snapshot_with_loader(100, || {
            loads += 1;
            vec![ProcEntry::new(10, 1, "code.exe")]
        });
        assert_eq!(loads, 1);

        // Explicit invalidate forces reload even at same timestamp.
        cache.invalidate();
        let _ = cache.snapshot_with_loader(100, || {
            loads += 1;
            vec![ProcEntry::new(10, 1, "code.exe")]
        });
        assert_eq!(loads, 2);

        // Foreground PID change invalidates; repeating same PID does not.
        assert!(cache.invalidate_if_fg_changed(777));
        assert!(!cache.invalidate_if_fg_changed(777));
        let _ = cache.snapshot_with_loader(150, || {
            loads += 1;
            vec![ProcEntry::new(777, 1, "chrome.exe")]
        });
        assert_eq!(loads, 3);
    }

    #[test]
    fn sp1_ttl_is_clamped_to_250_500ms_budget() {
        assert_eq!(ProcessSnapshotCache::new(50).ttl_ms(), 250);
        assert_eq!(ProcessSnapshotCache::new(9999).ttl_ms(), 500);
    }
}
