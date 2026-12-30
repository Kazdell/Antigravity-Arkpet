#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const CRASH_LOG_FILE: &str = "crash_last.log";
const BOOT_GUARD_FILE: &str = "boot_guard.json";
const RAPID_CRASH_WINDOW_SECS: u64 = 10;
const STABLE_UPTIME_SECS: f32 = 15.0;

static IN_PANIC_HOOK: AtomicBool = AtomicBool::new(false);
static COMPANION_COUNT: AtomicUsize = AtomicUsize::new(0);
static MONITOR_COUNT: AtomicUsize = AtomicUsize::new(1);
static ACTIVE_PET_ID: OnceLock<RwLock<String>> = OnceLock::new();

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn set_crash_context(active_pet_id: &str, companion_count: usize, monitor_count: usize) {
    COMPANION_COUNT.store(companion_count, Ordering::Relaxed);
    MONITOR_COUNT.store(monitor_count.max(1), Ordering::Relaxed);
    let lock = ACTIVE_PET_ID.get_or_init(|| RwLock::new(String::new()));
    if let Ok(mut g) = lock.try_write() {
        g.clear();
        g.push_str(active_pet_id);
    }
}

pub fn format_redacted_crash_report(
    version: &str,
    timestamp_secs: u64,
    location: Option<(&str, u32, u32)>,
    active_pet_id: &str,
    companion_count: usize,
    monitor_count: usize,
) -> String {
    let loc = match location {
        Some((file, line, col)) => format!("{file}:{line}:{col}"),
        None => "unknown".to_string(),
    };
    let pet = if active_pet_id.trim().is_empty() {
        "unknown"
    } else {
        active_pet_id.trim()
    };
    format!(
        "version={version}
timestamp={timestamp_secs}
location={loc}
active_pet_id={pet}
companion_count={companion_count}
monitor_count={monitor_count}
"
    )
}

/// Installs a structured, redacted crash hook chained onto the previous panic hook
/// (preserving tray icon cleanup in `main.rs`). Never reads or logs `info.payload()`.
pub fn install_crash_hook(rt_dir: PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if IN_PANIC_HOOK
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let loc = info.location().map(|l| (l.file(), l.line(), l.column()));
            let pet_id = ACTIVE_PET_ID
                .get()
                .and_then(|l| l.try_read().ok().map(|g| g.clone()))
                .unwrap_or_default();
            let report = format_redacted_crash_report(
                env!("CARGO_PKG_VERSION"),
                now_epoch_secs(),
                loc,
                &pet_id,
                COMPANION_COUNT.load(Ordering::Relaxed),
                MONITOR_COUNT.load(Ordering::Relaxed),
            );
            let _ = std::fs::create_dir_all(&rt_dir);
            let _ = std::fs::write(rt_dir.join(CRASH_LOG_FILE), report.as_bytes());
            IN_PANIC_HOOK.store(false, Ordering::SeqCst);
        }
        prev(info);
    }));
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct BootGuardFile {
    clean_exit: bool,
    consecutive_crashes: u32,
    last_start_epoch: u64,
    safe_mode: bool,
}

impl Default for BootGuardFile {
    fn default() -> Self {
        Self {
            clean_exit: true,
            consecutive_crashes: 0,
            last_start_epoch: 0,
            safe_mode: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BootGuard {
    path: PathBuf,
    state: BootGuardFile,
    stabilized: bool,
}

impl BootGuard {
    pub fn record_startup(rt_dir: &Path) -> Self {
        Self::record_startup_at(rt_dir, now_epoch_secs())
    }

    /// Wave 16D (SP-2): Planned privilege handoff resets crash streak & safe_mode while keeping `clean_exit = false`.
    pub fn record_handoff_startup(rt_dir: &Path) -> Self {
        Self::record_handoff_startup_at(rt_dir, now_epoch_secs())
    }

    pub fn record_handoff_startup_at(rt_dir: &Path, now_secs: u64) -> Self {
        let path = rt_dir.join(BOOT_GUARD_FILE);
        let guard = Self {
            path,
            state: BootGuardFile {
                clean_exit: false,
                consecutive_crashes: 0,
                last_start_epoch: now_secs,
                safe_mode: false,
            },
            stabilized: false,
        };
        guard.save();
        guard
    }

    pub fn record_startup_at(rt_dir: &Path, now_secs: u64) -> Self {
        let path = rt_dir.join(BOOT_GUARD_FILE);
        let prev = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<BootGuardFile>(&s).ok())
            .unwrap_or_default();

        let (consecutive_crashes, safe_mode) = if prev.clean_exit {
            (0, false)
        } else {
            let delta = now_secs.saturating_sub(prev.last_start_epoch);
            let next_crashes = if prev.last_start_epoch == 0 || delta < RAPID_CRASH_WINDOW_SECS {
                prev.consecutive_crashes.saturating_add(1)
            } else {
                1
            };
            (next_crashes, next_crashes >= 2)
        };

        let guard = Self {
            path,
            state: BootGuardFile {
                clean_exit: false,
                consecutive_crashes,
                last_start_epoch: now_secs,
                safe_mode,
            },
            stabilized: false,
        };
        guard.save();
        guard
    }

    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&self.state) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, json.as_bytes()).is_ok()
                && std::fs::rename(&tmp, &self.path).is_err()
            {
                let _ = std::fs::write(&self.path, json.as_bytes());
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    pub fn is_safe_mode(&self) -> bool {
        self.state.safe_mode
    }

    pub fn consecutive_crashes(&self) -> u32 {
        self.state.consecutive_crashes
    }

    pub fn maybe_mark_stable(&mut self, uptime_secs: f32) {
        if self.stabilized || uptime_secs < STABLE_UPTIME_SECS {
            return;
        }
        self.stabilized = true;
        if self.state.consecutive_crashes != 0 || self.state.safe_mode {
            self.state.consecutive_crashes = 0;
            self.state.safe_mode = false;
            self.save();
        }
    }

    pub fn mark_clean_exit(&mut self) {
        self.state.clean_exit = true;
        self.state.consecutive_crashes = 0;
        self.state.safe_mode = false;
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ac2_crash_report_redaction_excludes_payload() {
        let report = format_redacted_crash_report(
            "1.2.0",
            1_700_000_000,
            Some(("src/main.rs", 42, 7)),
            "002_amiya",
            3,
            2,
        );
        assert!(report.contains("version=1.2.0"));
        assert!(report.contains("timestamp=1700000000"));
        assert!(report.contains("location=src/main.rs:42:7"));
        assert!(report.contains("active_pet_id=002_amiya"));
        assert!(report.contains("companion_count=3"));
        assert!(report.contains("monitor_count=2"));
        assert!(!report.contains("payload"));
    }

    #[test]
    fn test_ac2_boot_guard_clean_exit_and_safe_mode_trigger() {
        let dir = std::env::temp_dir().join("rust_pet_boot_guard_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Clean exits within < 10s never trigger false-positive safe mode
        let mut g1 = BootGuard::record_startup_at(&dir, 1000);
        assert!(!g1.is_safe_mode());
        g1.mark_clean_exit();

        let mut g2 = BootGuard::record_startup_at(&dir, 1002);
        assert!(!g2.is_safe_mode());
        g2.mark_clean_exit();

        // Unclean crash #1 at t=2000 -> counter 1, not yet safe mode
        let _c1 = BootGuard::record_startup_at(&dir, 2000);
        let _c2 = BootGuard::record_startup_at(&dir, 2003);
        assert_eq!(_c2.consecutive_crashes(), 1);
        assert!(!_c2.is_safe_mode());

        // Unclean crash #2 at t=2006 (< 10s) -> counter 2, safe mode enabled!
        let mut c3 = BootGuard::record_startup_at(&dir, 2006);
        assert_eq!(c3.consecutive_crashes(), 2);
        assert!(c3.is_safe_mode());

        // Running stably >= 15s resets crash counter & safe mode
        c3.maybe_mark_stable(15.0);
        assert_eq!(c3.consecutive_crashes(), 0);
        assert!(!c3.is_safe_mode());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_16d_boot_guard_handoff_resets_crashes_keeps_clean_exit_false() {
        let dir = std::env::temp_dir().join(format!("rust_pet_boot_guard_16d_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let _c1 = BootGuard::record_startup_at(&dir, 5000);
        let _c2 = BootGuard::record_startup_at(&dir, 5002);
        let _c3 = BootGuard::record_startup_at(&dir, 5004);
        assert!(_c3.is_safe_mode());

        let handoff = BootGuard::record_handoff_startup_at(&dir, 5005);
        assert_eq!(handoff.consecutive_crashes(), 0);
        assert!(!handoff.is_safe_mode());
        let raw = std::fs::read_to_string(dir.join(BOOT_GUARD_FILE)).unwrap();
        let parsed: BootGuardFile = serde_json::from_str(&raw).unwrap();
        assert!(!parsed.clean_exit);
        assert_eq!(parsed.consecutive_crashes, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
