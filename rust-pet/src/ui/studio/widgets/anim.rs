use std::collections::HashMap;
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    KillTimer, SetTimer, SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
};

use crate::platform::gfx::backdrop::BackdropKind;
use crate::platform::gfx::RectI;

use super::super::{ScrollTarget, StudioWindow};

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct Tween {
    pub(in crate::ui::studio) start: f32,
    pub(in crate::ui::studio) target: f32,
    pub(in crate::ui::studio) elapsed: f32,
    pub(in crate::ui::studio) duration: f32,
    pub(in crate::ui::studio) active: bool,
}

pub(in crate::ui::studio) struct StudioAnimState {
    pub(in crate::ui::studio) reduced_motion: bool,
    pub(in crate::ui::studio) timer_running: bool,
    pub(in crate::ui::studio) tab_y: Option<Tween>,
    pub(in crate::ui::studio) hover_rect: Option<(i32, i32, i32, i32)>,
    pub(in crate::ui::studio) hover_alpha: Tween,
    pub(in crate::ui::studio) toggles: HashMap<String, Tween>,
    pub(in crate::ui::studio) scroll_target: Option<ScrollTarget>,
    pub(in crate::ui::studio) scroll_tween: Tween,
    pub(in crate::ui::studio) dev_reveal: Option<Tween>,
    pub(in crate::ui::studio) sidebar_expand: Option<Tween>,
    pub(in crate::ui::studio) last_tick: Instant,
}

pub(in crate::ui::studio) const ANIM_DURATION_SECS: f32 = 0.150;
pub(in crate::ui::studio) const TIMER_STUDIO_ANIM: usize = 202;
pub(in crate::ui::studio) const STUDIO_ANIM_INTERVAL_MS: u32 = 16;

impl StudioWindow {
    #[inline]
    pub(super) fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
        let t = t.clamp(0.0, 1.0);
        let mix = |x: u8, y: u8| -> u8 {
            (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8
        };
        [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), mix(a[3], b[3])]
    }

    #[inline]
    fn ease_out_cubic(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        1.0 - inv * inv * inv
    }

    fn tween_new(val: f32) -> Tween {
        Tween { start: val, target: val, elapsed: ANIM_DURATION_SECS, duration: ANIM_DURATION_SECS, active: false }
    }

    fn tween_value(tw: &Tween) -> f32 {
        if !tw.active || tw.duration <= 0.0 {
            tw.target
        } else {
            let t = Self::ease_out_cubic(tw.elapsed / tw.duration);
            tw.start + (tw.target - tw.start) * t
        }
    }

    fn tween_set_target(tw: &mut Tween, target: f32, reduced_motion: bool) {
        let cur = Self::tween_value(tw);
        if reduced_motion || (target - cur).abs() < 0.001 {
            tw.start = target;
            tw.target = target;
            tw.elapsed = tw.duration;
            tw.active = false;
            return;
        }
        if tw.active && (tw.target - target).abs() < 0.001 {
            return;
        }
        tw.start = cur;
        tw.target = target;
        tw.elapsed = 0.0;
        tw.active = true;
    }

    fn tween_snap(tw: &mut Tween) {
        tw.start = tw.target;
        tw.elapsed = tw.duration;
        tw.active = false;
    }

    fn tween_tick(tw: &mut Tween, dt_secs: f32) -> bool {
        if !tw.active {
            return false;
        }
        tw.elapsed += dt_secs.max(0.0);
        if tw.elapsed >= tw.duration {
            Self::tween_snap(tw);
            return false;
        }
        true
    }

    fn query_reduced_motion() -> bool {
        let mut anim_enabled: i32 = 1;
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut anim_enabled as *mut i32 as *mut _, 0)
        };
        ok != 0 && anim_enabled == 0
    }

    pub(in crate::ui::studio) fn anim_new() -> StudioAnimState {
        StudioAnimState {
            reduced_motion: Self::query_reduced_motion(),
            timer_running: false,
            tab_y: None,
            hover_rect: None,
            hover_alpha: Self::tween_new(1.0),
            toggles: HashMap::new(),
            scroll_target: None,
            scroll_tween: Self::tween_new(0.0),
            dev_reveal: None,
            sidebar_expand: None,
            last_tick: Instant::now(),
        }
    }

    pub(in crate::ui::studio) fn anim_state_set_tab_target(a: &mut StudioAnimState, target_y: f32) {
        match &mut a.tab_y {
            None => a.tab_y = Some(Self::tween_new(target_y)),
            Some(tw) => Self::tween_set_target(tw, target_y, a.reduced_motion),
        }
    }

    pub(in crate::ui::studio) fn anim_set_tab_target(&mut self, target_y: f32) {
        Self::anim_state_set_tab_target(&mut self.anim, target_y);
    }

    #[cfg(test)]
    fn anim_state_tab_indicator_y(a: &StudioAnimState, fallback_y: f32) -> f32 {
        a.tab_y.as_ref().map_or(fallback_y, Self::tween_value)
    }

    pub(in crate::ui::studio) fn anim_state_on_hover_change(a: &mut StudioAnimState, sig: Option<(i32, i32, i32, i32)>) {
        if sig == a.hover_rect {
            return;
        }
        a.hover_rect = sig;
        a.hover_alpha = Self::tween_new(1.0);
    }

    pub(in crate::ui::studio) fn anim_on_hover_change(&mut self, sig: Option<(i32, i32, i32, i32)>) {
        Self::anim_state_on_hover_change(&mut self.anim, sig);
    }

    pub(super) fn anim_state_toggle_progress(a: &mut StudioAnimState, key: &str, on: bool) -> f32 {
        let dst = if on { 1.0 } else { 0.0 };
        if let Some(tw) = a.toggles.get_mut(key) {
            if (tw.target - dst).abs() > 0.01 {
                Self::tween_set_target(tw, dst, a.reduced_motion);
            }
            return Self::tween_value(tw);
        }
        if a.toggles.len() >= 128 {
            a.toggles.retain(|_, v| v.active);
        }
        a.toggles.insert(key.to_string(), Self::tween_new(dst));
        dst
    }

    pub(super) fn anim_toggle_progress(&mut self, key: &str, on: bool) -> f32 {
        Self::anim_state_toggle_progress(&mut self.anim, key, on)
    }

    pub(in crate::ui::studio) fn anim_state_set_scroll_target(a: &mut StudioAnimState, target: ScrollTarget, current: i32, dest: i32) {
        if a.scroll_target != Some(target) || !a.scroll_tween.active {
            a.scroll_tween = Self::tween_new(current as f32);
        }
        a.scroll_target = Some(target);
        Self::tween_set_target(&mut a.scroll_tween, dest as f32, a.reduced_motion);
    }

    pub(in crate::ui::studio) fn anim_set_scroll_target(&mut self, target: ScrollTarget, current: i32, dest: i32) {
        Self::anim_state_set_scroll_target(&mut self.anim, target, current, dest);
    }

    pub(in crate::ui::studio) fn anim_state_active_scroll_step(a: &StudioAnimState) -> Option<(ScrollTarget, i32)> {
        a.scroll_target.map(|t| (t, Self::tween_value(&a.scroll_tween).round() as i32))
    }

    pub(in crate::ui::studio) fn anim_active_scroll_step(&self) -> Option<(ScrollTarget, i32)> {
        Self::anim_state_active_scroll_step(&self.anim)
    }

    pub(in crate::ui::studio) fn anim_state_is_active(a: &StudioAnimState) -> bool {
        a.tab_y.is_some_and(|t| t.active)
            || a.hover_alpha.active
            || a.toggles.values().any(|t| t.active)
            || a.scroll_tween.active
            || a.dev_reveal.is_some_and(|t| t.active)
            || a.sidebar_expand.is_some_and(|t| t.active)
    }

    pub(in crate::ui::studio) fn anim_is_active(&self) -> bool {
        Self::anim_state_is_active(&self.anim)
    }

    pub(in crate::ui::studio) fn anim_state_snap_all(a: &mut StudioAnimState) {
        if let Some(tw) = &mut a.tab_y { Self::tween_snap(tw); }
        Self::tween_snap(&mut a.hover_alpha);
        for tw in a.toggles.values_mut() { Self::tween_snap(tw); }
        Self::tween_snap(&mut a.scroll_tween);
        a.scroll_target = None;
        if let Some(tw) = &mut a.dev_reveal { Self::tween_snap(tw); }
        if let Some(tw) = &mut a.sidebar_expand { Self::tween_snap(tw); }
    }

    pub(in crate::ui::studio) fn anim_snap_all(&mut self) {
        Self::anim_state_snap_all(&mut self.anim);
    }

    pub(in crate::ui::studio) fn anim_state_tick(a: &mut StudioAnimState, dt_secs: f32) -> bool {
        if a.reduced_motion {
            Self::anim_state_snap_all(a);
            return false;
        }
        let mut any = false;
        if let Some(tw) = &mut a.tab_y { any |= Self::tween_tick(tw, dt_secs); }
        any |= Self::tween_tick(&mut a.hover_alpha, dt_secs);
        for tw in a.toggles.values_mut() { any |= Self::tween_tick(tw, dt_secs); }
        any |= Self::tween_tick(&mut a.scroll_tween, dt_secs);
        if let Some(tw) = &mut a.dev_reveal { any |= Self::tween_tick(tw, dt_secs); }
        if let Some(tw) = &mut a.sidebar_expand { any |= Self::tween_tick(tw, dt_secs); }
        any
    }

    pub(in crate::ui::studio) fn mica_active(&self) -> bool {
        self.backdrop != BackdropKind::OpaqueObsidian
    }

    pub(in crate::ui::studio) fn ensure_anim_timer(&mut self) {
        if Self::anim_state_is_active(&self.anim) && !self.anim.timer_running && !self.hwnd.is_null() {
            self.anim.last_tick = Instant::now();
            unsafe { SetTimer(self.hwnd, TIMER_STUDIO_ANIM, STUDIO_ANIM_INTERVAL_MS, None) };
            self.anim.timer_running = true;
        }
    }

    pub(in crate::ui::studio) fn stop_anim_timer(&mut self) {
        if !self.hwnd.is_null() {
            unsafe { KillTimer(self.hwnd, TIMER_STUDIO_ANIM) };
        }
        self.anim.timer_running = false;
    }

    pub(in crate::ui::studio) fn anim_refresh_reduced_motion(&mut self) {
        self.anim.reduced_motion = Self::query_reduced_motion();
        if self.anim.reduced_motion {
            Self::anim_state_snap_all(&mut self.anim);
        }
    }

    pub(in crate::ui::studio) fn anim_hover_factor(&self, r: &RectI) -> f32 {
        if self.anim.hover_rect == Some((r.x, r.y, r.w, r.h)) {
            Self::tween_value(&self.anim.hover_alpha)
        } else {
            1.0
        }
    }

    pub(in crate::ui::studio) fn anim_scroll_target_value(&self, target: ScrollTarget, current: i32) -> i32 {
        if self.anim.scroll_target == Some(target) && self.anim.scroll_tween.active {
            self.anim.scroll_tween.target.round() as i32
        } else {
            current
        }
    }

    pub(in crate::ui::studio) fn anim_set_dev_reveal(&mut self, on: bool) {
        let target = if on { 1.0 } else { 0.0 };
        match &mut self.anim.dev_reveal {
            None => {
                let mut tw = Self::tween_new(1.0 - target);
                tw.duration = 0.22;
                Self::tween_set_target(&mut tw, target, self.anim.reduced_motion);
                self.anim.dev_reveal = Some(tw);
            }
            Some(tw) => {
                tw.duration = 0.22;
                Self::tween_set_target(tw, target, self.anim.reduced_motion);
            }
        }
    }

    pub(in crate::ui::studio) fn anim_set_sidebar_expanded(&mut self, expanded: bool) {
        let target = if expanded { 1.0 } else { 0.0 };
        match &mut self.anim.sidebar_expand {
            None => {
                let mut tw = Self::tween_new(1.0 - target);
                tw.duration = 0.20;
                Self::tween_set_target(&mut tw, target, self.anim.reduced_motion);
                self.anim.sidebar_expand = Some(tw);
            }
            Some(tw) => {
                tw.duration = 0.20;
                Self::tween_set_target(tw, target, self.anim.reduced_motion);
            }
        }
    }

    pub(in crate::ui::studio) fn anim_sidebar_expand_factor(&self, fallback_expanded: bool) -> f32 {
        self.anim.sidebar_expand
            .as_ref()
            .map_or(if fallback_expanded { 1.0 } else { 0.0 }, |tw| Self::tween_value(tw).clamp(0.0, 1.0))
    }

    pub(in crate::ui::studio) fn anim_clear_scroll(&mut self) {
        self.anim.scroll_target = None;
        Self::tween_snap(&mut self.anim.scroll_tween);
    }

    pub(in crate::ui::studio) fn anim_tick_now(&mut self) -> bool {
        let now = Instant::now();
        let dt = (now - self.anim.last_tick).as_secs_f32().clamp(0.001, 0.05);
        self.anim.last_tick = now;
        Self::anim_state_tick(&mut self.anim, dt)
    }

    pub(in crate::ui::studio) fn anim_only_hover_active(&self) -> bool {
        self.anim.hover_alpha.active
            && !self.anim.tab_y.is_some_and(|t| t.active)
            && !self.anim.toggles.values().any(|t| t.active)
            && !self.anim.scroll_tween.active
            && !self.anim.dev_reveal.is_some_and(|t| t.active)
            && !self.anim.sidebar_expand.is_some_and(|t| t.active)
    }

    pub(in crate::ui::studio) fn anim_reset_on_close(&mut self, hwnd: HWND) {
        if !hwnd.is_null() {
            unsafe { KillTimer(hwnd, TIMER_STUDIO_ANIM) };
        }
        self.anim.timer_running = false;
        Self::anim_state_snap_all(&mut self.anim);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_boundaries_and_monotonic() {
        assert!((StudioWindow::ease_out_cubic(0.0) - 0.0).abs() < 1e-6);
        assert!((StudioWindow::ease_out_cubic(0.5) - 0.875).abs() < 1e-6);
        assert!((StudioWindow::ease_out_cubic(1.0) - 1.0).abs() < 1e-6);
        let mut prev = -1.0f32;
        for i in 0..=20 {
            let v = StudioWindow::ease_out_cubic(i as f32 / 20.0);
            assert!(v >= prev, "ease_out_cubic must be monotonically non-decreasing");
            prev = v;
        }
    }

    #[test]
    fn anim_converges_within_160ms_and_signals_kill_timer() {
        let mut anim = StudioWindow::anim_new();
        anim.reduced_motion = false;
        StudioWindow::anim_state_set_tab_target(&mut anim, 185.0);
        StudioWindow::anim_state_set_tab_target(&mut anim, 287.0);
        StudioWindow::anim_state_on_hover_change(&mut anim, Some((10, 20, 100, 30)));
        assert!((StudioWindow::anim_state_toggle_progress(&mut anim, "autoFollow", false) - 0.0).abs() < 1e-6);
        let _ = StudioWindow::anim_state_toggle_progress(&mut anim, "autoFollow", true);
        StudioWindow::anim_state_set_scroll_target(&mut anim, ScrollTarget::CatalogGrid, 0, 112);
        assert!(StudioWindow::anim_state_is_active(&anim));

        let mut still_running = true;
        for _ in 0..10 {
            still_running = StudioWindow::anim_state_tick(&mut anim, 0.016);
        }
        assert!(!still_running, "tick must return false after 160ms so KillTimer runs");
        assert!(!StudioWindow::anim_state_is_active(&anim));
        assert!((StudioWindow::anim_state_tab_indicator_y(&anim, 0.0) - 287.0).abs() < 1e-4);
        assert!((StudioWindow::anim_state_toggle_progress(&mut anim, "autoFollow", true) - 1.0).abs() < 1e-4);
        assert_eq!(StudioWindow::anim_state_active_scroll_step(&anim), Some((ScrollTarget::CatalogGrid, 112)));
    }

    #[test]
    fn hover_change_snaps_without_starting_timer() {
        let mut anim = StudioWindow::anim_new();
        anim.reduced_motion = false;
        StudioWindow::anim_state_on_hover_change(&mut anim, Some((10, 20, 100, 30)));
        assert!(!StudioWindow::anim_state_is_active(&anim));
        assert!((anim.hover_alpha.target - 1.0).abs() < 1e-6);
    }

    #[test]
    fn reduced_motion_and_snap_all_immediate() {
        let mut anim = StudioWindow::anim_new();
        anim.reduced_motion = true;
        StudioWindow::anim_state_set_tab_target(&mut anim, 185.0);
        StudioWindow::anim_state_set_tab_target(&mut anim, 320.0);
        StudioWindow::anim_state_on_hover_change(&mut anim, Some((0, 0, 50, 20)));
        let _ = StudioWindow::anim_state_toggle_progress(&mut anim, "k", false);
        assert!((StudioWindow::anim_state_toggle_progress(&mut anim, "k", true) - 1.0).abs() < 1e-6);
        StudioWindow::anim_state_set_scroll_target(&mut anim, ScrollTarget::Settings, 10, 90);
        assert!(!StudioWindow::anim_state_is_active(&anim));
        assert!((StudioWindow::anim_state_tab_indicator_y(&anim, 0.0) - 320.0).abs() < 1e-6);
        assert_eq!(StudioWindow::anim_state_active_scroll_step(&anim), Some((ScrollTarget::Settings, 90)));

        anim.reduced_motion = false;
        StudioWindow::anim_state_set_tab_target(&mut anim, 200.0);
        StudioWindow::anim_state_set_scroll_target(&mut anim, ScrollTarget::Settings, 90, 240);
        assert!(StudioWindow::anim_state_is_active(&anim));
        StudioWindow::anim_state_snap_all(&mut anim);
        assert!(!StudioWindow::anim_state_is_active(&anim));
        assert!((StudioWindow::anim_state_tab_indicator_y(&anim, 0.0) - 200.0).abs() < 1e-6);
    }
}
