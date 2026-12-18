use std::collections::VecDeque;

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};

/// Inclusive bounds (`min` + `rand * spread`) for autonomous roam state durations.
#[derive(Debug, Clone, Copy)]
pub struct DurationRange {
    pub min_sec: f32,
    pub spread_sec: f32,
}

impl DurationRange {
    pub const fn new(min_sec: f32, spread_sec: f32) -> Self {
        Self { min_sec, spread_sec }
    }

    pub fn sample(self, rand01: f32) -> f32 {
        self.min_sec + rand01 * self.spread_sec
    }
}

/// Markov weight distribution for autonomous free-roam (`walk`, `idle`, `sit`, `sleep`, `interact`).
#[derive(Debug, Clone, Copy)]
pub struct RoamPhaseWeights {
    pub walk: f32,
    pub idle: f32,
    pub sit: f32,
    pub sleep: f32,
    pub interact: f32,
}

impl RoamPhaseWeights {
    pub fn for_phase(phase: &str) -> Self {
        match phase {
            "editing" | "running" => ROAM_WEIGHTS_ACTIVE_WORK,
            "reading" | "searching" | "thinking" => ROAM_WEIGHTS_THINKING,
            _ => ROAM_WEIGHTS_IDLE,
        }
    }

    pub const fn as_array(self) -> [f32; 5] {
        [self.walk, self.idle, self.sit, self.sleep, self.interact]
    }
}

pub const CLICK_STREAK_WINDOW_SECS: f32 = 3.5;
pub const CLICK_STREAK_ESCALATE_THRESHOLD: u32 = 4;

pub const ROAM_INITIAL_DURATION_SECS: f32 = 2.8;
pub const ROAM_DURATION_WALK: DurationRange = DurationRange::new(3.5, 3.5);
pub const ROAM_DURATION_SIT: DurationRange = DurationRange::new(10.0, 6.0);
pub const ROAM_DURATION_SLEEP: DurationRange = DurationRange::new(11.0, 7.0);
pub const ROAM_DURATION_INTERACT: DurationRange = DurationRange::new(2.6, 2.0);
pub const ROAM_DURATION_IDLE: DurationRange = DurationRange::new(2.4, 2.8);

pub const ROAM_WEIGHTS_ACTIVE_WORK: RoamPhaseWeights = RoamPhaseWeights {
    walk: 0.24,
    idle: 0.16,
    sit: 0.16,
    sleep: 0.06,
    interact: 0.38,
};
pub const ROAM_WEIGHTS_THINKING: RoamPhaseWeights = RoamPhaseWeights {
    walk: 0.22,
    idle: 0.19,
    sit: 0.24,
    sleep: 0.09,
    interact: 0.26,
};
pub const ROAM_WEIGHTS_IDLE: RoamPhaseWeights = RoamPhaseWeights {
    walk: 0.30,
    idle: 0.20,
    sit: 0.20,
    sleep: 0.13,
    interact: 0.17,
};

const STREAK_DAMP_WALK: f32 = 0.55;
const STREAK_DAMP_IDLE: f32 = 0.55;
const STREAK_DAMP_SIT: f32 = 0.65;
const STREAK_DAMP_SLEEP: f32 = 0.60;
const STREAK_DAMP_INTERACT: f32 = 0.65;

const WALK_TURN_MARGIN_PX: f32 = 120.0;
const WALK_MIN_SPAN_PX: f32 = 56.0;
const WALK_EASE_SECS: f32 = 0.42;
const WALK_SPEED_PX_SEC: f32 = crate::core::constants::PET_WALK_SPEED_PX_SEC;
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, GWL_EXSTYLE, SM_CXSCREEN, SM_CYSCREEN, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT,
};

#[derive(Debug, Clone, Copy)]
pub struct WindowBarrier {
    pub hwnd: isize,
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MonitorWork {
    pub left: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct ScreenMetrics {
    pub work_left: i32,
    pub work_top: i32,
    pub work_right: i32,
    pub work_bottom: i32,
    pub taskbar_visible_bottom: bool,
    pub multi_monitor: bool,
    pub monitors: [MonitorWork; 8],
    pub monitor_count: usize,
}

impl ScreenMetrics {
    pub fn contains_point(&self, cx: i32, cy: i32) -> bool {
        cx >= self.work_left && cx < self.work_right && cy >= self.work_top && cy < self.work_bottom
    }
}

struct MonEnumAcc {
    monitors: [MonitorWork; 8],
    count: usize,
}

unsafe extern "system" fn mon_enum_proc(hmon: HMONITOR, _hdc: HDC, lprc: *mut RECT, lparam: LPARAM) -> BOOL {
    let acc = &mut *(lparam as *mut MonEnumAcc);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let rc = if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
        mi.rcWork
    } else if !lprc.is_null() {
        *lprc
    } else {
        return 1;
    };
    if acc.count < acc.monitors.len() {
        acc.monitors[acc.count] = MonitorWork {
            left: rc.left,
            right: rc.right,
            bottom: rc.bottom,
        };
        acc.count += 1;
    }
    1
}

unsafe fn query_primary_work_rect(pt: POINT) -> (i32, i32, i32, i32, i32) {
    let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
        return (
            mi.rcWork.left,
            mi.rcWork.top,
            mi.rcWork.right,
            mi.rcWork.bottom,
            mi.rcMonitor.bottom,
        );
    }
    let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
    let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
    (0, 0, sw, sh, sh)
}

pub fn query_screen_metrics(center_x: i32, center_y: i32, multi_monitor: bool) -> ScreenMetrics {
    unsafe {
        let pt = POINT { x: center_x, y: center_y };
        let (work_left, work_top, work_right, work_bottom, mon_bottom) = query_primary_work_rect(pt);

        let mut acc = MonEnumAcc {
            monitors: [MonitorWork::default(); 8],
            count: 0,
        };
        if multi_monitor {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(mon_enum_proc),
                &mut acc as *mut _ as LPARAM,
            );
        }
        if acc.count == 0 {
            acc.monitors[0] = MonitorWork { left: work_left, right: work_right, bottom: work_bottom };
            acc.count = 1;
        }

        let mut abd: APPBARDATA = std::mem::zeroed();
        abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd);
        let autohide = (state as u32 & ABS_AUTOHIDE) != 0;
        let taskbar_visible_bottom = !autohide && (mon_bottom - work_bottom) >= 12;

        ScreenMetrics {
            work_left,
            work_top,
            work_right,
            work_bottom,
            taskbar_visible_bottom,
            multi_monitor,
            monitors: acc.monitors,
            monitor_count: acc.count,
        }
    }
}

struct EnumCtx {
    self_hwnd: HWND,
    out: Vec<WindowBarrier>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumCtx);
    if hwnd == ctx.self_hwnd {
        return 1;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == std::process::id() {
        return 1;
    }
    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
        return 1;
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & (WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT)) != 0 {
        return 1;
    }
    let mut cloaked: u32 = 0;
    let _ = DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED as u32,
        &mut cloaked as *mut _ as *mut _,
        std::mem::size_of::<u32>() as u32,
    );
    if cloaked != 0 {
        return 1;
    }
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS as u32,
        &mut rc as *mut _ as *mut _,
        std::mem::size_of::<RECT>() as u32,
    );
    if hr != 0 && GetWindowRect(hwnd, &mut rc) == 0 {
        return 1;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let mon_top = {
        let mid = POINT {
            x: rc.left + w / 2,
            y: rc.top + h / 2,
        };
        let hmon = MonitorFromPoint(mid, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
            mi.rcWork.top
        } else {
            0
        }
    };
    if w >= 220 && h >= 140 && rc.top >= mon_top + 24 {
        ctx.out.push(WindowBarrier {
            hwnd: hwnd as isize,
            left: rc.left,
            right: rc.right,
            top: rc.top,
            bottom: rc.bottom,
        });
    }
    if ctx.out.len() >= 48 {
        return 0;
    }
    1
}

pub fn enumerate_window_barriers(self_hwnd: HWND) -> Vec<WindowBarrier> {
    let mut ctx = EnumCtx {
        self_hwnd,
        out: Vec::with_capacity(16),
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut _ as LPARAM);
    }
    ctx.out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoamMode {
    Idle,
    WalkLeft,
    WalkRight,
    Sit,
    Sleep,
    Interact,
}

pub struct StepCtx<'a> {
    pub dt: f32,
    pub win_w: i32,
    pub pet_w: i32,
    pub foot_offset: i32,
    pub floor_win_y: i32,
    pub scr: &'a ScreenMetrics,
    pub barriers: &'a [WindowBarrier],
    pub free_roam: bool,
    pub window_physics: bool,
    pub is_grabbed: bool,
    pub phase: &'a str,
}

pub struct PetPhysics {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub airborne: bool,
    pub altitude: f32,
    pub facing_left: bool,
    pub standing_hwnd: isize,
    pub standing_bar: Option<WindowBarrier>,
    pub roam_mode: RoamMode,
    pub roam_elapsed: f32,
    pub roam_duration: f32,
    pub last_roam_mode: RoamMode,
    pub oneshot_clip: Option<String>,
    pub oneshot_timer: f32,
    pub oneshot_queue: VecDeque<(String, f32)>,
    pub oneshot_seq: u64,
    pub just_landed: bool,
    pub just_landed_impact: f32,
    pub rng_state: u64,
}

impl PetPhysics {
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            airborne: false,
            altitude: 0.0,
            facing_left: false,
            standing_hwnd: 0,
            standing_bar: None,
            roam_mode: RoamMode::Idle,
            roam_elapsed: 0.0,
            roam_duration: ROAM_INITIAL_DURATION_SECS,
            last_roam_mode: RoamMode::Idle,
            oneshot_clip: None,
            oneshot_timer: 0.0,
            oneshot_queue: VecDeque::new(),
            oneshot_seq: 0,
            just_landed: false,
            just_landed_impact: 0.0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn next_rand_f32(&mut self) -> f32 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40;
        (v as f32) / ((1u64 << 24) as f32)
    }

    pub fn pause_walk(&mut self) {
        if matches!(self.roam_mode, RoamMode::WalkLeft | RoamMode::WalkRight) {
            self.roam_mode = RoamMode::Idle;
            self.roam_elapsed = 0.0;
        }
    }

    pub fn ensure_walking(&mut self, scr: &ScreenMetrics, win_w: i32, pet_w: i32) {
        let (min_x, max_x) = self.roam_x_bounds(scr, win_w, pet_w);
        if (max_x - min_x) < 4.0 {
            self.pause_walk();
            return;
        }
        if !matches!(self.roam_mode, RoamMode::WalkLeft | RoamMode::WalkRight) {
            self.roam_mode = self.pick_walk_direction(min_x, max_x);
            self.roam_elapsed = 0.0;
            self.roam_duration = self.roam_duration_for(self.roam_mode);
        }
    }

    pub fn set_social_stance(&mut self, facing_left: bool, mode: RoamMode, dur: f32) {
        self.facing_left = facing_left;
        self.roam_mode = mode;
        self.roam_elapsed = 0.0;
        self.roam_duration = dur.max(0.1);
    }

    pub fn set_oneshot(&mut self, clip: impl Into<String>, dur: f32) {
        self.oneshot_queue.clear();
        self.oneshot_clip = Some(clip.into());
        self.oneshot_timer = dur.max(0.05);
        self.oneshot_seq = self.oneshot_seq.wrapping_add(1).max(1);
    }

    pub fn queue_oneshot(&mut self, clip: impl Into<String>, dur: f32) {
        let clip_s = clip.into();
        if self.oneshot_clip.is_none() {
            self.set_oneshot(clip_s, dur);
        } else {
            self.oneshot_queue.push_back((clip_s, dur.max(0.05)));
        }
    }

    pub fn set_oneshot_sequence(&mut self, clips: impl IntoIterator<Item = (String, f32)>) {
        self.clear_oneshot();
        for (clip, dur) in clips {
            self.queue_oneshot(clip, dur);
        }
    }

    pub fn clear_oneshot(&mut self) {
        self.oneshot_clip = None;
        self.oneshot_queue.clear();
        self.oneshot_timer = 0.0;
    }

    pub fn can_sit(&self, _scr: &ScreenMetrics) -> bool {
        !self.airborne
    }
    fn clear_standing(&mut self) {
        self.standing_hwnd = 0;
        self.standing_bar = None;
        self.airborne = true;
    }

    fn update_standing_support(&mut self, ctx: &StepCtx<'_>) {
        if self.standing_hwnd == 0 {
            return;
        }
        if !ctx.window_physics {
            self.clear_standing();
            return;
        }
        let edge_margin = (ctx.pet_w as f32 * 0.24).max(36.0);
        let center_x = self.x + (ctx.win_w as f32) * 0.5;
        let valid = ctx.barriers.iter().find(|b| b.hwnd == self.standing_hwnd).filter(|b| {
            center_x >= (b.left as f32 + edge_margin) && center_x <= (b.right as f32 - edge_margin)
        });
        if let Some(b) = valid {
            self.standing_bar = Some(*b);
            self.y = (b.top - ctx.foot_offset) as f32;
            self.vy = 0.0;
            self.airborne = false;
            self.altitude = 0.0;
        } else {
            self.clear_standing();
        }
    }

    fn is_barrier_occluded(barriers: &[WindowBarrier], idx: usize, cx: f32) -> bool {
        let cand = barriers[idx];
        barriers[..idx].iter().any(|front| {
            cx >= front.left as f32
                && cx <= front.right as f32
                && front.top <= cand.top
                && front.bottom > cand.top
        })
    }

    fn find_landing_barrier(
        barriers: &[WindowBarrier],
        cx: f32,
        edge_margin: f32,
        prev_foot_y: f32,
        new_foot_y: f32,
    ) -> Option<WindowBarrier> {
        let mut landed: Option<WindowBarrier> = None;
        for (idx, b) in barriers.iter().enumerate() {
            if cx < (b.left as f32 + edge_margin) || cx > (b.right as f32 - edge_margin) {
                continue;
            }
            if Self::is_barrier_occluded(barriers, idx, cx) {
                continue;
            }
            let top_f = b.top as f32;
            if prev_foot_y <= top_f + 18.0
                && new_foot_y >= top_f - 4.0
                && landed.is_none_or(|lb| b.top < lb.top)
            {
                landed = Some(*b);
            }
        }
        landed
    }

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
            if cx < (b.left as f32 + edge_margin) || cx > (b.right as f32 - edge_margin) {
                continue;
            }
            if Self::is_barrier_occluded(barriers, idx, cx) {
                continue;
            }
            let top_f = b.top as f32;
            if foot_y >= top_f - 10.0
                && foot_y <= top_f + 46.0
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

    fn land_at(&mut self, y: f32, bar: Option<WindowBarrier>) {
        self.just_landed = true;
        self.just_landed_impact = self.vy;
        self.y = y;
        self.vx = 0.0;
        self.vy = 0.0;
        self.airborne = false;
        self.altitude = 0.0;
        self.standing_hwnd = bar.map_or(0, |b| b.hwnd);
        self.standing_bar = bar;
    }

    fn step_airborne(&mut self, ctx: &StepCtx<'_>) {
        let floor_y = ctx.floor_win_y as f32;
        let edge_margin = (ctx.pet_w as f32 * 0.24).max(36.0);
        self.airborne = true;
        let prev_foot_y = self.y + ctx.foot_offset as f32;
        self.vy = (self.vy + 1480.0 * ctx.dt).min(980.0);
        self.vx *= (1.0 - 2.4 * ctx.dt).max(0.0);
        self.x = (self.x + self.vx * ctx.dt)
            .clamp(ctx.scr.work_left as f32, (ctx.scr.work_right - ctx.win_w).max(ctx.scr.work_left) as f32);
        self.y += self.vy * ctx.dt;
        let new_foot_y = self.y + ctx.foot_offset as f32;
        let cx = self.x + (ctx.win_w as f32) * 0.5;

        if ctx.window_physics && self.vy >= 0.0 {
            if let Some(b) = Self::find_landing_barrier(ctx.barriers, cx, edge_margin, prev_foot_y, new_foot_y) {
                self.land_at((b.top - ctx.foot_offset) as f32, Some(b));
                return;
            }
        }

        if self.y >= floor_y {
            self.land_at(floor_y, None);
        } else {
            self.altitude = (floor_y - self.y).max(0.0);
        }
    }

    fn step_roam(&mut self, ctx: &StepCtx<'_>) {
        self.altitude = 0.0;
        if matches!(self.roam_mode, RoamMode::Sit | RoamMode::Sleep) && !self.can_sit(ctx.scr) {
            self.roam_mode = RoamMode::Idle;
        }
        if !ctx.free_roam || self.oneshot_clip.is_some() {
            return;
        }

        self.roam_elapsed += ctx.dt;
        if self.roam_elapsed >= self.roam_duration {
            self.pick_next_roam(ctx.scr, ctx.win_w, ctx.pet_w, ctx.phase);
        }

        let (min_x, max_x) = self.roam_x_bounds(ctx.scr, ctx.win_w, ctx.pet_w);
        if matches!(self.roam_mode, RoamMode::WalkLeft | RoamMode::WalkRight) && (max_x - min_x) < 4.0 {
            self.roam_mode = RoamMode::Idle;
            self.roam_elapsed = 0.0;
            return;
        }

        // Smoothstep ease-in / ease-out over WALK_EASE_SECS for natural walking starts & stops
        let rem = (self.roam_duration - self.roam_elapsed).max(0.0);
        let ramp = (self.roam_elapsed / WALK_EASE_SECS)
            .min(rem / WALK_EASE_SECS)
            .clamp(0.0, 1.0);
        let smooth = ramp * ramp * (3.0 - 2.0 * ramp);
        let speed = WALK_SPEED_PX_SEC * smooth;

        match self.roam_mode {
            RoamMode::WalkLeft => {
                self.facing_left = true;
                self.x -= speed * ctx.dt;
                if self.x <= min_x {
                    self.x = min_x;
                    self.roam_mode = RoamMode::WalkRight;
                    self.facing_left = false;
                }
            }
            RoamMode::WalkRight => {
                self.facing_left = false;
                self.x += speed * ctx.dt;
                if self.x >= max_x {
                    self.x = max_x;
                    self.roam_mode = RoamMode::WalkLeft;
                    self.facing_left = true;
                }
            }
            _ => {}
        }
    }

    pub fn step(&mut self, ctx: &StepCtx<'_>) {
        self.just_landed = false;
        self.just_landed_impact = 0.0;
        if self.oneshot_timer > 0.0 {
            self.oneshot_timer = (self.oneshot_timer - ctx.dt).max(0.0);
            if self.oneshot_timer <= 0.0 {
                if let Some((next_c, next_d)) = self.oneshot_queue.pop_front() {
                    self.oneshot_clip = Some(next_c);
                    self.oneshot_timer = next_d.max(0.05);
                    self.oneshot_seq = self.oneshot_seq.wrapping_add(1).max(1);
                } else {
                    self.oneshot_clip = None;
                }
            }
        }
        if ctx.is_grabbed {
            self.airborne = true;
            self.standing_hwnd = 0;
            self.standing_bar = None;
            self.altitude = ((ctx.floor_win_y as f32) - self.y).max(0.0);
            return;
        }

        self.update_standing_support(ctx);

        let floor_y = ctx.floor_win_y as f32;
        if self.airborne || (self.standing_hwnd == 0 && (self.y - floor_y).abs() > 2.0) {
            self.step_airborne(ctx);
            return;
        }

        self.step_roam(ctx);
    }

    pub fn active_clip(&self, is_grabbed: bool, has_grab: bool, has_fall: bool, static_idle: bool) -> &str {
        if is_grabbed {
            return if has_grab { "grab" } else { "interact" };
        }
        if self.airborne {
            return if has_fall { "fall" } else { "idle" };
        }
        if let Some(c) = self.oneshot_clip.as_deref() {
            return c;
        }
        if static_idle {
            return "idle";
        }
        match self.roam_mode {
            RoamMode::WalkLeft | RoamMode::WalkRight => "move",
            RoamMode::Sit => "sit",
            RoamMode::Sleep => "sleep",
            RoamMode::Interact => "interact",
            RoamMode::Idle => "idle",
        }
    }
}

mod roam;
#[cfg(test)]
mod tests;
