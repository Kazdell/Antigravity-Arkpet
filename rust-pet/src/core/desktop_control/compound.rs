//! Compound Action-Wait-Verify & UIA-First primitives (Sub-Plan 14B).
//!
//! Combines action execution + state-change waiting + compact verification into 1 MCP round-trip:
//! - `wait_for_pixel_change`: DXGI dirty_rects + ROI BGRA polling (zero image encoding in loop).
//! - `wait_for_ui_element`: selective UIA polling (50ms) returning physical center `{ x, y, rect, name }`.
//! - `click_and_verify`: DesktopGate + window ownership -> pre-snapshot -> execute -> wait -> compact verify.

use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};

use super::{ControlError, DesktopAction, DesktopController, SceneEnvelope, SessionState};
use crate::platform::desktop_ctl::capture::capture_rect_bgra_gdi;
use crate::platform::desktop_ctl::dxgi_capture::{
    clamp_roi_to_monitor, try_capture_dxgi_bgra, UIPI_USER_MODE_NOTE,
};
use crate::platform::desktop_ctl::uia::{inspect_window_ui_fast, UiElementMatch, UiaFastFilter};
use crate::platform::desktop_ctl::wic_jpeg::{clamp_jpeg_quality, encode_bgra_jpeg, DEFAULT_JPEG_QUALITY};
use crate::platform::desktop_ctl::{CaptureRect, MonitorInfo};

pub const MAX_WAIT_TIMEOUT_MS: u64 = 10_000;
pub const MIN_POLL_MS: u64 = 16;
pub const DEFAULT_PIXEL_POLL_MS: u64 = 25;
pub const DEFAULT_UIA_POLL_MS: u64 = 50;
pub const DEFAULT_CHANNEL_THRESHOLD: u8 = 12;

/// Pure hook signature for emergency stop (wired to `KillSwitch::is_tripped()` in 14D).
pub type KillSwitchHook<'a> = &'a (dyn Fn() -> bool + Sync);

/// Clamps `timeout_ms` to `min(timeout_ms, MAX_WAIT_TIMEOUT_MS, remaining_deadline_ms)` and `poll_ms >= 16`.
pub fn clamp_wait_params(timeout_ms: u64, poll_ms: u64, remaining_deadline_ms: Option<u64>) -> (u64, u64) {
    let mut eff_timeout = timeout_ms.min(MAX_WAIT_TIMEOUT_MS);
    if let Some(rem) = remaining_deadline_ms {
        eff_timeout = eff_timeout.min(rem);
    }
    let eff_poll = poll_ms.max(MIN_POLL_MS);
    (eff_timeout, eff_poll)
}

/// Computes percentage (0.0..=100.0) of BGRA pixels whose B/G/R channels differ by > `channel_threshold`.
pub fn bgra_diff_pct(before: &[u8], after: &[u8], channel_threshold: u8) -> f64 {
    let px_count = before.len().min(after.len()) / 4;
    if px_count == 0 {
        return 0.0;
    }
    let mut changed = 0usize;
    for i in 0..px_count {
        let off = i * 4;
        let db = before[off].abs_diff(after[off]);
        let dg = before[off + 1].abs_diff(after[off + 1]);
        let dr = before[off + 2].abs_diff(after[off + 2]);
        if db > channel_threshold || dg > channel_threshold || dr > channel_threshold {
            changed += 1;
        }
    }
    (changed as f64) * 100.0 / (px_count as f64)
}

/// True if any DXGI dirty rectangle intersects `rel_roi` (both in monitor-local coordinates).
pub fn dirty_rects_intersect_roi(dirty_rects: &[CaptureRect], rel_roi: CaptureRect) -> bool {
    let rx2 = rel_roi.x.saturating_add(rel_roi.width as i32);
    let ry2 = rel_roi.y.saturating_add(rel_roi.height as i32);
    dirty_rects.iter().any(|d| {
        let dx2 = d.x.saturating_add(d.width as i32);
        let dy2 = d.y.saturating_add(d.height as i32);
        d.x < rx2 && dx2 > rel_roi.x && d.y < ry2 && dy2 > rel_roi.y
    })
}

#[derive(Debug, Clone, Default)]
pub struct UiSelector {
    pub name: Option<String>,
    pub automation_id: Option<String>,
    pub control_type: Option<String>,
    pub max_depth: Option<usize>,
}

impl UiSelector {
    pub fn to_fast_filter(&self) -> UiaFastFilter {
        UiaFastFilter {
            control_type: self.control_type.clone(),
            name_contains: self.name.clone(),
            automation_id: self.automation_id.clone(),
            max_depth: self.max_depth.unwrap_or(8),
            only_enabled: true,
            max_items: 32,
        }
    }
}

#[derive(Debug, Clone)]
pub enum WaitSpec {
    PixelChange {
        roi: CaptureRect,
        min_changed_pct: f64,
        timeout_ms: u64,
        poll_ms: u64,
    },
    UiElement {
        hwnd: isize,
        selector: UiSelector,
        timeout_ms: u64,
    },
}

#[derive(Debug, Clone)]
pub struct VerifySpec {
    pub include_image: bool,
    pub jpeg_quality: u8,
    pub roi: Option<CaptureRect>,
}

impl Default for VerifySpec {
    fn default() -> Self {
        Self {
            include_image: false,
            jpeg_quality: DEFAULT_JPEG_QUALITY,
            roi: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PixelWaitResult {
    pub changed: bool,
    pub changed_pct: f64,
    pub elapsed_ms: u64,
    pub aborted_reason: Option<String>,
    pub last_bgra: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone)]
pub struct UiWaitResult {
    pub found: bool,
    pub element: Option<UiElementMatch>,
    pub elapsed_ms: u64,
    pub aborted_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CompoundVerifyResult {
    pub ok: bool,
    pub changed: bool,
    pub elapsed_ms: u64,
    pub receipt_seq: Option<u64>,
    pub ui_delta: Option<Value>,
    pub snapshot_jpeg_base64: Option<String>,
    pub uipi_note: &'static str,
    pub error: Option<String>,
}

/// Validates DesktopGate state, scene envelope, window ownership, cancel flag, and kill-switch.
pub fn check_compound_gate(
    ctrl: &DesktopController,
    env: &SceneEnvelope,
    kill_switch: Option<KillSwitchHook<'_>>,
) -> Result<(), ControlError> {
    if kill_switch.is_some_and(|ks| ks()) || ctrl.is_cancelled() {
        return Err(ControlError::Cancelled);
    }
    let st = ctrl.status();
    if !st.remote_enabled {
        return Err(ControlError::RemoteDisabled);
    }
    if st.state != SessionState::Running {
        return Err(ControlError::BadState(st.state));
    }
    if st.session_id != env.session_id
        || st.generation_id != env.generation_id
        || st.scene_revision != env.scene_revision
    {
        return Err(ControlError::StaleScene("compound action envelope is stale".into()));
    }
    if env.observation_id.is_none() || env.observation_id != st.observation_id {
        return Err(ControlError::StaleScene("observationId missing or not the latest".into()));
    }
    if let (Some(want), Some(have)) = (ctrl.expected_hwnd(), env.expected_hwnd) {
        if want != have {
            return Err(ControlError::StaleScene(format!("window changed: expected {want}, actual {have}")));
        }
    }
    Ok(())
}

fn check_tick_abort(ctrl: &DesktopController, kill_switch: Option<KillSwitchHook<'_>>) -> Option<String> {
    if kill_switch.is_some_and(|ks| ks()) {
        return Some("kill_switch_tripped".into());
    }
    if ctrl.is_cancelled() {
        return Some("cancelled".into());
    }
    let st = ctrl.status();
    if !st.remote_enabled {
        return Some("remote_disabled".into());
    }
    if st.state != SessionState::Running {
        return Some(format!("session_not_running:{:?}", st.state));
    }
    None
}

fn grab_roi_bgra(monitor: &MonitorInfo, abs_roi: CaptureRect, rel_roi: CaptureRect, wait_ms: u32) -> Option<(Vec<u8>, Vec<CaptureRect>)> {
    if let Some(frame) = try_capture_dxgi_bgra(monitor, rel_roi, wait_ms) {
        return Some((frame.bgra, frame.dirty_rects));
    }
    capture_rect_bgra_gdi(abs_roi).ok().map(|b| (b, Vec::new()))
}

/// Polls ROI pixels via DXGI dirty_rects + BGRA (zero encoding in loop) until change >= `min_changed_pct`.
#[allow(clippy::too_many_arguments)]
pub fn wait_for_pixel_change(
    ctrl: &DesktopController,
    monitor: &MonitorInfo,
    roi: CaptureRect,
    min_changed_pct: f64,
    timeout_ms: u64,
    poll_ms: u64,
    remaining_deadline_ms: Option<u64>,
    kill_switch: Option<KillSwitchHook<'_>>,
) -> PixelWaitResult {
    let (eff_timeout, eff_poll) = clamp_wait_params(timeout_ms, poll_ms, remaining_deadline_ms);
    let abs_roi = clamp_roi_to_monitor(roi, monitor.bounds).unwrap_or(monitor.bounds);
    let rel_roi = CaptureRect::new(
        abs_roi.x.saturating_sub(monitor.bounds.x),
        abs_roi.y.saturating_sub(monitor.bounds.y),
        abs_roi.width,
        abs_roi.height,
    );
    let started = Instant::now();
    let baseline = grab_roi_bgra(monitor, abs_roi, rel_roi, 0).map(|(b, _)| b);
    let threshold_pct = min_changed_pct.clamp(0.01, 100.0);

    loop {
        if let Some(reason) = check_tick_abort(ctrl, kill_switch) {
            return PixelWaitResult {
                changed: false,
                changed_pct: 0.0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                aborted_reason: Some(reason),
                last_bgra: baseline,
                width: abs_roi.width,
                height: abs_roi.height,
            };
        }
        let elapsed = started.elapsed().as_millis() as u64;
        if elapsed >= eff_timeout {
            return PixelWaitResult {
                changed: false,
                changed_pct: 0.0,
                elapsed_ms: elapsed,
                aborted_reason: None,
                last_bgra: baseline,
                width: abs_roi.width,
                height: abs_roi.height,
            };
        }
        let step_ms = eff_poll.min(eff_timeout.saturating_sub(elapsed));
        if let Some((cur, dirty)) = grab_roi_bgra(monitor, abs_roi, rel_roi, step_ms.min(u32::MAX as u64) as u32) {
            let pct = baseline
                .as_deref()
                .map(|b| bgra_diff_pct(b, &cur, DEFAULT_CHANNEL_THRESHOLD))
                .unwrap_or(0.0);
            if pct >= threshold_pct || dirty_rects_intersect_roi(&dirty, rel_roi) {
                return PixelWaitResult {
                    changed: true,
                    changed_pct: pct,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    aborted_reason: None,
                    last_bgra: Some(cur),
                    width: abs_roi.width,
                    height: abs_roi.height,
                };
            }
        }
        std::thread::sleep(Duration::from_millis(step_ms));
    }
}

/// Preflight check: returns true iff `hwnd` is a live Win32 window handle (`IsWindow(hwnd) != 0`).
pub fn is_valid_window_hwnd(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd as windows_sys::Win32::Foundation::HWND) != 0 }
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Polls UIA selectively (every 50ms) until a matching enabled control appears, returning center coords.
pub fn wait_for_ui_element(
    ctrl: &DesktopController,
    hwnd: isize,
    monitor_bounds: CaptureRect,
    selector: &UiSelector,
    timeout_ms: u64,
    remaining_deadline_ms: Option<u64>,
    kill_switch: Option<KillSwitchHook<'_>>,
) -> UiWaitResult {
    let started = Instant::now();
    // Sprint 3.2: Fail-fast before entering COM UIA poll loop when target window is missing/destroyed.
    if !is_valid_window_hwnd(hwnd) {
        return UiWaitResult {
            found: false,
            element: None,
            elapsed_ms: started.elapsed().as_millis() as u64,
            aborted_reason: Some("target_missing".to_string()),
        };
    }
    let (eff_timeout, eff_poll) = clamp_wait_params(timeout_ms, DEFAULT_UIA_POLL_MS, remaining_deadline_ms);
    let filter = selector.to_fast_filter();
    loop {
        if let Some(reason) = check_tick_abort(ctrl, kill_switch) {
            return UiWaitResult {
                found: false,
                element: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
                aborted_reason: Some(reason),
            };
        }
        if let Some(hit) = inspect_window_ui_fast(hwnd, monitor_bounds, &filter).into_iter().next() {
            return UiWaitResult {
                found: true,
                element: Some(hit),
                elapsed_ms: started.elapsed().as_millis() as u64,
                aborted_reason: None,
            };
        }
        let elapsed = started.elapsed().as_millis() as u64;
        if elapsed >= eff_timeout {
            return UiWaitResult {
                found: false,
                element: None,
                elapsed_ms: elapsed,
                aborted_reason: None,
            };
        }
        let step_ms = eff_poll.min(eff_timeout.saturating_sub(elapsed));
        std::thread::sleep(Duration::from_millis(step_ms));
    }
}

/// Executes action -> waits for pixel/UI change -> returns compact UIA-first verification payload.
#[allow(clippy::too_many_arguments)]
pub fn click_and_verify(
    ctrl: &DesktopController,
    env: SceneEnvelope,
    monitor: &MonitorInfo,
    action: DesktopAction,
    wait_spec: WaitSpec,
    verify_spec: VerifySpec,
    remaining_deadline_ms: Option<u64>,
    kill_switch: Option<KillSwitchHook<'_>>,
) -> CompoundVerifyResult {
    if let Err(err) = check_compound_gate(ctrl, &env, kill_switch) {
        return CompoundVerifyResult {
            ok: false,
            changed: false,
            elapsed_ms: 0,
            receipt_seq: None,
            ui_delta: None,
            snapshot_jpeg_base64: None,
            uipi_note: UIPI_USER_MODE_NOTE,
            error: Some(err.to_string()),
        };
    }
    let started = Instant::now();
    let receipt = match ctrl.execute(env.clone(), action) {
        Ok(r) => r,
        Err(err) => {
            return CompoundVerifyResult {
                ok: false,
                changed: false,
                elapsed_ms: started.elapsed().as_millis() as u64,
                receipt_seq: None,
                ui_delta: None,
                snapshot_jpeg_base64: None,
                uipi_note: UIPI_USER_MODE_NOTE,
                error: Some(err.to_string()),
            };
        }
    };

    let (changed, ui_delta, bgra_opt, img_dims) = match wait_spec {
        WaitSpec::PixelChange { roi, min_changed_pct, timeout_ms, poll_ms } => {
            let res = wait_for_pixel_change(
                ctrl, monitor, roi, min_changed_pct, timeout_ms, poll_ms, remaining_deadline_ms, kill_switch,
            );
            let delta = json!({
                "kind": "pixel_change",
                "changedPct": (res.changed_pct * 100.0).round() / 100.0,
                "abortedReason": res.aborted_reason,
            });
            (res.changed, Some(delta), res.last_bgra, (res.width, res.height))
        }
        WaitSpec::UiElement { hwnd, selector, timeout_ms } => {
            let res = wait_for_ui_element(
                ctrl, hwnd, monitor.bounds, &selector, timeout_ms, remaining_deadline_ms, kill_switch,
            );
            let delta = res.element.as_ref().map(|el| {
                json!({
                    "kind": "ui_element",
                    "x": el.x,
                    "y": el.y,
                    "name": el.name,
                    "role": el.role,
                    "rect": { "x": el.rect.x, "y": el.rect.y, "width": el.rect.width, "height": el.rect.height },
                })
            });
            (res.found, delta, None, (0, 0))
        }
    };

    // UIA-first: encode JPEG ROI only when explicitly requested OR when UIA element was not found.
    let need_image = verify_spec.include_image || (!changed && ui_delta.is_none());
    let snapshot_jpeg_base64 = if need_image {
        let q = clamp_jpeg_quality(verify_spec.jpeg_quality);
        if let Some(bgra) = bgra_opt.filter(|_| img_dims.0 > 0 && img_dims.1 > 0) {
            encode_bgra_jpeg(&bgra, img_dims.0, img_dims.1, q).ok().map(|b| B64.encode(b))
        } else {
            let roi = verify_spec.roi.unwrap_or(monitor.bounds);
            let abs_roi = clamp_roi_to_monitor(roi, monitor.bounds).unwrap_or(monitor.bounds);
            let rel_roi = CaptureRect::new(
                abs_roi.x.saturating_sub(monitor.bounds.x),
                abs_roi.y.saturating_sub(monitor.bounds.y),
                abs_roi.width,
                abs_roi.height,
            );
            grab_roi_bgra(monitor, abs_roi, rel_roi, 0)
                .and_then(|(b, _)| encode_bgra_jpeg(&b, abs_roi.width, abs_roi.height, q).ok())
                .map(|b| B64.encode(b))
        }
    } else {
        None
    };

    CompoundVerifyResult {
        ok: true,
        changed,
        elapsed_ms: started.elapsed().as_millis() as u64,
        receipt_seq: Some(receipt.seq),
        ui_delta,
        snapshot_jpeg_base64,
        uipi_note: UIPI_USER_MODE_NOTE,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use crate::core::desktop_control::{
        ApprovalPrompter, ControlConfig, DesktopBackend, OverlayShape, OverlaySink, SemanticPlatform,
        TakeoverSource,
    };
    use crate::platform::desktop_ctl::input::TakeoverSignal;
    use crate::platform::desktop_ctl::MouseBtn;
    use crate::platform::desktop_ctl::uia::{filter_ui_elements_fast, UiElementInfo};

    struct NoopOverlay;
    impl OverlaySink for NoopOverlay {
        fn show(&self, _: CaptureRect, _: &[OverlayShape], _: u64) {}
        fn clear(&self) {}
        fn set_hidden_for_capture(&self, _: bool) {}
    }

    struct AllowPrompter;
    impl ApprovalPrompter for AllowPrompter {
        fn request_approval(&self, _: &str, _: &str, _: &str, _: &AtomicBool) -> Result<(), String> {
            Ok(())
        }
    }

    struct IdleTakeover;
    impl TakeoverSource for IdleTakeover {
        fn poll(&mut self, _: f64, _: bool) -> TakeoverSignal { TakeoverSignal::None }
        fn sync(&mut self) {}
    }

    struct DummyBackend {
        sys: crate::core::desktop_control::semantic::SystemPlatform,
    }
    impl DesktopBackend for DummyBackend {
        fn perform(&mut self, _: &DesktopAction, _: CaptureRect, _: &AtomicBool) -> Result<(), String> { Ok(()) }
        fn active_hwnd(&mut self) -> Option<isize> { Some(42) }
        fn semantic_platform(&mut self) -> &mut dyn SemanticPlatform { &mut self.sys }
        fn takeover_source(&self) -> Box<dyn TakeoverSource> { Box::new(IdleTakeover) }
        fn releaser(&self) -> Arc<dyn Fn() + Send + Sync> { Arc::new(|| {}) }
    }

    #[test]
    fn test_14b_bgra_diff_pct_and_dirty_rect_intersection() {
        let before = vec![10u8; 40]; // 10 pixels
        let mut after = before.clone();
        // Change 3 pixels above threshold (> 12)
        for px in 0..3 {
            after[px * 4 + 2] = 200;
        }
        // Subtle 5-step change on pixel 4 should be ignored
        after[4 * 4] = 15;
        let pct = bgra_diff_pct(&before, &after, DEFAULT_CHANNEL_THRESHOLD);
        assert!((pct - 30.0).abs() < 0.001, "expected 30%, got {pct}");

        let roi = CaptureRect::new(100, 100, 200, 100);
        assert!(dirty_rects_intersect_roi(&[CaptureRect::new(250, 150, 100, 50)], roi));
        assert!(!dirty_rects_intersect_roi(&[CaptureRect::new(0, 0, 50, 50)], roi));
    }

    #[test]
    fn test_14b_clamp_wait_params_enforces_deadline_and_poll_floor() {
        assert_eq!(clamp_wait_params(25_000, 4, None), (MAX_WAIT_TIMEOUT_MS, MIN_POLL_MS));
        assert_eq!(clamp_wait_params(5_000, 30, Some(2_200)), (2_200, 30));
        assert_eq!(clamp_wait_params(800, 16, Some(3_000)), (800, 16));
    }

    #[test]
    fn test_14b_uia_fast_filter_and_center_coordinates() {
        let items = vec![
            UiElementInfo {
                role: "button".into(),
                name: "Save Changes".into(),
                bounds: CaptureRect::new(100, 200, 80, 40),
                center_x: 0.5,
                center_y: 0.5,
                is_enabled: true,
            },
            UiElementInfo {
                role: "button".into(),
                name: "Save Disabled".into(),
                bounds: CaptureRect::new(300, 200, 80, 40),
                center_x: 0.5,
                center_y: 0.5,
                is_enabled: false,
            },
        ];
        let sel = UiSelector {
            name: Some("save".into()),
            automation_id: None,
            control_type: Some("button".into()),
            max_depth: Some(4),
        };
        let hits = filter_ui_elements_fast(items, &sel.to_fast_filter());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Save Changes");
        assert_eq!((hits[0].x, hits[0].y), (140, 220));
    }

    #[test]
    fn test_14b_click_and_verify_respects_desktop_gate() {
        let cfg = ControlConfig { remote_enabled: false, ..Default::default() };
        let ctrl = DesktopController::new(
            Box::new(DummyBackend { sys: Default::default() }),
            Arc::new(NoopOverlay),
            Arc::new(AllowPrompter),
            cfg,
        );
        let mon = MonitorInfo {
            id: "mon0".into(),
            bounds: CaptureRect::new(0, 0, 1920, 1080),
            scale_factor: 1.0,
            primary: true,
        };
        let env = SceneEnvelope {
            session_id: "s1".into(),
            generation_id: 1,
            observation_id: Some(1),
            scene_revision: 1,
            seq: 1,
            monitor_id: "mon0".into(),
            monitor_bounds: mon.bounds,
            expected_hwnd: Some(42),
        };
        let res = click_and_verify(
            &ctrl,
            env.clone(),
            &mon,
            DesktopAction::Click { x: 0.5, y: 0.5, button: MouseBtn::Left, count: 1 },
            WaitSpec::PixelChange { roi: mon.bounds, min_changed_pct: 1.0, timeout_ms: 100, poll_ms: 16 },
            VerifySpec::default(),
            Some(500),
            None,
        );
        assert!(!res.ok);
        assert!(res.error.as_deref().unwrap_or("").contains("remote") || res.error.is_some());

        // Enable remote + start session, then verify kill-switch hook blocks execution.
        ctrl.set_remote_enabled(true);
        ctrl.begin_session("s1", 1).expect("begin");
        ctrl.advance_scene_ctx(1, 1, mon.bounds, Some(42));
        let tripped = || true;
        let blocked = check_compound_gate(&ctrl, &env, Some(&tripped));
        assert!(blocked.is_err());

        // Wrong expected_hwnd must be rejected by window ownership check.
        let mut bad_env = env;
        bad_env.expected_hwnd = Some(999);
        assert!(matches!(
            check_compound_gate(&ctrl, &bad_env, None),
            Err(ControlError::StaleScene(_))
        ));
    }
}
