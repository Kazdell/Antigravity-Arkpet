//! Background RAM / process / startup snapshot engine & adaptive polling (Sub-Plan 12A + 12B).
//! Keeps Win32 memory, process, and registry polling completely off the UI thread
//! via a double-buffered Arc<SysSnapshot> swapped under a sub-microsecond lock.

use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};


use super::cleanup::{
    list_hkcu_startup_entries, scan_top_process_groups, StartupEntry, TopProcessGroup,
};
use super::memory::{read_ram_snapshot, RamSnapshot};

pub const DEFAULT_RAM_INTERVAL_MS: u64 = 5_000;
pub const SLOW_RAM_INTERVAL_MS: u64 = 15_000;
const MIN_INTERVAL_MS: u64 = 2_000;
const MAX_INTERVAL_MS: u64 = 60_000;
const STARTUP_REFRESH_MS: u64 = 30_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SystemPowerInfo {
    pub on_battery: bool,
    pub battery_pct: Option<u8>,
    pub power_saver: bool,
}

/// Reads Windows AC/Battery/Battery-Saver state via GetSystemPowerStatus.
pub fn read_system_power_status() -> SystemPowerInfo {
    let mut st: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetSystemPowerStatus(&mut st) };
    if ok == 0 {
        return SystemPowerInfo::default();
    }
    SystemPowerInfo {
        on_battery: st.ACLineStatus == 0,
        battery_pct: (st.BatteryLifePercent <= 100).then_some(st.BatteryLifePercent),
        power_saver: st.SystemStatusFlag != 0,
    }
}

/// Pure deterministic policy choosing background RAM poll cadence (5s vs 15s).
pub fn recommended_poll_interval_ms(
    on_battery: bool,
    battery_pct: Option<u8>,
    power_saver: bool,
    fullscreen: bool,
    studio_system_open: bool,
) -> u64 {
    if studio_system_open {
        return DEFAULT_RAM_INTERVAL_MS;
    }
    if fullscreen || power_saver || (on_battery && battery_pct.is_some_and(|p| p <= 25)) {
        return SLOW_RAM_INTERVAL_MS;
    }
    DEFAULT_RAM_INTERVAL_MS
}

#[derive(Debug, Clone)]
pub struct SysSnapshot {
    pub seq: u64,
    pub ram: RamSnapshot,
    pub top_procs: Vec<TopProcessGroup>,
    pub startup_entries: Arc<[StartupEntry]>,
}

impl Default for SysSnapshot {
    fn default() -> Self {
        Self {
            seq: 0,
            ram: RamSnapshot::default(),
            top_procs: Vec::new(),
            startup_entries: Arc::from([]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerCtl {
    pub stop: bool,
    pub interval_ms: u64,
    pub wake_now: bool,
    pub include_startup: bool,
    pub startup_scan_enabled: bool,
    pub interval_changed: bool,
}

impl WorkerCtl {
    pub(crate) fn new(initial_interval_ms: u64) -> Self {
        Self {
            stop: false,
            interval_ms: clamp_interval_ms(initial_interval_ms),
            wake_now: false,
            include_startup: false,
            startup_scan_enabled: false,
            interval_changed: false,
        }
    }

    pub(crate) fn set_startup_scan_enabled(&mut self, enabled: bool) {
        self.startup_scan_enabled = enabled;
        if enabled {
            self.include_startup = true;
            self.wake_now = true;
        }
    }

    pub(crate) fn set_interval_ms(&mut self, interval_ms: u64) {
        let next = clamp_interval_ms(interval_ms);
        if next != self.interval_ms {
            self.interval_ms = next;
            self.interval_changed = true;
        }
    }

    pub(crate) fn should_keep_waiting(&self) -> bool {
        !self.stop && !self.wake_now && !self.interval_changed
    }

    pub(crate) fn clear_interval_changed(&mut self) {
        self.interval_changed = false;
    }

    pub(crate) fn request_refresh(&mut self, include_startup: bool) {
        self.wake_now = true;
        if include_startup {
            self.include_startup = true;
        }
    }

    pub(crate) fn take_cycle_flags(&mut self) -> bool {
        self.wake_now = false;
        self.interval_changed = false;
        let inc = self.include_startup;
        self.include_startup = false;
        inc
    }
}

#[inline]
pub(crate) fn clamp_interval_ms(ms: u64) -> u64 {
    ms.clamp(MIN_INTERVAL_MS, MAX_INTERVAL_MS)
}

pub(crate) fn publish_snapshot(slot: &Mutex<Arc<SysSnapshot>>, next: SysSnapshot) -> u64 {
    let seq = next.seq;
    let arc = Arc::new(next);
    if let Ok(mut guard) = slot.lock() {
        *guard = arc;
    }
    seq
}

fn collect_snapshot(
    prev_seq: u64,
    prev_startup: &Arc<[StartupEntry]>,
    include_startup: bool,
) -> SysSnapshot {
    let mut ram = read_ram_snapshot();
    let scan = scan_top_process_groups(10);
    ram.wsl_running = scan.wsl_running;
    ram.wsl_mb = scan.wsl_mb;
    let startup_entries = if include_startup {
        Arc::from(list_hkcu_startup_entries())
    } else {
        Arc::clone(prev_startup)
    };
    SysSnapshot {
        seq: prev_seq.saturating_add(1),
        ram,
        top_procs: scan.groups,
        startup_entries,
    }
}

pub struct RamSnapshotWorker {
    latest: Arc<Mutex<Arc<SysSnapshot>>>,
    ctl: Arc<(Mutex<WorkerCtl>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl RamSnapshotWorker {
    pub fn start(initial_interval_ms: u64) -> Self {
        let latest = Arc::new(Mutex::new(Arc::new(SysSnapshot::default())));
        let ctl = Arc::new((Mutex::new(WorkerCtl::new(initial_interval_ms)), Condvar::new()));

        let slot = Arc::clone(&latest);
        let ctl_bg = Arc::clone(&ctl);
        let handle = thread::Builder::new()
            .name("ram-snapshot-worker".into())
            .spawn(move || worker_loop(slot, ctl_bg))
            .ok();

        Self {
            latest,
            ctl,
            thread: handle,
        }
    }

    /// O(1) lock-free-style read: only locks long enough to clone the Arc.
    pub fn latest(&self) -> Arc<SysSnapshot> {
        self.latest
            .lock()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(SysSnapshot::default()))
    }

    pub fn request_refresh(&self, include_startup: bool) {
        let (lock, cvar) = &*self.ctl;
        if let Ok(mut ctl) = lock.lock() {
            ctl.request_refresh(include_startup);
            cvar.notify_all();
        }
    }

    pub fn set_interval_ms(&self, interval_ms: u64) {
        let (lock, cvar) = &*self.ctl;
        if let Ok(mut ctl) = lock.lock() {
            ctl.set_interval_ms(interval_ms);
            cvar.notify_all();
        }
    }

    /// Enables or disables periodic 30s HKCU\...\Run startup scans (Contract C, 14P2 #14).
    pub fn set_startup_scan_enabled(&self, enabled: bool) {
        let (lock, cvar) = &*self.ctl;
        if let Ok(mut ctl) = lock.lock() {
            ctl.set_startup_scan_enabled(enabled);
            if enabled {
                cvar.notify_all();
            }
        }
    }
}

impl Drop for RamSnapshotWorker {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.ctl;
        if let Ok(mut ctl) = lock.lock() {
            ctl.stop = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop(
    slot: Arc<Mutex<Arc<SysSnapshot>>>,
    ctl_pair: Arc<(Mutex<WorkerCtl>, Condvar)>,
) {
    let mut seq = 0u64;
    let mut cached_startup: Arc<[StartupEntry]> = Arc::from([]);
    let mut last_startup_t: Option<Instant> = None;

    loop {
        let include_startup = {
            let (lock, _) = &*ctl_pair;
            let Ok(mut ctl) = lock.lock() else {
                break;
            };
            if ctl.stop {
                break;
            }
            let scan_enabled = ctl.startup_scan_enabled;
            let requested = ctl.take_cycle_flags();
            requested
                || (scan_enabled
                    && last_startup_t
                        .is_none_or(|t| t.elapsed().as_millis() as u64 >= STARTUP_REFRESH_MS))
        };

        let snap = collect_snapshot(seq, &cached_startup, include_startup);
        seq = snap.seq;
        if include_startup {
            cached_startup = Arc::clone(&snap.startup_entries);
            last_startup_t = Some(Instant::now());
        }
        publish_snapshot(&slot, snap);

        let (lock, cvar) = &*ctl_pair;
        let Ok(ctl) = lock.lock() else {
            break;
        };
        if ctl.stop {
            break;
        }
        if ctl.wake_now {
            continue;
        }
        let wait_dur = Duration::from_millis(ctl.interval_ms);
        let Ok((mut guard, _)) = cvar.wait_timeout_while(ctl, wait_dur, |c| c.should_keep_waiting())
        else {
            break;
        };
        guard.clear_interval_changed();
        if guard.stop {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_14p1_interval_changed_breaks_wait_predicate_and_resets() {
        let mut ctl = WorkerCtl::new(15_000);
        assert!(ctl.should_keep_waiting());
        ctl.set_interval_ms(15_000);
        assert!(ctl.should_keep_waiting(), "same interval must not spuriously wake");
        ctl.set_interval_ms(5_000);
        assert_eq!(ctl.interval_ms, 5_000);
        assert!(ctl.interval_changed);
        assert!(!ctl.should_keep_waiting(), "15s -> 5s must break wait_timeout_while immediately");
        ctl.clear_interval_changed();
        assert!(ctl.should_keep_waiting());
    }

    use super::*;

    #[test]
    fn test_worker_ctl_clamps_interval_and_tracks_flags() {
        let mut ctl = WorkerCtl::new(500);
        assert_eq!(ctl.interval_ms, MIN_INTERVAL_MS);
        assert!(!ctl.include_startup);
        assert!(!ctl.startup_scan_enabled);
        assert!(!ctl.stop);

        ctl.set_startup_scan_enabled(true);
        assert!(ctl.startup_scan_enabled);
        assert!(ctl.include_startup);
        assert!(ctl.wake_now);

        ctl.set_interval_ms(120_000);
        assert_eq!(ctl.interval_ms, MAX_INTERVAL_MS);

        ctl.set_interval_ms(15_000);
        assert_eq!(ctl.interval_ms, 15_000);

        assert!(ctl.take_cycle_flags());
        assert!(!ctl.include_startup);
        assert!(!ctl.wake_now);

        ctl.request_refresh(false);
        assert!(ctl.wake_now);
        assert!(!ctl.include_startup);

        ctl.request_refresh(true);
        assert!(ctl.wake_now);
        assert!(ctl.include_startup);

        ctl.request_refresh(false);
        assert!(ctl.include_startup);
        assert!(ctl.take_cycle_flags());
        assert!(!ctl.wake_now);
        assert!(!ctl.include_startup);

        ctl.stop = true;
        assert!(ctl.stop);
    }

    #[test]
    fn test_snapshot_publish_increments_seq_and_preserves_old_arc() {
        let slot = Mutex::new(Arc::new(SysSnapshot::default()));
        let s0 = slot.lock().unwrap().clone();
        assert_eq!(s0.seq, 0);

        let mut snap1 = SysSnapshot { seq: 1, ..SysSnapshot::default() };
        snap1.ram.total_mb = 16_384;
        snap1.ram.load_pct = 55;
        assert_eq!(publish_snapshot(&slot, snap1), 1);

        let ui_held = slot.lock().unwrap().clone();
        assert_eq!(ui_held.seq, 1);
        assert_eq!(ui_held.ram.load_pct, 55);

        let mut snap2 = SysSnapshot { seq: 2, ..SysSnapshot::default() };
        snap2.ram.total_mb = 16_384;
        snap2.ram.load_pct = 72;
        assert_eq!(publish_snapshot(&slot, snap2), 2);

        let latest = slot.lock().unwrap().clone();
        assert_eq!(latest.seq, 2);
        assert_eq!(latest.ram.load_pct, 72);
        assert_eq!(ui_held.seq, 1);
        assert_eq!(ui_held.ram.load_pct, 55);
    }

    #[test]
    fn test_recommended_poll_interval_ms_all_branches() {
        // 1. Studio System tab open always forces 5s responsiveness
        assert_eq!(recommended_poll_interval_ms(true, Some(10), true, true, true), 5_000);
        // 2. Fullscreen slows to 15s
        assert_eq!(recommended_poll_interval_ms(false, Some(100), false, true, false), 15_000);
        // 3. Power Saver slows to 15s
        assert_eq!(recommended_poll_interval_ms(false, Some(80), true, false, false), 15_000);
        // 4. On battery <= 25% slows to 15s (boundary 25% vs 26%)
        assert_eq!(recommended_poll_interval_ms(true, Some(25), false, false, false), 15_000);
        assert_eq!(recommended_poll_interval_ms(true, Some(10), false, false, false), 15_000);
        assert_eq!(recommended_poll_interval_ms(true, Some(26), false, false, false), 5_000);
        assert_eq!(recommended_poll_interval_ms(true, None, false, false, false), 5_000);
        // 5. AC power normal -> 5s
        assert_eq!(recommended_poll_interval_ms(false, Some(15), false, false, false), 5_000);
    }
}