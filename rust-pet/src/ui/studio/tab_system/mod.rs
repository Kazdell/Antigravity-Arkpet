pub(in crate::ui::studio) mod automation_ui;
mod cleaners_ui;
pub(in crate::ui::studio) mod controls;
mod controls_ops;
mod proc_table;
mod render;
mod sparkline;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use crate::platform::sys::cleanup::{
    execute_app_cache_cleanup, execute_temp_cleanup, list_hkcu_startup_entries,
    scan_app_cache_preview, scan_temp_cleanup_preview, scan_top_process_groups, AppCachePreview,
    TempCleanupItem, TempCleanupPreview, TempCleanupReport,
};
use crate::platform::sys::memory::{read_ram_snapshot, FlushReport};
use crate::core::sys_health::{RamHistoryPoint, RamHistoryRing, RamSample};
use crate::platform::sys::ram_worker::{RamSnapshotWorker, SysSnapshot};

pub(in crate::ui::studio) use controls::SysCmd;

const CONFIRM_KILL_TIMEOUT_SECS: u64 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum SysNumericField {
    UsedPct,
    StandbyPct,
    AvailGb,
    StandbyGb,
    CommitPct,
    CooldownMin,
}

/// Categorizes a `%TEMP%` preview item: `0 = .tmp`, `1 = .dmp`, `2 = directory`.
fn temp_item_category(item: &TempCleanupItem) -> usize {
    if item.is_dir {
        2
    } else if item
        .path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dmp"))
    {
        1
    } else {
        0
    }
}

impl super::StudioWindow {
    pub(super) fn filter_app_cache_preview(
        prev: &AppCachePreview,
        selected: &HashSet<String>,
    ) -> AppCachePreview {
        let groups: Vec<_> = prev
            .groups
            .iter()
            .filter(|g| selected.contains(&g.app_name))
            .cloned()
            .collect();
        let total_bytes = groups.iter().map(|g| g.bytes).fold(0u64, u64::saturating_add);
        let file_count = groups.iter().map(|g| g.file_count).sum();
        AppCachePreview {
            groups,
            total_bytes,
            file_count,
        }
    }

    pub(super) fn filter_temp_preview(
        prev: &TempCleanupPreview,
        cats: [bool; 3],
    ) -> TempCleanupPreview {
        let mut out = TempCleanupPreview::default();
        for item in &prev.items {
            let cat = temp_item_category(item);
            if !cats[cat] {
                continue;
            }
            out.total_bytes = out.total_bytes.saturating_add(item.bytes);
            if item.is_dir {
                out.dir_count += 1;
            } else {
                out.file_count += 1;
            }
            out.items.push(item.clone());
        }
        out
    }
}


enum SysJob {
    ScanAppCache,
    CleanAppCache(AppCachePreview),
    ScanTemp,
    CleanTemp(TempCleanupPreview),
}

enum SysJobOutcome {
    AppCachePreview(AppCachePreview),
    AppCacheReport(TempCleanupReport),
    TempPreview(TempCleanupPreview),
    TempReport(TempCleanupReport),
}

/// P2-12: Single reusable background worker with generation counter + cancel flag.
pub(in crate::ui::studio) struct SysJobRunner {
    tx: Option<mpsc::Sender<(u64, SysJob)>>,
    rx: mpsc::Receiver<(u64, SysJobOutcome)>,
    latest_gen: Arc<AtomicU64>,
    cancel_flag: Arc<AtomicBool>,
    in_flight: Arc<AtomicBool>,
}

impl SysJobRunner {
    fn new() -> Self {
        let (tx, job_rx) = mpsc::channel::<(u64, SysJob)>();
        let (res_tx, rx) = mpsc::channel::<(u64, SysJobOutcome)>();
        let latest_gen = Arc::new(AtomicU64::new(0));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let in_flight = Arc::new(AtomicBool::new(false));
        let gen_bg = Arc::clone(&latest_gen);
        let cancel_bg = Arc::clone(&cancel_flag);
        let busy_bg = Arc::clone(&in_flight);
        let _ = std::thread::Builder::new()
            .name("studio-sys-runner".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                while let Ok((job_gen, job)) = job_rx.recv() {
                    if job_gen < gen_bg.load(Ordering::Acquire) || cancel_bg.load(Ordering::Acquire) {
                        busy_bg.store(false, Ordering::Release);
                        continue;
                    }
                    let outcome = match job {
                        SysJob::ScanAppCache => SysJobOutcome::AppCachePreview(scan_app_cache_preview()),
                        SysJob::CleanAppCache(filtered) => SysJobOutcome::AppCacheReport(execute_app_cache_cleanup(&filtered)),
                        SysJob::ScanTemp => SysJobOutcome::TempPreview(scan_temp_cleanup_preview()),
                        SysJob::CleanTemp(filtered) => SysJobOutcome::TempReport(execute_temp_cleanup(&filtered)),
                    };
                    if job_gen == gen_bg.load(Ordering::Acquire) && !cancel_bg.load(Ordering::Acquire) {
                        let _ = res_tx.send((job_gen, outcome));
                    }
                    if job_gen == gen_bg.load(Ordering::Acquire) {
                        busy_bg.store(false, Ordering::Release);
                    }
                }
            });
        Self { tx: Some(tx), rx, latest_gen, cancel_flag, in_flight }
    }

    fn submit(&self, job: SysJob) -> u64 {
        self.cancel_flag.store(false, Ordering::Release);
        self.in_flight.store(true, Ordering::Release);
        let gen = self.latest_gen.fetch_add(1, Ordering::AcqRel).saturating_add(1);
        if let Some(ref tx) = self.tx {
            let _ = tx.send((gen, job));
        }
        gen
    }

    fn is_idle(&self) -> bool {
        !self.in_flight.load(Ordering::Acquire)
    }

    fn cancel_current(&self) {
        self.cancel_flag.store(true, Ordering::Release);
        self.in_flight.store(false, Ordering::Release);
        self.latest_gen.fetch_add(1, Ordering::AcqRel);
    }

    fn drain_current(&self) -> Vec<SysJobOutcome> {
        let cur = self.latest_gen.load(Ordering::Acquire);
        let mut out = Vec::new();
        while let Ok((job_gen, outcome)) = self.rx.try_recv() {
            if job_gen == cur {
                out.push(outcome);
            }
        }
        out
    }
}

#[derive(Debug, Default)]
pub(in crate::ui::studio) struct SysU4State {
    pub inspected_spike: Option<u8>,
    pub cleanup_drawer_open: bool,
    pub proc_sort_col: u8,
    pub proc_sort_asc: bool,
    pub auto_expanded: bool,
    pub log_level_filter: u8,
}

pub(in crate::ui::studio) struct SystemTabState {
    pub ram_worker: Arc<RamSnapshotWorker>,
    pub ram_history: Arc<Mutex<RamHistoryRing>>,
    pub last_seq: u64,
    pub last_history_rev: u64,
    pub snapshot: Arc<SysSnapshot>,
    pub history: Vec<RamSample>,
    pub history_points: Vec<RamHistoryPoint>,
    pub runner: SysJobRunner,
    pub temp_preview: Option<TempCleanupPreview>,
    pub(self) temp_cat_counts: [usize; 3],
    pub(self) temp_cat_bytes: [u64; 3],
    pub(self) temp_active_cats: i32,
    pub(self) temp_sel_items: usize,
    pub(self) temp_sel_bytes: u64,
    pub last_temp_report: Option<TempCleanupReport>,
    pub confirm_kill_exe: Option<(String, Instant)>,
    pub flush_rx: Option<mpsc::Receiver<FlushReport>>,
    pub flush_busy: bool,
    pub flush_busy_flag: Arc<AtomicBool>,
    pub temp_busy: bool,
    pub clean_mode_app_cache: bool,
    pub app_cache_preview: Option<AppCachePreview>,
    pub(self) app_sel_count: usize,
    pub(self) app_sel_bytes: u64,
    pub last_app_cache_report: Option<TempCleanupReport>,
    pub app_cache_busy: bool,
    pub editing_field: Option<SysNumericField>,
    pub edit_buf: String,
    pub edit_replace_on_type: bool,
    pub selected_app_caches: HashSet<String>,
    pub selected_temp_cats: [bool; 3],
    pub sys_subtab: u8,
    pub u4: SysU4State,
    pub scroll: i32,
    pub max_scroll: i32,
}

impl SystemTabState {
    pub fn new(
        ram_worker: Arc<RamSnapshotWorker>,
        ram_history: Arc<Mutex<RamHistoryRing>>,
    ) -> Self {
        let snapshot = ram_worker.latest();
        let (history, history_points) = ram_history
            .lock()
            .map(|g| (g.to_vec(), g.recent_points()))
            .unwrap_or_default();
        let last_seq = snapshot.seq;
        Self {
            ram_worker,
            ram_history,
            last_seq,
            last_history_rev: 0,
            snapshot,
            history,
            history_points,
            runner: SysJobRunner::new(),
            temp_preview: None,
            temp_cat_counts: [0; 3],
            temp_cat_bytes: [0; 3],
            temp_active_cats: 0,
            temp_sel_items: 0,
            temp_sel_bytes: 0,
            last_temp_report: None,
            confirm_kill_exe: None,
            flush_rx: None,
            flush_busy: false,
            flush_busy_flag: Arc::new(AtomicBool::new(false)),
            temp_busy: false,
            clean_mode_app_cache: false,
            app_cache_preview: None,
            app_sel_count: 0,
            app_sel_bytes: 0,
            last_app_cache_report: None,
            app_cache_busy: false,
            editing_field: None,
            edit_buf: String::new(),
            edit_replace_on_type: false,
            selected_app_caches: HashSet::new(),
            selected_temp_cats: [true, true, true],
            sys_subtab: 0,
            u4: SysU4State::default(),
            scroll: 0,
            max_scroll: 0,
        }
    }

    /// Wave 10C M1: release transient buffers when Studio closes.
    pub fn clear_transient_on_close(&mut self) {
        self.ram_worker.set_startup_scan_enabled(false);
        self.snapshot = Arc::new(SysSnapshot::default());
        self.history.clear();
        self.history.shrink_to_fit();
        self.history_points.clear();
        self.history_points.shrink_to_fit();
        self.last_seq = 0;
        self.last_history_rev = 0;
        self.reset_runner_and_cleaners();
        self.confirm_kill_exe = None;
        self.flush_rx = None;
        self.flush_busy = false;
        self.flush_busy_flag.store(false, Ordering::Release);
        self.editing_field = None;
        self.edit_buf.clear();
        self.edit_replace_on_type = false;
        self.selected_app_caches.clear();
        self.selected_temp_cats = [true, true, true];
        self.sys_subtab = 0;
        self.scroll = 0;
        self.max_scroll = 0;
    }

    pub fn sync_from_worker(&mut self) -> bool {
        let snap = self.ram_worker.latest();
        let mut changed = false;
        if snap.seq != self.last_seq {
            self.last_seq = snap.seq;
            self.snapshot = snap;
            changed = true;
        }
        self.sync_history_from_worker(changed) || changed
    }

    fn sync_history_from_worker(&mut self, snap_changed: bool) -> bool {
        // P2-21 / SP-2: Single atomic load fast-path via RevisionedRamHistory; fallback to ring only on first sync.
        if let Some((rev, samples)) = self.ram_worker.history().snapshot_if_changed(self.last_history_rev) {
            self.last_history_rev = rev;
            self.history.clear();
            self.history.extend(samples.iter().map(Self::map_ram_sample));
            self.history_points = self
                .ram_worker
                .history()
                .recent_points()
                .into_iter()
                .map(|pt| RamHistoryPoint {
                    ram_pct: pt.ram_pct,
                    commit_pct: pt.commit_pct,
                    top_exe: pt.top_exe,
                    top_mb: pt.top_mb,
                })
                .collect();
            return true;
        }
        if snap_changed && self.history.is_empty() {
            if let Ok(g) = self.ram_history.lock() {
                self.history.extend(g.to_vec());
                self.history_points = g.recent_points();
            }
        }
        false
    }

    fn map_ram_sample(s: &crate::platform::sys::ram_worker::RamHistorySample) -> RamSample {
        RamSample {
            load_pct: s.load_pct,
            standby_pct: s.standby_pct,
            commit_pct: s.commit_pct,
            avail_mb: s.avail_mb,
        }
    }

    fn reset_runner_and_cleaners(&mut self) {
        self.runner.cancel_current();
        self.temp_preview = None;
        self.temp_cat_counts = [0; 3];
        self.temp_cat_bytes = [0; 3];
        self.temp_active_cats = 0;
        self.temp_sel_items = 0;
        self.temp_sel_bytes = 0;
        self.last_temp_report = None;
        self.temp_busy = false;
        self.app_cache_preview = None;
        self.app_sel_count = 0;
        self.app_sel_bytes = 0;
        self.last_app_cache_report = None;
        self.app_cache_busy = false;
    }

    pub fn set_startup_scan_enabled(&self, enabled: bool) {
        self.ram_worker.set_startup_scan_enabled(enabled);
    }

    pub fn request_refresh(&self, include_startup: bool) {
        self.ram_worker.request_refresh(include_startup);
    }

    /// Synchronous snapshot used strictly for `--dump-studio-tabs` off-screen PNG capture.
    pub fn refresh_sync_for_dump(&mut self) {
        let mut ram = read_ram_snapshot();
        let scan = scan_top_process_groups(10);
        ram.wsl_running = scan.wsl_running;
        ram.wsl_mb = scan.wsl_mb;
        let startup_entries = list_hkcu_startup_entries();
        let dump_seq = self.last_seq.saturating_add(1);
        let sample = RamSample::from_snapshot(&ram);
        self.history.clear();
        if let Ok(g) = self.ram_history.lock() {
            self.history.extend(g.to_vec());
        }
        if self.history.is_empty() && ram.total_mb > 0 {
            self.history.push(sample);
        }
        self.snapshot = Arc::new(SysSnapshot {
            seq: dump_seq,
            ram,
            top_procs: scan.groups,
            startup_entries: startup_entries.into(),
        });
    }

    fn submit_cleaner_job(
        &self,
        is_temp: bool,
        app_clean: Option<AppCachePreview>,
        temp_clean: Option<TempCleanupPreview>,
    ) -> u64 {
        let job = match (is_temp, app_clean, temp_clean) {
            (false, Some(p), _) => SysJob::CleanAppCache(p),
            (false, None, _) => SysJob::ScanAppCache,
            (true, _, Some(p)) => SysJob::CleanTemp(p),
            (true, _, None) => SysJob::ScanTemp,
        };
        self.runner.submit(job)
    }

    fn drain_async(&mut self) -> SysAsyncBatch {
        let mut out = SysAsyncBatch {
            scan_updated: self.sync_from_worker(),
            ..SysAsyncBatch::default()
        };
        if let Some(rx) = self.flush_rx.as_ref() {
            match rx.try_recv() {
                Ok(rep) => {
                    self.flush_busy = false;
                    self.flush_busy_flag.store(false, Ordering::Release);
                    self.flush_rx = None;
                    out.flush_report = Some(rep);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.flush_busy = false;
                    self.flush_busy_flag.store(false, Ordering::Release);
                    self.flush_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        for outcome in self.runner.drain_current() {
            match outcome {
                SysJobOutcome::TempPreview(prev) => {
                    self.temp_busy = false;
                    out.temp_preview = Some(prev);
                }
                SysJobOutcome::TempReport(rep) => {
                    self.temp_busy = false;
                    out.temp_report = Some(rep);
                }
                SysJobOutcome::AppCachePreview(prev) => {
                    self.app_cache_busy = false;
                    out.app_cache_preview = Some(prev);
                }
                SysJobOutcome::AppCacheReport(rep) => {
                    self.app_cache_busy = false;
                    out.app_cache_report = Some(rep);
                }
            }
        }
        if self.runner.is_idle() {
            if self.temp_busy {
                self.temp_busy = false;
                out.scan_updated = true;
            }
            if self.app_cache_busy {
                self.app_cache_busy = false;
                out.scan_updated = true;
            }
        }
        out
    }
}

#[derive(Default)]
struct SysAsyncBatch {
    pub scan_updated: bool,
    pub flush_report: Option<FlushReport>,
    pub temp_preview: Option<TempCleanupPreview>,
    pub temp_report: Option<TempCleanupReport>,
    pub app_cache_preview: Option<AppCachePreview>,
    pub app_cache_report: Option<TempCleanupReport>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::gfx::RectI;
    use crate::ui::studio::StudioWindow;

    #[test]
    fn clear_transient_on_close_resets_flush_busy_and_rx() {
        let worker = Arc::new(RamSnapshotWorker::start(60_000));
        let history = Arc::new(Mutex::new(RamHistoryRing::new()));
        let mut st = SystemTabState::new(worker, history);
        let (_tx, rx) = mpsc::channel();
        st.flush_rx = Some(rx);
        st.flush_busy = true;
        st.flush_busy_flag.store(true, Ordering::Release);

        st.clear_transient_on_close();

        assert!(!st.flush_busy);
        assert!(!st.flush_busy_flag.load(Ordering::Acquire));
        assert!(st.flush_rx.is_none());
    }

    #[test]
    fn p2_12_runner_drops_stale_generations() {
        let runner = SysJobRunner::new();
        let g1 = runner.submit(SysJob::CleanAppCache(AppCachePreview::default()));
        let g2 = runner.submit(SysJob::CleanTemp(TempCleanupPreview::default()));
        assert_eq!(g2, g1 + 1);
        runner.cancel_current();
        assert!(runner.drain_current().is_empty());
    }

    #[test]
    fn test_14p5_i9_drain_async_resyncs_busy_when_receivers_are_none() {
        let worker = Arc::new(RamSnapshotWorker::start(60_000));
        let history = Arc::new(Mutex::new(RamHistoryRing::new()));
        let mut st = SystemTabState::new(worker, history);
        st.temp_busy = true;
        st.app_cache_busy = true;

        let batch = st.drain_async();
        assert!(batch.scan_updated, "scan_updated must fire when busy transitions true -> false");
        assert!(!st.temp_busy, "temp_busy must resync from AtomicBool when rx are None");
        assert!(!st.app_cache_busy, "app_cache_busy must resync from AtomicBool when rx are None");
        let batch2 = st.drain_async();
        assert!(!batch2.scan_updated, "scan_updated should stay false when already idle");
    }

    #[test]
    fn test_intersect_rect_clamps_partial_overlap_and_rejects_outside() {
        let clip = RectI::new(10, 20, 100, 80);
        let partial = RectI::new(0, 10, 50, 40);
        assert_eq!(StudioWindow::intersect_rect(partial, clip), Some(RectI::new(10, 20, 40, 30)));
        assert!(StudioWindow::rect_in_clip(partial, clip));

        let outside = RectI::new(200, 200, 30, 30);
        assert_eq!(StudioWindow::intersect_rect(outside, clip), None);
        assert!(!StudioWindow::rect_in_clip(outside, clip));
    }

    #[test]
    fn test_layout_ram_action_buttons_wraps_on_narrow_width() {
        let ([b0, _b1, b2, b3], h_wide) =
            StudioWindow::layout_ram_action_buttons(0, 0, 600, 14, 30, 8, [100, 150, 110, 100]);
        assert_eq!(h_wide, 30);
        assert_eq!(b0.y, b3.y);
        assert!(b2.x + b2.w <= b3.x);

        let ([w0, w1, w2, w3], h_narrow) =
            StudioWindow::layout_ram_action_buttons(0, 0, 400, 14, 30, 8, [100, 150, 110, 100]);
        assert_eq!(h_narrow, 68);
        assert_eq!(w0.y, w1.y);
        assert_eq!(w2.y, w3.y);
        assert!(w2.y > w0.y);
        assert!(w0.x + w0.w <= w1.x);
    }

    #[test]
    fn test_layout_proc_row_columns_hides_mem_when_narrow_no_overlap() {
        let (wide_nw, wide_mx, wide_px, _) =
            StudioWindow::layout_proc_row_columns(0, 600, (14, 6), (90, 26), 168, 110);
        assert!(wide_mx.is_some());
        let mem_x = wide_mx.unwrap();
        assert!(14 + wide_nw <= mem_x);
        assert!(mem_x < wide_px);

        let (narrow_nw, narrow_mx, narrow_px, _) =
            StudioWindow::layout_proc_row_columns(0, 400, (14, 6), (90, 26), 168, 110);
        assert!(narrow_mx.is_none());
        assert!(14 + narrow_nw <= narrow_px);
    }

    #[test]
    fn test_filter_app_cache_preview_keeps_selected_only() {
        use crate::platform::sys::cleanup::AppCacheGroup;
        use std::path::PathBuf;
        let prev = AppCachePreview {
            groups: vec![
                AppCacheGroup {
                    app_name: "Microsoft Edge".into(),
                    root: PathBuf::from("C:\\edge"),
                    targets: vec![],
                    files: vec![],
                    dirs: vec![],
                    bytes: 1000,
                    file_count: 10,
                },
                AppCacheGroup {
                    app_name: "VS Code".into(),
                    root: PathBuf::from("C:\\code"),
                    targets: vec![],
                    files: vec![],
                    dirs: vec![],
                    bytes: 500,
                    file_count: 5,
                },
            ],
            total_bytes: 1500,
            file_count: 15,
        };
        let mut sel = HashSet::new();
        sel.insert("VS Code".to_string());
        let out = super::super::StudioWindow::filter_app_cache_preview(&prev, &sel);
        assert_eq!(out.groups.len(), 1);
        assert_eq!(out.groups[0].app_name, "VS Code");
        assert_eq!(out.total_bytes, 500);
        assert_eq!(out.file_count, 5);

        let empty = super::super::StudioWindow::filter_app_cache_preview(&prev, &HashSet::new());
        assert!(empty.groups.is_empty());
        assert_eq!(empty.total_bytes, 0);
        assert_eq!(empty.file_count, 0);
    }

    #[test]
    fn test_filter_temp_preview_by_category() {
        use std::path::PathBuf;
        let prev = TempCleanupPreview {
            total_bytes: 600,
            file_count: 2,
            dir_count: 1,
            items: vec![
                TempCleanupItem { path: PathBuf::from("a.tmp"), bytes: 100, is_dir: false },
                TempCleanupItem { path: PathBuf::from("b.dmp"), bytes: 200, is_dir: false },
                TempCleanupItem { path: PathBuf::from("scoped_dir_1"), bytes: 300, is_dir: true },
            ],
        };
        let only_dmp = super::super::StudioWindow::filter_temp_preview(&prev, [false, true, false]);
        assert_eq!(only_dmp.items.len(), 1);
        assert_eq!(only_dmp.file_count, 1);
        assert_eq!(only_dmp.dir_count, 0);
        assert_eq!(only_dmp.total_bytes, 200);

        let tmp_and_dir = super::super::StudioWindow::filter_temp_preview(&prev, [true, false, true]);
        assert_eq!(tmp_and_dir.items.len(), 2);
        assert_eq!(tmp_and_dir.file_count, 1);
        assert_eq!(tmp_and_dir.dir_count, 1);
        assert_eq!(tmp_and_dir.total_bytes, 400);
    }

    #[test]
    fn test_apply_sys_setting_cmd_clamps_all_steppers_and_toggles() {
        use controls::apply_sys_setting_cmd;
        use crate::core::settings::PetSettings;
        use serde_json::Value;

        let mut s = PetSettings::default();
        let initial_enabled = s.ram_alert_enabled;
        let (k, v) = apply_sys_setting_cmd(&mut s, &SysCmd::ToggleAlertEnabled).unwrap();
        assert_eq!(k, "ramAlertEnabled");
        assert_eq!(v, Value::from(!initial_enabled));

        apply_sys_setting_cmd(&mut s, &SysCmd::SetAlertMode("fixed"));
        assert_eq!(s.ram_alert_mode, "fixed");

        s.ram_alert_used_pct = 52;
        apply_sys_setting_cmd(&mut s, &SysCmd::StepUsedPct(-10));
        assert_eq!(s.ram_alert_used_pct, 50);
        apply_sys_setting_cmd(&mut s, &SysCmd::StepUsedPct(100));
        assert_eq!(s.ram_alert_used_pct, 95);

        s.ram_alert_standby_pct = 16;
        apply_sys_setting_cmd(&mut s, &SysCmd::StepStandbyPct(-10));
        assert_eq!(s.ram_alert_standby_pct, 15);
        apply_sys_setting_cmd(&mut s, &SysCmd::StepStandbyPct(100));
        assert_eq!(s.ram_alert_standby_pct, 80);

        s.ram_alert_avail_gb = 1.0;
        apply_sys_setting_cmd(&mut s, &SysCmd::StepAvailGb(-10));
        assert!((s.ram_alert_avail_gb - 0.5).abs() < 1e-4);
        apply_sys_setting_cmd(&mut s, &SysCmd::StepAvailGb(200));
        assert!((s.ram_alert_avail_gb - 64.0).abs() < 1e-4);

        s.ram_alert_standby_gb = 2.0;
        apply_sys_setting_cmd(&mut s, &SysCmd::StepStandbyGb(-10));
        assert!((s.ram_alert_standby_gb - 1.0).abs() < 1e-4);
        apply_sys_setting_cmd(&mut s, &SysCmd::StepStandbyGb(200));
        assert!((s.ram_alert_standby_gb - 128.0).abs() < 1e-4);

        s.ram_alert_cooldown_min = 3;
        apply_sys_setting_cmd(&mut s, &SysCmd::StepCooldownMin(-10));
        assert_eq!(s.ram_alert_cooldown_min, 1);
        apply_sys_setting_cmd(&mut s, &SysCmd::StepCooldownMin(300));
        assert_eq!(s.ram_alert_cooldown_min, 120);

        s.ram_alert_commit_pct = 62;
        apply_sys_setting_cmd(&mut s, &SysCmd::StepCommitPct(-10));
        assert_eq!(s.ram_alert_commit_pct, 60);
        apply_sys_setting_cmd(&mut s, &SysCmd::StepCommitPct(100));
        assert_eq!(s.ram_alert_commit_pct, 98);

        let (wk, wv) = apply_sys_setting_cmd(&mut s, &SysCmd::ToggleWhitelistApp("Code.exe".into())).unwrap();
        assert_eq!(wk, "ramWhitelistApps");
        assert_eq!(s.ram_whitelist_apps, vec!["code.exe".to_string()]);
        assert_eq!(wv, Value::Array(vec![Value::String("code.exe".into())]));
        apply_sys_setting_cmd(&mut s, &SysCmd::ToggleWhitelistApp("CODE.EXE".into()));
        assert!(s.ram_whitelist_apps.is_empty());
    }

    #[test]
    fn test_is_confirm_kill_match_requires_exact_exe_and_deadline() {
        assert!(StudioWindow::is_confirm_kill_match(Some("Code.exe"), "code.exe", 0, 8));
        assert!(StudioWindow::is_confirm_kill_match(Some("Code.exe"), "Code.exe", 7, 8));
        assert!(!StudioWindow::is_confirm_kill_match(Some("Code.exe"), "chrome.exe", 1, 8));
        assert!(!StudioWindow::is_confirm_kill_match(Some("Code.exe"), "Code.exe", 8, 8));
        assert!(!StudioWindow::is_confirm_kill_match(None, "Code.exe", 0, 8));
    }

    #[test]
    fn test_apply_numeric_input_parses_and_clamps_all_fields() {
        use controls::apply_numeric_input;
        use crate::core::settings::PetSettings;

        let mut s = PetSettings::default();
        assert_eq!(apply_numeric_input(&mut s, SysNumericField::UsedPct, ""), None);
        assert_eq!(apply_numeric_input(&mut s, SysNumericField::UsedPct, "abc"), None);

        apply_numeric_input(&mut s, SysNumericField::UsedPct, "82");
        assert_eq!(s.ram_alert_used_pct, 82);
        apply_numeric_input(&mut s, SysNumericField::UsedPct, "120");
        assert_eq!(s.ram_alert_used_pct, 95);
        apply_numeric_input(&mut s, SysNumericField::UsedPct, "10");
        assert_eq!(s.ram_alert_used_pct, 50);

        apply_numeric_input(&mut s, SysNumericField::StandbyPct, "42");
        assert_eq!(s.ram_alert_standby_pct, 42);
        apply_numeric_input(&mut s, SysNumericField::StandbyPct, "5");
        assert_eq!(s.ram_alert_standby_pct, 15);

        apply_numeric_input(&mut s, SysNumericField::AvailGb, "2.3");
        assert!((s.ram_alert_avail_gb - 2.5).abs() < 1e-4);
        apply_numeric_input(&mut s, SysNumericField::AvailGb, "99");
        assert!((s.ram_alert_avail_gb - 64.0).abs() < 1e-4);

        apply_numeric_input(&mut s, SysNumericField::StandbyGb, "6");
        assert!((s.ram_alert_standby_gb - 6.0).abs() < 1e-4);

        apply_numeric_input(&mut s, SysNumericField::CommitPct, "85");
        assert_eq!(s.ram_alert_commit_pct, 85);

        apply_numeric_input(&mut s, SysNumericField::CooldownMin, "30");
        assert_eq!(s.ram_alert_cooldown_min, 30);
        apply_numeric_input(&mut s, SysNumericField::CooldownMin, "0");
        assert_eq!(s.ram_alert_cooldown_min, 1);
    }
}