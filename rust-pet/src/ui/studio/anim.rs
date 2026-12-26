use std::collections::HashMap;
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    KillTimer, SetTimer, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
};

use crate::platform::gfx::backdrop::BackdropKind;
use crate::platform::gfx::RectI;

use super::{ScrollTarget, StudioWindow};

pub const ANIM_DURATION_SECS: f32 = 0.150;
pub const TIMER_STUDIO_ANIM: usize = 202;
pub const STUDIO_ANIM_INTERVAL_MS: u32 = 16;

/// Ease-out cubic: 1 - (1 - t)^3, clamped to 0.0..=1.0.
#[inline]
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - inv * inv * inv
}

/// Linearly blends two unpremultiplied RGBA colors by t in 0.0..=1.0.
#[inline]
pub fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), mix(a[3], b[3])]
}

/// Queries Windows SPI_GETCLIENTAREAANIMATION; returns true when reduced motion is enabled.
pub fn query_reduced_motion() -> bool {
    let mut anim_enabled: i32 = 1;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut anim_enabled as *mut i32 as *mut _,
            0,
        )
    };
    ok != 0 && anim_enabled == 0
}

#[derive(Debug, Clone, Copy)]
struct Tween {
    start: f32,
    target: f32,
    elapsed: f32,
    duration: f32,
    active: bool,
}

impl Tween {
    fn new(val: f32) -> Self {
        Self {
            start: val,
            target: val,
            elapsed: ANIM_DURATION_SECS,
            duration: ANIM_DURATION_SECS,
            active: false,
        }
    }

    fn value(&self) -> f32 {
        if !self.active || self.duration <= 0.0 {
            self.target
        } else {
            let t = ease_out_cubic(self.elapsed / self.duration);
            self.start + (self.target - self.start) * t
        }
    }

    fn set_target(&mut self, target: f32, reduced_motion: bool) {
        let cur = self.value();
        if reduced_motion || (target - cur).abs() < 0.001 {
            self.start = target;
            self.target = target;
            self.elapsed = self.duration;
            self.active = false;
            return;
        }
        if self.active && (self.target - target).abs() < 0.001 {
            return;
        }
        self.start = cur;
        self.target = target;
        self.elapsed = 0.0;
        self.active = true;
    }

    fn snap(&mut self) {
        self.start = self.target;
        self.elapsed = self.duration;
        self.active = false;
    }

    fn tick(&mut self, dt_secs: f32) -> bool {
        if !self.active {
            return false;
        }
        self.elapsed += dt_secs.max(0.0);
        if self.elapsed >= self.duration {
            self.snap();
            return false;
        }
        true
    }
}

pub(in crate::ui::studio) struct StudioAnimState {
    pub reduced_motion: bool,
    timer_running: bool,
    tab_y: Option<Tween>,
    hover_rect: Option<(i32, i32, i32, i32)>,
    hover_alpha: Tween,
    toggles: HashMap<String, Tween>,
    scroll_target: Option<ScrollTarget>,
    scroll_tween: Tween,
    last_tick: Instant,
}

impl StudioAnimState {
    pub fn new() -> Self {
        Self {
            reduced_motion: query_reduced_motion(),
            timer_running: false,
            tab_y: None,
            hover_rect: None,
            hover_alpha: Tween::new(1.0),
            toggles: HashMap::new(),
            scroll_target: None,
            scroll_tween: Tween::new(0.0),
            last_tick: Instant::now(),
        }
    }

    pub fn refresh_reduced_motion(&mut self) {
        self.reduced_motion = query_reduced_motion();
        if self.reduced_motion {
            self.snap_all();
        }
    }

    pub fn set_tab_target(&mut self, target_y: f32) {
        match &mut self.tab_y {
            None => self.tab_y = Some(Tween::new(target_y)),
            Some(tw) => tw.set_target(target_y, self.reduced_motion),
        }
    }

    pub fn tab_indicator_y(&self, fallback_y: f32) -> f32 {
        self.tab_y.map_or(fallback_y, |tw| tw.value())
    }

    pub fn on_hover_change(&mut self, sig: Option<(i32, i32, i32, i32)>) {
        if sig == self.hover_rect {
            return;
        }
        self.hover_rect = sig;
        if sig.is_some() {
            if self.reduced_motion {
                self.hover_alpha = Tween::new(1.0);
            } else {
                self.hover_alpha = Tween::new(0.0);
                self.hover_alpha.set_target(1.0, false);
            }
        } else {
            self.hover_alpha.snap();
        }
    }

    pub fn hover_factor(&self, r: &RectI) -> f32 {
        if self.hover_rect == Some((r.x, r.y, r.w, r.h)) {
            self.hover_alpha.value()
        } else {
            1.0
        }
    }

    pub fn toggle_progress(&mut self, key: &str, on: bool) -> f32 {
        let dst = if on { 1.0 } else { 0.0 };
        if let Some(tw) = self.toggles.get_mut(key) {
            if (tw.target - dst).abs() > 0.01 {
                tw.set_target(dst, self.reduced_motion);
            }
            return tw.value();
        }
        if self.toggles.len() >= 128 {
            self.toggles.retain(|_, v| v.active);
        }
        self.toggles.insert(key.to_string(), Tween::new(dst));
        dst
    }

    pub fn set_scroll_target(&mut self, target: ScrollTarget, current: i32, dest: i32) {
        if self.scroll_target != Some(target) || !self.scroll_tween.active {
            self.scroll_tween = Tween::new(current as f32);
        }
        self.scroll_target = Some(target);
        self.scroll_tween.set_target(dest as f32, self.reduced_motion);
    }

    pub fn scroll_target_value(&self, target: ScrollTarget, current: i32) -> i32 {
        if self.scroll_target == Some(target) && self.scroll_tween.active {
            self.scroll_tween.target.round() as i32
        } else {
            current
        }
    }

    pub fn active_scroll_step(&self) -> Option<(ScrollTarget, i32)> {
        self.scroll_target
            .map(|t| (t, self.scroll_tween.value().round() as i32))
    }

    pub fn clear_scroll(&mut self) {
        self.scroll_target = None;
        self.scroll_tween.snap();
    }

    pub fn tick(&mut self, dt_secs: f32) -> bool {
        if self.reduced_motion {
            self.snap_all();
            return false;
        }
        let mut any = false;
        if let Some(tw) = &mut self.tab_y {
            any |= tw.tick(dt_secs);
        }
        any |= self.hover_alpha.tick(dt_secs);
        for tw in self.toggles.values_mut() {
            any |= tw.tick(dt_secs);
        }
        any |= self.scroll_tween.tick(dt_secs);
        any
    }

    pub fn tick_now(&mut self) -> bool {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().clamp(0.001, 0.05);
        self.last_tick = now;
        self.tick(dt)
    }

    pub fn is_active(&self) -> bool {
        self.tab_y.is_some_and(|t| t.active)
            || self.hover_alpha.active
            || self.toggles.values().any(|t| t.active)
            || self.scroll_tween.active
    }

    pub fn snap_all(&mut self) {
        if let Some(tw) = &mut self.tab_y {
            tw.snap();
        }
        self.hover_alpha.snap();
        for tw in self.toggles.values_mut() {
            tw.snap();
        }
        self.scroll_tween.snap();
        self.scroll_target = None;
    }

    pub fn ensure_timer(&mut self, hwnd: HWND) {
        if self.is_active() && !self.timer_running && !hwnd.is_null() {
            self.last_tick = Instant::now();
            unsafe { SetTimer(hwnd, TIMER_STUDIO_ANIM, STUDIO_ANIM_INTERVAL_MS, None) };
            self.timer_running = true;
        }
    }

    pub fn stop_timer(&mut self, hwnd: HWND) {
        if !hwnd.is_null() {
            unsafe { KillTimer(hwnd, TIMER_STUDIO_ANIM) };
        }
        self.timer_running = false;
    }

    pub fn reset_on_close(&mut self, hwnd: HWND) {
        self.stop_timer(hwnd);
        self.snap_all();
    }
}

impl StudioWindow {
    pub(super) fn mica_active(&self) -> bool {
        self.backdrop != BackdropKind::OpaqueObsidian
    }

    pub(super) fn ensure_anim_timer(&mut self) {
        self.anim.ensure_timer(self.hwnd);
    }

    pub(super) fn stop_anim_timer(&mut self) {
        self.anim.stop_timer(self.hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_boundaries_and_monotonic() {
        assert!((ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
        assert!((ease_out_cubic(0.5) - 0.875).abs() < 1e-6);
        assert!((ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
        let mut prev = -1.0f32;
        for i in 0..=20 {
            let v = ease_out_cubic(i as f32 / 20.0);
            assert!(v >= prev, "ease_out_cubic must be monotonically non-decreasing");
            prev = v;
        }
    }

    #[test]
    fn anim_converges_within_160ms_and_signals_kill_timer() {
        let mut anim = StudioAnimState::new();
        anim.reduced_motion = false;
        anim.set_tab_target(185.0);
        anim.set_tab_target(287.0);
        anim.on_hover_change(Some((10, 20, 100, 30)));
        assert!((anim.toggle_progress("autoFollow", false) - 0.0).abs() < 1e-6);
        let _ = anim.toggle_progress("autoFollow", true);
        anim.set_scroll_target(ScrollTarget::CatalogGrid, 0, 112);
        assert!(anim.is_active());

        let mut still_running = true;
        for _ in 0..10 {
            still_running = anim.tick(0.016);
        }
        assert!(!still_running, "tick must return false after 160ms so KillTimer runs");
        assert!(!anim.is_active());
        assert!((anim.tab_indicator_y(0.0) - 287.0).abs() < 1e-4);
        assert!((anim.toggle_progress("autoFollow", true) - 1.0).abs() < 1e-4);
        assert_eq!(anim.active_scroll_step(), Some((ScrollTarget::CatalogGrid, 112)));
    }

    #[test]
    fn reduced_motion_and_snap_all_immediate() {
        let mut anim = StudioAnimState::new();
        anim.reduced_motion = true;
        anim.set_tab_target(185.0);
        anim.set_tab_target(320.0);
        anim.on_hover_change(Some((0, 0, 50, 20)));
        let _ = anim.toggle_progress("k", false);
        assert!((anim.toggle_progress("k", true) - 1.0).abs() < 1e-6);
        anim.set_scroll_target(ScrollTarget::Settings, 10, 90);
        assert!(!anim.is_active());
        assert!((anim.tab_indicator_y(0.0) - 320.0).abs() < 1e-6);
        assert_eq!(anim.active_scroll_step(), Some((ScrollTarget::Settings, 90)));

        anim.reduced_motion = false;
        anim.set_tab_target(200.0);
        anim.set_scroll_target(ScrollTarget::Settings, 90, 240);
        assert!(anim.is_active());
        anim.snap_all();
        assert!(!anim.is_active());
        assert!((anim.tab_indicator_y(0.0) - 200.0).abs() < 1e-6);
    }
}
