//! Background RAM / process / startup snapshot engine & adaptive polling (Sub-Plan 12A + 12B).
//! Keeps Win32 memory, process, and registry polling completely off the UI thread
//! via a double-buffered Arc<SysSnapshot> swapped under a sub-microsecond lock.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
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
const PROC_SCAN_IDLE_FALLBACK_MS: u64 = 30_000;
const RAM_HIGH_PRESSURE_PCT: u8 = 82;

pub(crate) fn should_scan_top_procs(
    system_tab_open: bool,
    ram_load_pct: u8,
    force_wake: bool,
    elapsed_since_proc_scan_ms: Option<u64>,
) -> bool {
    system_tab_open
        || force_wake
        || ram_load_pct >= RAM_HIGH_PRESSURE_PCT
        || elapsed_since_proc_scan_ms.is_none_or(|ms| ms >= PROC_SCAN_IDLE_FALLBACK_MS)
}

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
    prev_top_procs: &[TopProcessGroup],
    prev_wsl: (bool, u64),
    include_startup: bool,
    include_procs: bool,
) -> (SysSnapshot, bool) {
    let mut ram = read_ram_snapshot();
    let should_scan_procs = include_procs || ram.load_pct >= RAM_HIGH_PRESSURE_PCT;
    let top_procs = if should_scan_procs {
        let scan = scan_top_process_groups(10);
        ram.wsl_running = scan.wsl_running;
        ram.wsl_mb = scan.wsl_mb;
        scan.groups
    } else {
        ram.wsl_running = prev_wsl.0;
        ram.wsl_mb = prev_wsl.1;
        prev_top_procs.to_vec()
    };
    let startup_entries = if include_startup {
        Arc::from(list_hkcu_startup_entries())
    } else {
        Arc::clone(prev_startup)
    };
    (
        SysSnapshot {
            seq: prev_seq.saturating_add(1),
            ram,
            top_procs,
            startup_entries,
        },
        should_scan_procs,
    )
}

const RAM_HISTORY_CAP: usize = 120;

/// Compact RAM history sample stored inside `RevisionedRamHistory` (keeps `platform` acyclic wrt `core`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RamHistorySample {
    pub load_pct: u8,
    pub standby_pct: u8,
    pub commit_pct: u8,
    pub avail_mb: u32,
    pub in_use_mb: u64,
    pub total_mb: u64,
}

impl RamHistorySample {
    #[inline]
    pub fn from_snapshot(snap: &RamSnapshot) -> Self {
        let sb_mb = snap.standby_mb.unwrap_or(snap.system_cache_mb);
        let standby_pct = if snap.total_mb > 0 {
            ((sb_mb as f64 / snap.total_mb as f64) * 100.0).round().clamp(0.0, 100.0) as u8
        } else {
            0
        };
        let commit_pct = if snap.commit_limit_mb > 0 {
            ((snap.commit_used_mb as f64 / snap.commit_limit_mb as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8
        } else {
            0
        };
        Self {
            load_pct: snap.load_pct,
            standby_pct,
            commit_pct,
            avail_mb: snap.avail_mb.min(u32::MAX as u64) as u32,
            in_use_mb: snap.in_use_mb,
            total_mb: snap.total_mb,
        }
    }
}

pub const MAX_HISTORY_TOP_EXE_CHARS: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RamHistoryPoint {
    pub ram_pct: u8,
    pub commit_pct: u8,
    pub top_exe: String,
    pub top_mb: u32,
}

struct HistoryInner {
    rev: u64,
    samples: VecDeque<RamHistorySample>,
    points: VecDeque<RamHistoryPoint>,
    published: Arc<[RamHistorySample]>,
}

/// SP-2: Revisioned RAM history with a single atomic revision check (`history_rev`)
/// and end-of-tick batch publish as `Arc<[RamHistorySample]>` so UI/HUD skip cloning when unchanged.
pub struct RevisionedRamHistory {
    history_rev: AtomicU64,
    inner: Mutex<HistoryInner>,
}

impl Default for RevisionedRamHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl RevisionedRamHistory {
    pub fn new() -> Self {
        Self {
            history_rev: AtomicU64::new(0),
            inner: Mutex::new(HistoryInner {
                rev: 0,
                samples: VecDeque::with_capacity(RAM_HISTORY_CAP),
                points: VecDeque::with_capacity(RAM_HISTORY_CAP),
                published: Arc::from([]),
            }),
        }
    }

    #[inline]
    pub fn revision(&self) -> u64 {
        self.history_rev.load(Ordering::Acquire)
    }

    /// Pushes a snapshot and batch-publishes the updated `Arc<[RamHistorySample]>` once per tick.
    #[allow(dead_code)] // Backward-compat API
    pub fn push_snapshot(&self, snap: &RamSnapshot) -> u64 {
        self.push_snapshot_with_top(snap, "", 0)
    }

    pub fn push_snapshot_with_top(&self, snap: &RamSnapshot, top_exe: &str, top_mb: u32) -> u64 {
        if snap.total_mb == 0 {
            return self.revision();
        }
        let sample = RamHistorySample::from_snapshot(snap);
        let point = RamHistoryPoint {
            ram_pct: sample.load_pct,
            commit_pct: sample.commit_pct,
            top_exe: top_exe.trim().chars().take(MAX_HISTORY_TOP_EXE_CHARS).collect(),
            top_mb,
        };
        self.push_sample_and_point(sample, point)
    }

    #[allow(dead_code)] // Backward-compat API
    pub fn push_sample(&self, sample: RamHistorySample) -> u64 {
        let point = RamHistoryPoint {
            ram_pct: sample.load_pct,
            commit_pct: sample.commit_pct,
            top_exe: String::new(),
            top_mb: 0,
        };
        self.push_sample_and_point(sample, point)
    }

    fn push_sample_and_point(&self, sample: RamHistorySample, point: RamHistoryPoint) -> u64 {
        if let Ok(mut g) = self.inner.lock() {
            if g.samples.len() >= RAM_HISTORY_CAP {
                g.samples.pop_front();
            }
            g.samples.push_back(sample);
            if g.points.len() >= RAM_HISTORY_CAP {
                g.points.pop_front();
            }
            g.points.push_back(point);
            g.published = g.samples.iter().copied().collect::<Vec<_>>().into();
            g.rev = g.rev.saturating_add(1);
            let next_rev = g.rev;
            self.history_rev.store(next_rev, Ordering::Release);
            return next_rev;
        }
        self.revision()
    }

    #[allow(dead_code)] // Wave B FE API (Sprint 1.7)
    pub fn recent_points(&self) -> Vec<RamHistoryPoint> {
        self.inner
            .lock()
            .map(|g| g.points.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Single atomic load fast-path: returns `None` without locking when `last_rev` is current;
    /// when changed, reads `(rev, published)` consistently under the same `HistoryInner` lock.
    pub fn snapshot_if_changed(&self, last_rev: u64) -> Option<(u64, Arc<[RamHistorySample]>)> {
        if self.history_rev.load(Ordering::Acquire) == last_rev {
            return None;
        }
        let g = self.inner.lock().ok()?;
        (g.rev != last_rev).then(|| (g.rev, Arc::clone(&g.published)))
    }

    #[allow(dead_code)] // SP-2 helper for direct snapshot reads.
    pub fn latest(&self) -> (u64, Arc<[RamHistorySample]>) {
        self.inner
            .lock()
            .map(|g| (g.rev, Arc::clone(&g.published)))
            .unwrap_or_else(|_| (0, Arc::from([])))
    }
}

pub struct RamSnapshotWorker {
    latest: Arc<Mutex<Arc<SysSnapshot>>>,
    #[allow(dead_code)] // W0 SP-2; accessed via history() in W1.
    history: Arc<RevisionedRamHistory>,
    ctl: Arc<(Mutex<WorkerCtl>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl RamSnapshotWorker {
    pub fn start(initial_interval_ms: u64) -> Self {
        let latest = Arc::new(Mutex::new(Arc::new(SysSnapshot::default())));
        let history = Arc::new(RevisionedRamHistory::new());
        let ctl = Arc::new((Mutex::new(WorkerCtl::new(initial_interval_ms)), Condvar::new()));

        let slot = Arc::clone(&latest);
        let hist_bg = Arc::clone(&history);
        let ctl_bg = Arc::clone(&ctl);
        let handle = thread::Builder::new()
            .name("ram-snapshot-worker".into())
            .spawn(move || worker_loop(slot, hist_bg, ctl_bg))
            .ok();

        Self {
            latest,
            history,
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

    /// Returns the shared `RevisionedRamHistory` updated at the end of each worker tick.
    #[allow(dead_code)] // W0 SP-2; consumed by tab_system/hud_sync in W1.
    pub fn history(&self) -> Arc<RevisionedRamHistory> {
        Arc::clone(&self.history)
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
    history: Arc<RevisionedRamHistory>,
    ctl_pair: Arc<(Mutex<WorkerCtl>, Condvar)>,
) {
    let mut seq = 0u64;
    let mut cached_startup: Arc<[StartupEntry]> = Arc::from([]);
    let mut cached_top_procs: Vec<TopProcessGroup> = Vec::new();
    let mut cached_wsl: (bool, u64) = (false, 0);
    let mut last_startup_t: Option<Instant> = None;
    let mut last_proc_scan_t: Option<Instant> = None;

    loop {
        let (include_startup, force_wake) = {
            let (lock, _) = &*ctl_pair;
            let Ok(mut ctl) = lock.lock() else {
                break;
            };
            if ctl.stop {
                break;
            }
            let scan_enabled = ctl.startup_scan_enabled;
            let woke = ctl.wake_now;
            let requested = ctl.take_cycle_flags();
            let inc_startup = requested
                || (scan_enabled
                    && last_startup_t
                        .is_none_or(|t| t.elapsed().as_millis() as u64 >= STARTUP_REFRESH_MS));
            (inc_startup, woke)
        };

        let system_tab_open = crate::platform::sys::activity::app_activity().is_system_tab_open();
        let elapsed_ms = last_proc_scan_t.map(|t| t.elapsed().as_millis() as u64);
        let include_procs = should_scan_top_procs(system_tab_open, 0, force_wake, elapsed_ms);

        let (snap, scanned_procs) = collect_snapshot(
            seq,
            &cached_startup,
            &cached_top_procs,
            cached_wsl,
            include_startup,
            include_procs,
        );
        seq = snap.seq;
        if scanned_procs {
            cached_top_procs = snap.top_procs.clone();
            cached_wsl = (snap.ram.wsl_running, snap.ram.wsl_mb);
            last_proc_scan_t = Some(Instant::now());
        }
        if include_startup {
            cached_startup = Arc::clone(&snap.startup_entries);
            last_startup_t = Some(Instant::now());
        }
        let (top_exe, top_mb) = snap
            .top_procs
            .first()
            .map(|p| (p.exe_name.as_str(), p.working_set_mb.min(u32::MAX as u64) as u32))
            .unwrap_or(("", 0));
        history.push_snapshot_with_top(&snap.ram, top_exe, top_mb);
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

    #[test]
    fn sp2_revisioned_ram_history_skips_unchanged_and_publishes_arc() {
        let hist = RevisionedRamHistory::new();
        assert_eq!(hist.revision(), 0);
        assert!(hist.snapshot_if_changed(0).is_none());

        // Zero total_mb snapshot is ignored without bumping revision.
        assert_eq!(hist.push_snapshot(&RamSnapshot::default()), 0);
        assert!(hist.snapshot_if_changed(0).is_none());

        let mut snap = RamSnapshot {
            total_mb: 16_384,
            in_use_mb: 8_192,
            load_pct: 50,
            ..RamSnapshot::default()
        };
        let rev1 = hist.push_snapshot(&snap);
        assert_eq!(rev1, 1);

        let (r, samples1) = hist.snapshot_if_changed(0).expect("rev 1 must publish");
        assert_eq!(r, 1);
        assert_eq!(samples1.len(), 1);
        assert_eq!(samples1[0].load_pct, 50);

        // Same revision returns None without cloning Vec.
        assert!(hist.snapshot_if_changed(1).is_none());

        // Second tick publishes new Arc<[RamSample]> with rev=2.
        snap.load_pct = 62;
        let rev2 = hist.push_snapshot(&snap);
        assert_eq!(rev2, 2);
        let (r2, samples2) = hist.snapshot_if_changed(1).expect("rev 2 must publish");
        assert_eq!(r2, 2);
        assert_eq!(samples2.len(), 2);
        assert_eq!(samples2[1].load_pct, 62);
        assert!(!Arc::ptr_eq(&samples1, &samples2));
    }

    #[test]
    fn test_should_scan_top_procs_gating() {
        assert!(should_scan_top_procs(false, 40, false, None));
        assert!(!should_scan_top_procs(false, 40, false, Some(5_000)));
        assert!(!should_scan_top_procs(false, RAM_HIGH_PRESSURE_PCT - 1, false, Some(29_999)));
        assert!(should_scan_top_procs(true, 40, false, Some(5_000)));
        assert!(should_scan_top_procs(false, 40, true, Some(5_000)));
        assert!(should_scan_top_procs(false, RAM_HIGH_PRESSURE_PCT, false, Some(5_000)));
        assert!(should_scan_top_procs(false, 40, false, Some(PROC_SCAN_IDLE_FALLBACK_MS)));
    }
}