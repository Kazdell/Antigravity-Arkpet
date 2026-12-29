use super::WindowBarrier;

/// Dwell duration (seconds) a dragged pet must stay within `SNAP_BAND_PX` of a landable
/// window top edge before snapping arms (unless `Shift` is held).
pub const SNAP_DWELL_SECS: f32 = 0.5;

/// Vertical capture band (`±18px`) around a landable window's top edge during drag.
pub const SNAP_BAND_PX: f32 = 18.0;

pub const TASKBAR_Y_OFFSET_MIN: i32 = -24;
pub const TASKBAR_Y_OFFSET_MAX: i32 = 24;

#[inline]
pub fn clamp_taskbar_y_offset(offset: i32) -> i32 {
    offset.clamp(TASKBAR_Y_OFFSET_MIN, TASKBAR_Y_OFFSET_MAX)
}

#[inline]
pub fn apply_taskbar_y_offset(floor_win_y: i32, taskbar_y_offset: i32) -> i32 {
    floor_win_y + clamp_taskbar_y_offset(taskbar_y_offset)
}

#[cfg(test)]
use crate::platform::sys::is_window_blacklisted;

pub(crate) fn is_barrier_occluded(barriers: &[WindowBarrier], idx: usize, cx: f32) -> bool {
    let cand = barriers[idx];
    barriers[..idx].iter().any(|front| {
        cx >= front.left as f32
            && cx <= front.right as f32
            && front.top <= cand.top
            && front.bottom > cand.top
    })
}

pub(crate) fn find_landing_barrier(
    barriers: &[WindowBarrier],
    cx: f32,
    edge_margin: f32,
    prev_foot_y: f32,
    new_foot_y: f32,
) -> Option<WindowBarrier> {
    let mut landed: Option<WindowBarrier> = None;
    for (idx, b) in barriers.iter().enumerate() {
        if !b.landable {
            continue;
        }
        if cx < (b.left as f32 + edge_margin) || cx > (b.right as f32 - edge_margin) {
            continue;
        }
        if is_barrier_occluded(barriers, idx, cx) {
            continue;
        }
        let top_f = b.top as f32;
        if prev_foot_y <= top_f + 22.0
            && new_foot_y >= top_f - 4.0
            && landed.is_none_or(|lb| b.top < lb.top)
        {
            landed = Some(*b);
        }
    }
    landed
}

/// Tracks intentional window-edge snap dwell while dragging a pet.
#[derive(Debug, Clone, Default)]
pub struct WindowSnapState {
    candidate_hwnd: isize,
    dwell_secs: f32,
    pub snap_ready_bar: Option<WindowBarrier>,
}

impl WindowSnapState {
    pub fn reset(&mut self) {
        self.candidate_hwnd = 0;
        self.dwell_secs = 0.0;
        self.snap_ready_bar = None;
    }

    #[cfg(test)]
    #[inline]
    pub fn is_ready(&self) -> bool {
        self.snap_ready_bar.is_some()
    }

    /// Updates dwell state during drag.
    /// `pos` is `(x, y)`, `dims` is `(win_w, pet_w, foot_offset)`.
    pub fn update_drag(
        &mut self,
        barriers: &[WindowBarrier],
        pos: (f32, f32),
        dims: (i32, i32, i32),
        dt: f32,
        shift_held: bool,
    ) -> Option<WindowBarrier> {
        let (x, y) = pos;
        let (win_w, pet_w, foot_offset) = dims;
        let edge_margin = (pet_w as f32 * 0.24).max(36.0);
        let cx = x + (win_w as f32) * 0.5;
        let foot_y = y + foot_offset as f32;

        let mut chosen: Option<WindowBarrier> = None;
        for (idx, b) in barriers.iter().enumerate() {
            if !b.landable {
                continue;
            }
            if cx < (b.left as f32 + edge_margin) || cx > (b.right as f32 - edge_margin) {
                continue;
            }
            if is_barrier_occluded(barriers, idx, cx) {
                continue;
            }
            if (foot_y - b.top as f32).abs() <= SNAP_BAND_PX
                && chosen.is_none_or(|lb| b.top < lb.top)
            {
                chosen = Some(*b);
            }
        }

        let Some(bar) = chosen else {
            self.reset();
            return None;
        };

        let step = dt.max(0.0);
        if self.candidate_hwnd == bar.hwnd {
            self.dwell_secs += step;
        } else {
            self.candidate_hwnd = bar.hwnd;
            self.dwell_secs = step;
        }
        if shift_held || self.dwell_secs >= SNAP_DWELL_SECS {
            self.snap_ready_bar = Some(bar);
        } else {
            self.snap_ready_bar = None;
        }
        self.snap_ready_bar
    }
}

impl super::PetPhysics {
    /// Snaps a dragged pet onto a window title bar if released gently inside its upper strip.
    pub fn try_snap_drop_to_window(
        &mut self,
        barriers: &[WindowBarrier],
        win_w: i32,
        pet_w: i32,
        foot_offset: i32,
    ) -> bool {
        if self.vy.abs() > 650.0 {
            return false;
        }
        let edge_margin = (pet_w as f32 * 0.24).max(36.0);
        let cx = self.x + (win_w as f32) * 0.5;
        let foot_y = self.y + foot_offset as f32;
        let mut chosen: Option<WindowBarrier> = None;
        for (idx, b) in barriers.iter().enumerate() {
            if !b.landable {
                continue;
            }
            if cx < (b.left as f32 + edge_margin) || cx > (b.right as f32 - edge_margin) {
                continue;
            }
            if is_barrier_occluded(barriers, idx, cx) {
                continue;
            }
            let top_f = b.top as f32;
            if foot_y >= top_f - 18.0
                && foot_y <= top_f + 56.0
                && chosen.is_none_or(|lb| b.top < lb.top)
            {
                chosen = Some(*b);
            }
        }
        if let Some(b) = chosen {
            self.land_at((b.top - foot_offset) as f32, Some(b));
            self.just_landed_impact = 0.0;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bar(hwnd: isize, top: i32, landable: bool) -> WindowBarrier {
        WindowBarrier { hwnd, left: 100, right: 700, top, bottom: top + 400, landable }
    }

    #[test]
    fn test_snap_dwell_under_half_second_does_not_arm() {
        let mut st = WindowSnapState::default();
        let bars = [sample_bar(1, 300, true)];
        let res = st.update_drag(&bars, (250.0, 195.0), (200, 120, 100), 0.30, false);
        assert!(res.is_none());
        assert!(!st.is_ready());
    }

    #[test]
    fn test_snap_dwell_reaches_half_second_arms_barrier() {
        let mut st = WindowSnapState::default();
        let bars = [sample_bar(1, 300, true)];
        assert!(st.update_drag(&bars, (250.0, 200.0), (200, 120, 100), 0.30, false).is_none());
        let armed = st.update_drag(&bars, (250.0, 208.0), (200, 120, 100), 0.25, false);
        assert_eq!(armed.map(|b| b.hwnd), Some(1));
        assert!(st.is_ready());
    }

    #[test]
    fn test_snap_shift_arms_immediately() {
        let mut st = WindowSnapState::default();
        let bars = [sample_bar(42, 300, true)];
        let armed = st.update_drag(&bars, (250.0, 190.0), (200, 120, 100), 0.016, true);
        assert_eq!(armed.map(|b| b.hwnd), Some(42));
    }

    #[test]
    fn test_snap_ignores_non_landable_and_resets_when_leaving_band() {
        let mut st = WindowSnapState::default();
        let non_landable = [sample_bar(7, 300, false)];
        assert!(st.update_drag(&non_landable, (250.0, 200.0), (200, 120, 100), 1.0, true).is_none());

        let landable = [sample_bar(8, 300, true)];
        assert!(st.update_drag(&landable, (250.0, 200.0), (200, 120, 100), 0.6, false).is_some());
        // Move outside ±18px band (foot_y = 260, top = 300 => delta = 40px)
        assert!(st.update_drag(&landable, (250.0, 160.0), (200, 120, 100), 0.016, false).is_none());
        assert!(!st.is_ready());
    }

    #[test]
    fn test_window_blacklist_exe_and_title_case_insensitive() {
        let bl = vec!["obs64.exe".to_string(), "Figma".to_string(), "  ".to_string()];
        assert!(is_window_blacklisted("OBS64.EXE", "Scene 1", &bl));
        assert!(is_window_blacklisted("C:\\Program Files\\obs64.exe", "Stream", &bl));
        assert!(is_window_blacklisted("chrome.exe", "Design System - figma", &bl));
        assert!(!is_window_blacklisted("code.exe", "DesktopPet - Visual Studio Code", &bl));
        assert!(!is_window_blacklisted("obs64.exe", "OBS", &[]));
    }

    #[test]
    fn test_taskbar_y_offset_clamp_and_apply() {
        assert_eq!(clamp_taskbar_y_offset(-99), -24);
        assert_eq!(clamp_taskbar_y_offset(99), 24);
        assert_eq!(clamp_taskbar_y_offset(8), 8);
        assert_eq!(apply_taskbar_y_offset(900, -10), 890);
        assert_eq!(apply_taskbar_y_offset(900, 50), 924);
    }
}
