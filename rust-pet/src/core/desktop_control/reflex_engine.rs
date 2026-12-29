//! Local Reflex Engine (< 50ms, 30-120 FPS) with strict 14D Safety Gate (Sub-Plan 14C).
//!
//! Runs on 1 dedicated thread (`arkpet-reflex`, max 1 active session system-wide),
//! driven by injectable `ReflexClock`, `ReflexFrameSource`, and `ReflexActuator` traits
//! so unit tests run 100% deterministically with zero `Instant::now` / `thread::sleep`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::reflex_policy::{evaluate_tick_gate, ReflexSessionBudget, StopReason};
use crate::platform::desktop_ctl::capture::capture_rect_bgra_gdi;
use crate::platform::desktop_ctl::dxgi_capture::{clamp_roi_to_monitor, try_capture_dxgi_bgra};
use crate::platform::desktop_ctl::input::click_at;
use crate::platform::desktop_ctl::killswitch::{KillSwitch, KillSwitchConfig};
use crate::platform::desktop_ctl::reflex_vision::{
    diff_region, find_color_blobs, match_template_sad, ColorBlobSpec, VisionScratch,
};
use crate::platform::desktop_ctl::{CaptureRect, MonitorInfo, MouseBtn};

/// Injectable monotonic clock (0 `Instant::now` / 0 `sleep` in `#[cfg(test)]`).
pub trait ReflexClock: Send {
    fn now_ms(&self) -> u64;
    fn sleep_ms(&mut self, ms: u64);
}

/// Injectable ROI frame + foreground window source.
/// Captured ROI frame payload with its actual screen origin `(origin_x, origin_y)`.
pub struct RoiFrame {
    pub bgra: Vec<u8>,
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: u32,
    pub height: u32,
    pub unchanged: bool,
}

pub trait ReflexFrameSource: Send {
    /// Returns `Ok(Some(RoiFrame))` or `Ok(None)` on timeout.
    fn grab_roi(&mut self, roi: CaptureRect) -> Result<Option<RoiFrame>, String>;
    fn foreground_hwnd(&mut self) -> Option<isize>;
}

/// Injectable input actuator.
pub trait ReflexActuator: Send {
    fn click_abs(&mut self, x: i32, y: i32) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub enum ReflexRule {
    ColorBlob(ColorBlobSpec),
    DiffTrigger { threshold: u8, min_changed_pct: f64 },
    TemplateMatch { tpl_bgra: Vec<u8>, tw: u32, th: u32, max_sad: u64 },
}

#[derive(Debug, Clone)]
pub struct ReflexSessionConfig {
    pub session_id: String,
    pub budget: ReflexSessionBudget,
    pub rule: ReflexRule,
    pub dry_run: bool,
    pub tick_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ReflexSessionStatus {
    pub session_id: String,
    pub running: bool,
    pub dry_run: bool,
    pub stop_reason: Option<String>,
    pub frames_processed: u64,
    pub hits_detected: u64,
    pub actions_sent: u32,
    pub p50_loop_ms: f64,
    pub p95_loop_ms: f64,
    pub elapsed_ms: u64,
    pub last_hits: Vec<(i32, i32)>,
}

impl ReflexSessionStatus {
    pub fn to_json(&self) -> Value {
        json!({
            "sessionId": self.session_id,
            "state": if self.running { "running" } else { "stopped" },
            "dryRun": self.dry_run,
            "stopReason": self.stop_reason,
            "framesProcessed": self.frames_processed,
            "hitsDetected": self.hits_detected,
            "actionsSent": self.actions_sent,
            "p50LoopMs": (self.p50_loop_ms * 100.0).round() / 100.0,
            "p95LoopMs": (self.p95_loop_ms * 100.0).round() / 100.0,
            "elapsedMs": self.elapsed_ms,
            "lastHits": self.last_hits.iter().map(|(x, y)| json!({"x": x, "y": y})).collect::<Vec<_>>(),
        })
    }
}

fn percentiles_p50_p95(samples: &[u64], scratch: &mut Vec<u64>) -> (f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    scratch.clear();
    scratch.extend_from_slice(samples);
    scratch.sort_unstable();
    let last = scratch.len().saturating_sub(1);
    let p50 = scratch[(last * 50) / 100] as f64;
    let p95 = scratch[(last * 95) / 100] as f64;
    (p50, p95)
}

/// Core local reflex loop shared by live OS runner and deterministic unit tests.
pub fn run_reflex_loop(
    cfg: &ReflexSessionConfig,
    ks: &KillSwitch,
    manual_stop: &AtomicBool,
    status_slot: &Mutex<ReflexSessionStatus>,
    clock: &mut dyn ReflexClock,
    frames: &mut dyn ReflexFrameSource,
    actuator: &mut dyn ReflexActuator,
) -> StopReason {
    let start_ms = clock.now_ms();
    let tick_ms = cfg.tick_ms.clamp(4, 50);
    let mut scratch = VisionScratch::default();
    let mut prev_bgra: Option<Vec<u8>> = None;
    let mut last_action_ms: Option<u64> = None;
    let mut loop_samples: Vec<u64> = Vec::with_capacity(256);
    let mut sort_scratch: Vec<u64> = Vec::with_capacity(256);
    let mut frames_processed = 0u64;
    let mut hits_detected = 0u64;
    let mut actions_sent = 0u32;
    let mut last_hits: Vec<(i32, i32)> = Vec::new();

    let stop_reason = loop {
        let t0 = clock.now_ms();
        let elapsed = t0.saturating_sub(start_ms);
        if let Some(reason) = evaluate_tick_gate(
            &cfg.budget,
            ks.is_tripped(),
            manual_stop.load(Ordering::Acquire),
            frames.foreground_hwnd(),
            elapsed,
            actions_sent,
        ) {
            break reason;
        }

        let grab = match frames.grab_roi(cfg.budget.roi) {
            Ok(v) => v,
            Err(err) => break StopReason::CaptureError(err),
        };
        if let Some(frame) = grab {
            let (bgra, origin_x, origin_y, w, h, unchanged) =
                (frame.bgra, frame.origin_x, frame.origin_y, frame.width, frame.height, frame.unchanged);
            frames_processed = frames_processed.saturating_add(1);
            if !unchanged {
                let target_rel = match &cfg.rule {
                    ReflexRule::ColorBlob(spec) => find_color_blobs(&bgra, w, h, spec, &mut scratch)
                        .first()
                        .map(|b| (b.cx, b.cy)),
                    ReflexRule::DiffTrigger { threshold, min_changed_pct } => {
                        let hit = prev_bgra.as_deref().and_then(|p| {
                            let d = diff_region(p, &bgra, w, h, *threshold);
                            (d.changed_pct >= *min_changed_pct && d.bbox.is_some()).then_some((d.cx, d.cy))
                        });
                        prev_bgra = Some(bgra);
                        hit
                    }
                    ReflexRule::TemplateMatch { tpl_bgra, tw, th, max_sad } => {
                        match_template_sad(&bgra, w, h, tpl_bgra, *tw, *th, *max_sad).map(|m| (m.cx, m.cy))
                    }
                };

                if let Some((rx, ry)) = target_rel {
                    hits_detected = hits_detected.saturating_add(1);
                    let raw_x = origin_x.saturating_add(rx);
                    let raw_y = origin_y.saturating_add(ry);
                    let (abs_x, abs_y) = cfg.budget.clamp_point_in_roi(raw_x, raw_y);
                    last_hits.push((abs_x, abs_y));
                    if last_hits.len() > 8 {
                        last_hits.remove(0);
                    }
                    let now_act = clock.now_ms();
                    let rate_ok = last_action_ms
                        .is_none_or(|prev| now_act.saturating_sub(prev) >= cfg.budget.min_action_interval_ms);
                    if rate_ok && actions_sent < cfg.budget.max_total_actions {
                        if ks.is_tripped() {
                            break StopReason::KillSwitch;
                        }
                        if manual_stop.load(Ordering::Acquire) {
                            break StopReason::ManualStop;
                        }
                        let act_ok = if cfg.dry_run {
                            true
                        } else {
                            actuator.click_abs(abs_x, abs_y).is_ok()
                        };
                        if act_ok {
                            actions_sent = actions_sent.saturating_add(1);
                            last_action_ms = Some(now_act);
                        }
                    }
                }
            }
        }

        let dt = clock.now_ms().saturating_sub(t0);
        if loop_samples.len() >= 256 {
            loop_samples.remove(0);
        }
        loop_samples.push(dt);
        if let Ok(mut st) = status_slot.lock() {
            let (p50, p95) = percentiles_p50_p95(&loop_samples, &mut sort_scratch);
            st.frames_processed = frames_processed;
            st.hits_detected = hits_detected;
            st.actions_sent = actions_sent;
            st.p50_loop_ms = p50;
            st.p95_loop_ms = p95;
            st.elapsed_ms = clock.now_ms().saturating_sub(start_ms);
            st.last_hits = last_hits.clone();
        }
        if dt < tick_ms {
            clock.sleep_ms(tick_ms - dt);
        }
    };

    ks.release_held_inputs();
    if let Ok(mut st) = status_slot.lock() {
        let (p50, p95) = percentiles_p50_p95(&loop_samples, &mut sort_scratch);
        st.running = false;
        st.stop_reason = Some(stop_reason.as_str().to_string());
        st.frames_processed = frames_processed;
        st.hits_detected = hits_detected;
        st.actions_sent = actions_sent;
        st.p50_loop_ms = p50;
        st.p95_loop_ms = p95;
        st.elapsed_ms = clock.now_ms().saturating_sub(start_ms);
        st.last_hits = last_hits;
    }
    stop_reason
}

struct OsClock(Instant);
impl ReflexClock for OsClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
    fn sleep_ms(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

struct OsFrameSource {
    monitor: MonitorInfo,
}
impl OsFrameSource {
    fn new(monitor: MonitorInfo) -> Self {
        Self { monitor }
    }
}
impl ReflexFrameSource for OsFrameSource {
    fn grab_roi(&mut self, roi: CaptureRect) -> Result<Option<RoiFrame>, String> {
        let Some(abs) = clamp_roi_to_monitor(roi, self.monitor.bounds) else {
            return Err("ROI_OUTSIDE_MONITOR: requested ROI does not intersect selected monitor".into());
        };
        let rel = CaptureRect::new(
            abs.x.saturating_sub(self.monitor.bounds.x),
            abs.y.saturating_sub(self.monitor.bounds.y),
            abs.width,
            abs.height,
        );
        if let Some(frame) = try_capture_dxgi_bgra(&self.monitor, rel, 8) {
            return Ok(Some(RoiFrame {
                bgra: frame.bgra,
                origin_x: abs.x,
                origin_y: abs.y,
                width: abs.width,
                height: abs.height,
                unchanged: frame.unchanged,
            }));
        }
        capture_rect_bgra_gdi(abs)
            .map(|b| {
                Some(RoiFrame {
                    bgra: b,
                    origin_x: abs.x,
                    origin_y: abs.y,
                    width: abs.width,
                    height: abs.height,
                    unchanged: false,
                })
            })
            .map_err(|e| e.to_string())
    }
    fn foreground_hwnd(&mut self) -> Option<isize> {
        crate::platform::desktop_ctl::windows::active_window_info().map(|w| w.hwnd)
    }
}

struct OsActuator;
impl ReflexActuator for OsActuator {
    fn click_abs(&mut self, x: i32, y: i32) -> Result<(), String> {
        click_at(x, y, MouseBtn::Left, 1).map_err(|e| e.to_string())
    }
}

struct ActiveReflex {
    session_id: String,
    manual_stop: Arc<AtomicBool>,
    status: Arc<Mutex<ReflexSessionStatus>>,
    thread: Option<JoinHandle<()>>,
}

static ACTIVE_REFLEX: OnceLock<Mutex<Option<ActiveReflex>>> = OnceLock::new();

fn manager() -> &'static Mutex<Option<ActiveReflex>> {
    ACTIVE_REFLEX.get_or_init(|| Mutex::new(None))
}

/// Starts the single system-wide `arkpet-reflex` thread armed with 14D `KillSwitch`.
pub fn start_live_reflex_session(cfg: ReflexSessionConfig, monitor: MonitorInfo) -> Result<ReflexSessionStatus, String> {
    let mut guard = manager().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ref mut prev) = *guard {
        let still_running = prev.status.lock().map(|s| s.running).unwrap_or(false);
        if still_running {
            return Err("REFLEX_ALREADY_RUNNING: stop the active reflex session first".into());
        }
        if let Some(h) = prev.thread.take() {
            let _ = h.join();
        }
    }
    let init_status = ReflexSessionStatus {
        session_id: cfg.session_id.clone(),
        running: true,
        dry_run: cfg.dry_run,
        ..Default::default()
    };
    let status = Arc::new(Mutex::new(init_status.clone()));
    let manual_stop = Arc::new(AtomicBool::new(false));
    let st_t = Arc::clone(&status);
    let stop_t = Arc::clone(&manual_stop);
    let sid = cfg.session_id.clone();

    let handle = std::thread::Builder::new()
        .name("arkpet-reflex".into())
        .spawn(move || {
            let ks = KillSwitch::arm_with_hook(KillSwitchConfig::default());
            let mut clock = OsClock(Instant::now());
            let mut frames = OsFrameSource::new(monitor);
            let mut actuator = OsActuator;
            let _ = run_reflex_loop(&cfg, &ks, &stop_t, &st_t, &mut clock, &mut frames, &mut actuator);
        })
        .map_err(|e| format!("failed to spawn arkpet-reflex thread: {e}"))?;

    *guard = Some(ActiveReflex {
        session_id: sid,
        manual_stop,
        status,
        thread: Some(handle),
    });
    Ok(init_status)
}

/// Returns current or last reflex session telemetry snapshot without blocking the hot loop.
pub fn reflex_session_status(session_id: Option<&str>) -> Option<ReflexSessionStatus> {
    let guard = manager().lock().unwrap_or_else(|e| e.into_inner());
    let active = guard.as_ref()?;
    if let Some(want) = session_id {
        if active.session_id != want {
            return None;
        }
    }
    active.status.lock().ok().map(|s| s.clone())
}

/// Immediately stops any active reflex session (equivalent to pressing ESC).
pub fn stop_live_reflex_session(session_id: Option<&str>) -> Option<ReflexSessionStatus> {
    let (handle, status_arc) = {
        let mut guard = manager().lock().unwrap_or_else(|e| e.into_inner());
        let active = guard.as_mut()?;
        if let Some(want) = session_id {
            if active.session_id != want {
                return None;
            }
        }
        active.manual_stop.store(true, Ordering::Release);
        (active.thread.take(), Arc::clone(&active.status))
    };
    if let Some(h) = handle {
        let _ = h.join();
    }
    status_arc.lock().ok().map(|s| s.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeClock {
        now: u64,
    }
    impl ReflexClock for FakeClock {
        fn now_ms(&self) -> u64 { self.now }
        fn sleep_ms(&mut self, ms: u64) { self.now = self.now.saturating_add(ms); }
    }

    struct FakeFrames {
        frame: Vec<u8>,
        w: u32,
        h: u32,
        fg_hwnd: Option<isize>,
        lose_focus_after: Option<u32>,
        calls: u32,
    }
    impl ReflexFrameSource for FakeFrames {
        fn grab_roi(&mut self, roi: CaptureRect) -> Result<Option<RoiFrame>, String> {
            self.calls += 1;
            Ok(Some(RoiFrame {
                bgra: self.frame.clone(),
                origin_x: roi.x,
                origin_y: roi.y,
                width: self.w,
                height: self.h,
                unchanged: false,
            }))
        }
        fn foreground_hwnd(&mut self) -> Option<isize> {
            if let Some(n) = self.lose_focus_after {
                if self.calls >= n {
                    return Some(9999);
                }
            }
            self.fg_hwnd
        }
    }

    struct FakeActuator {
        clicks: Vec<(i32, i32)>,
    }
    impl ReflexActuator for FakeActuator {
        fn click_abs(&mut self, x: i32, y: i32) -> Result<(), String> {
            self.clicks.push((x, y));
            Ok(())
        }
    }

    fn make_red_frame(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 20..40 {
            for x in 30..50 {
                let o = ((y * w + x) * 4) as usize;
                buf[o] = 20;
                buf[o + 1] = 20;
                buf[o + 2] = 250;
                buf[o + 3] = 255;
            }
        }
        buf
    }

    #[test]
    fn test_14c_reflex_runner_killswitch_focus_lost_rate_limit_and_roi_clamp() {
        let roi = CaptureRect::new(100, 200, 80, 60);
        let budget = ReflexSessionBudget::clamped(55, roi, Some(roi), Some(5_000), Some(10), Some(3)).expect("budget");
        let cfg = ReflexSessionConfig {
            session_id: "rx1".into(),
            budget: budget.clone(),
            rule: ReflexRule::ColorBlob(ColorBlobSpec {
                target_rgb: [250, 20, 20],
                tolerance: 10,
                stride: 2,
                min_area_px: 32,
                max_area_px: 5_000,
                sort_by_area: false,
            }),
            dry_run: true,
            tick_ms: 10,
        };

        // 1) Action budget exceeded + dry_run sends 0 real clicks + all recorded hits strictly in ROI
        let ks = KillSwitch::new_headless();
        let stop = AtomicBool::new(false);
        let st = Mutex::new(ReflexSessionStatus { session_id: "rx1".into(), running: true, dry_run: true, ..Default::default() });
        let mut clk = FakeClock { now: 0 };
        let mut src = FakeFrames { frame: make_red_frame(80, 60), w: 80, h: 60, fg_hwnd: Some(55), lose_focus_after: None, calls: 0 };
        let mut act = FakeActuator { clicks: Vec::new() };
        let reason = run_reflex_loop(&cfg, &ks, &stop, &st, &mut clk, &mut src, &mut act);
        assert_eq!(reason, StopReason::ActionBudgetExceeded);
        assert!(act.clicks.is_empty(), "dry_run must never call actuator");
        let snap = st.lock().unwrap();
        assert_eq!(snap.actions_sent, 3);
        assert!(clk.now >= 200, "10 actions/sec rate limit requires >= 200ms for 3 actions");
        for &(x, y) in &snap.last_hits {
            assert!(x >= roi.x && x < roi.x + roi.width as i32);
            assert!(y >= roi.y && y < roi.y + roi.height as i32);
        }

        drop(snap);

        // 2) Instant stop on KillSwitch
        ks.trip();
        let reason_ks = run_reflex_loop(&cfg, &ks, &stop, &st, &mut clk, &mut src, &mut act);
        assert_eq!(reason_ks, StopReason::KillSwitch);

        // 3) Instant stop on FocusLost
        let ks2 = KillSwitch::new_headless();
        let mut src2 = FakeFrames { frame: make_red_frame(80, 60), w: 80, h: 60, fg_hwnd: Some(55), lose_focus_after: Some(1), calls: 0 };
        let reason_fl = run_reflex_loop(&cfg, &ks2, &stop, &st, &mut clk, &mut src2, &mut act);
        assert_eq!(reason_fl, StopReason::FocusLost);
    }

    #[test]
    fn test_14p5_b4_i5_negative_origin_failed_click_and_manual_stop() {
        struct FailActuator;
        impl ReflexActuator for FailActuator {
            fn click_abs(&mut self, _x: i32, _y: i32) -> Result<(), String> {
                Err("sendinput failed".into())
            }
        }
        let roi = CaptureRect::new(-1200, 100, 80, 60);
        let budget = ReflexSessionBudget::clamped(55, roi, Some(roi), Some(500), Some(10), Some(3)).expect("budget");
        let cfg = ReflexSessionConfig {
            session_id: "rx2".into(),
            budget,
            rule: ReflexRule::ColorBlob(ColorBlobSpec {
                target_rgb: [250, 20, 20],
                tolerance: 10,
                stride: 2,
                min_area_px: 32,
                max_area_px: 5_000,
                sort_by_area: false,
            }),
            dry_run: false,
            tick_ms: 10,
        };
        // I5: Failed click_abs must NOT increment actions_sent; runs until DurationExceeded.
        let ks = KillSwitch::new_headless();
        let stop = AtomicBool::new(false);
        let st = Mutex::new(ReflexSessionStatus::default());
        let mut clk = FakeClock { now: 0 };
        let mut src = FakeFrames { frame: make_red_frame(80, 60), w: 80, h: 60, fg_hwnd: Some(55), lose_focus_after: None, calls: 0 };
        let mut fail_act = FailActuator;
        let reason = run_reflex_loop(&cfg, &ks, &stop, &st, &mut clk, &mut src, &mut fail_act);
        assert_eq!(reason, StopReason::DurationExceeded);
        let snap = st.lock().unwrap();
        assert_eq!(snap.actions_sent, 0, "failed click_abs must not increment actions_sent");
        assert!(!snap.last_hits.is_empty());
        assert!(snap.last_hits[0].0 < 0, "negative monitor origin must be preserved: {:?}", snap.last_hits[0]);
        drop(snap);

        // I5: manual_stop returns StopReason::ManualStop (distinct from KillSwitch).
        stop.store(true, Ordering::Release);
        let reason_m = run_reflex_loop(&cfg, &ks, &stop, &st, &mut clk, &mut src, &mut fail_act);
        assert_eq!(reason_m, StopReason::ManualStop);
    }
}
