use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, GWL_EXSTYLE, SM_CXSCREEN, SM_CYSCREEN, WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone, Copy)]
pub struct WindowBarrier {
    pub hwnd: isize,
    pub left: i32,
    pub right: i32,
    pub top: i32,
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
    if (ex & WS_EX_TOOLWINDOW) != 0 {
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
    if w >= 220 && h >= 140 && rc.top >= 48 {
        ctx.out.push(WindowBarrier {
            hwnd: hwnd as isize,
            left: rc.left,
            right: rc.right,
            top: rc.top,
        });
    }
    if ctx.out.len() >= 24 {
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
    pub oneshot_clip: Option<&'static str>,
    pub oneshot_timer: f32,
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
            roam_duration: 2.8,
            last_roam_mode: RoamMode::Idle,
            oneshot_clip: None,
            oneshot_timer: 0.0,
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

    #[allow(dead_code)]
    pub fn set_social_stance(&mut self, facing_left: bool, mode: RoamMode, dur: f32) {
        self.facing_left = facing_left;
        self.roam_mode = mode;
        self.roam_elapsed = 0.0;
        self.roam_duration = dur.max(0.1);
    }

    #[allow(dead_code)]
    pub fn set_oneshot(&mut self, clip: &'static str, dur: f32) {
        self.oneshot_clip = Some(clip);
        self.oneshot_timer = dur.max(0.05);
    }

    pub fn can_sit(&self, scr: &ScreenMetrics) -> bool {
        if self.airborne {
            return false;
        }
        self.standing_bar.is_some() || scr.taskbar_visible_bottom
    }

    fn contiguous_floor_span(scr: &ScreenMetrics) -> (i32, i32) {
        let (mut lo, mut hi) = (scr.work_left, scr.work_right);
        if !scr.multi_monitor || scr.monitor_count <= 1 {
            return (lo, hi);
        }
        for _ in 0..scr.monitor_count {
            for m in &scr.monitors[..scr.monitor_count] {
                if (m.bottom - scr.work_bottom).abs() <= 40 && m.right >= lo - 8 && m.left <= hi + 8 {
                    lo = lo.min(m.left);
                    hi = hi.max(m.right);
                }
            }
        }
        (lo, hi)
    }

    fn roam_x_bounds(&self, scr: &ScreenMetrics, win_w: i32, pet_w: i32) -> (f32, f32) {
        if let Some(b) = self.standing_bar {
            let half_pad = (win_w - pet_w) / 2;
            let lo = (b.left + 20 - half_pad) as f32;
            let hi = (b.right - 20 - win_w + half_pad).max(b.left + 20 - half_pad) as f32;
            (lo, hi)
        } else {
            let (lo, hi) = Self::contiguous_floor_span(scr);
            (lo as f32, (hi - win_w).max(lo) as f32)
        }
    }

    pub fn clamp_to_screen(&mut self, scr: &ScreenMetrics, win_w: i32, foot_off: i32) {
        let (span_lo, span_hi) = if self.airborne {
            (scr.work_left, scr.work_right)
        } else {
            Self::contiguous_floor_span(scr)
        };
        self.x = self.x.clamp(span_lo as f32, (span_hi - win_w).max(span_lo) as f32);
        if self.standing_hwnd != 0 {
            return;
        }
        let floor_y = (scr.work_bottom - foot_off) as f32;
        let min_y = (scr.work_top - 24) as f32;
        if self.y > floor_y {
            self.land_at(floor_y, None);
        } else if self.y < min_y {
            self.y = min_y;
            if self.vy < 0.0 {
                self.vy = 0.0;
            }
        }
    }

    fn pick_walk_direction(&mut self, min_x: f32, max_x: f32) -> RoamMode {
        let go_left = if self.x - min_x < 120.0 {
            false
        } else if max_x - self.x < 120.0 {
            true
        } else {
            self.next_rand_f32() < 0.5
        };
        self.facing_left = go_left;
        if go_left { RoamMode::WalkLeft } else { RoamMode::WalkRight }
    }

    fn select_roam_mode(&mut self, weights: [f32; 5], min_x: f32, max_x: f32) -> RoamMode {
        let [w_walk, w_idle, w_sit, w_sleep, w_int] = weights;
        let total = (w_walk + w_idle + w_sit + w_sleep + w_int).max(0.001);
        let mut r = self.next_rand_f32() * total;
        if r < w_walk {
            return self.pick_walk_direction(min_x, max_x);
        }
        r -= w_walk;
        if r < w_idle {
            return RoamMode::Idle;
        }
        r -= w_idle;
        if r < w_sit {
            return RoamMode::Sit;
        }
        r -= w_sit;
        if r < w_sleep { RoamMode::Sleep } else { RoamMode::Interact }
    }

    fn roam_duration_for(&mut self, mode: RoamMode) -> f32 {
        match mode {
            RoamMode::WalkLeft | RoamMode::WalkRight => 4.8 + self.next_rand_f32() * 4.4,
            RoamMode::Sit => 5.5 + self.next_rand_f32() * 6.5,
            RoamMode::Sleep => 7.0 + self.next_rand_f32() * 7.0,
            RoamMode::Interact => 2.2 + self.next_rand_f32() * 1.8,
            RoamMode::Idle => 3.0 + self.next_rand_f32() * 3.8,
        }
    }

    pub fn pick_next_roam(&mut self, scr: &ScreenMetrics, win_w: i32, pet_w: i32, phase: &str) {
        let can_sit = self.can_sit(scr);
        let (min_x, max_x) = self.roam_x_bounds(scr, win_w, pet_w);
        let can_walk = (max_x - min_x) > 56.0;

        // Context-weighted Markov probabilities (matches natural behavior from Python FreeRoam)
        let (mut w_walk, mut w_idle, mut w_sit, mut w_sleep, mut w_int) = match phase {
            "editing" | "running" => (0.34f32, 0.22, 0.14, 0.02, 0.28),
            "reading" | "searching" | "thinking" => (0.30, 0.28, 0.24, 0.04, 0.14),
            _ => (0.50, 0.22, 0.14, 0.06, 0.08),
        };
        if !can_walk {
            w_walk = 0.0;
        }
        if !can_sit {
            w_walk += (w_sit + w_sleep) * 0.55;
            w_idle += (w_sit + w_sleep) * 0.45;
            w_sit = 0.0;
            w_sleep = 0.0;
        }
        // Anti-streak damping so pet alternates naturally
        match self.last_roam_mode {
            RoamMode::WalkLeft | RoamMode::WalkRight => w_walk *= 0.65,
            RoamMode::Idle => w_idle *= 0.55,
            RoamMode::Sit => w_sit *= 0.45,
            RoamMode::Sleep => w_sleep *= 0.35,
            RoamMode::Interact => w_int *= 0.45,
        }

        let mode = self.select_roam_mode([w_walk, w_idle, w_sit, w_sleep, w_int], min_x, max_x);
        self.last_roam_mode = self.roam_mode;
        self.roam_mode = mode;
        self.roam_elapsed = 0.0;
        self.roam_duration = self.roam_duration_for(mode);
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

    fn find_landing_barrier(
        barriers: &[WindowBarrier],
        cx: f32,
        edge_margin: f32,
        prev_foot_y: f32,
        new_foot_y: f32,
    ) -> Option<WindowBarrier> {
        let mut landed: Option<WindowBarrier> = None;
        for b in barriers {
            if cx < (b.left as f32 + edge_margin) || cx > (b.right as f32 - edge_margin) {
                continue;
            }
            let top_f = b.top as f32;
            if prev_foot_y <= top_f + 12.0
                && new_foot_y >= top_f - 4.0
                && landed.is_none_or(|lb| b.top < lb.top)
            {
                landed = Some(*b);
            }
        }
        landed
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
        if self.just_landed_impact >= 160.0 {
            self.oneshot_clip = Some("interact");
            self.oneshot_timer = 1.2;
        }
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

        // Smoothstep ease-in / ease-out over 0.42s for natural walking starts & stops
        let ease_t = 0.42f32;
        let rem = (self.roam_duration - self.roam_elapsed).max(0.0);
        let ramp = (self.roam_elapsed / ease_t).min(rem / ease_t).clamp(0.0, 1.0);
        let smooth = ramp * ramp * (3.0 - 2.0 * ramp);
        let speed = 68.0 * smooth;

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
                self.oneshot_clip = None;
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

    pub fn active_clip(&self, is_grabbed: bool, has_grab: bool, has_fall: bool, static_idle: bool) -> &'static str {
        if is_grabbed {
            return if has_grab { "grab" } else { "interact" };
        }
        if self.airborne {
            return if has_fall { "fall" } else { "idle" };
        }
        if let Some(c) = self.oneshot_clip {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_scr(left: i32, top: i32, right: i32, bottom: i32, monitors: &[(i32, i32, i32)]) -> ScreenMetrics {
        let mut arr = [MonitorWork::default(); 8];
        for (i, &(l, r, b)) in monitors.iter().take(8).enumerate() {
            arr[i] = MonitorWork { left: l, right: r, bottom: b };
        }
        ScreenMetrics {
            work_left: left,
            work_top: top,
            work_right: right,
            work_bottom: bottom,
            taskbar_visible_bottom: true,
            multi_monitor: true,
            monitors: arr,
            monitor_count: monitors.len().min(8),
        }
    }

    #[test]
    fn test_contiguous_span_skips_misaligned_floor_monitor() {
        let scr_aligned = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032), (1920, 3840, 1040)]);
        assert_eq!(PetPhysics::contiguous_floor_span(&scr_aligned), (0, 3840));

        let scr_offset = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032), (1920, 3840, 720)]);
        assert_eq!(PetPhysics::contiguous_floor_span(&scr_offset), (0, 1920));
    }

    #[test]
    fn test_clamp_to_screen_supports_negative_top_monitor() {
        let scr_top = mk_scr(0, -1080, 1920, -40, &[(0, 1920, -40)]);
        let mut phys = PetPhysics::new(-50.0, 200.0);
        phys.airborne = true;
        phys.clamp_to_screen(&scr_top, 340, 240);
        assert_eq!(phys.x, 0.0);
        assert_eq!(phys.y, (-40 - 240) as f32);
        assert!(!phys.airborne);

        let mut phys_high = PetPhysics::new(400.0, -1300.0);
        phys_high.airborne = true;
        phys_high.clamp_to_screen(&scr_top, 340, 240);
        assert_eq!(phys_high.y, (-1080 - 24) as f32);
    }

    #[test]
    fn test_pause_walk_stops_walking_immediately() {
        let mut phys = PetPhysics::new(300.0, 700.0);
        phys.roam_mode = RoamMode::WalkRight;
        phys.pause_walk();
        assert!(matches!(phys.roam_mode, RoamMode::Idle));
        assert_eq!(phys.active_clip(false, true, true, false), "idle");
    }

    #[test]
    fn test_just_landed_flag_sets_on_land_and_resets_next_step() {
        let scr = mk_scr(0, 0, 1920, 1032, &[(0, 1920, 1032)]);
        let mut phys = PetPhysics::new(400.0, 788.0);
        phys.airborne = true;
        phys.vy = 220.0;
        assert!(!phys.just_landed);

        let ctx = StepCtx {
            dt: 0.05,
            win_w: 340,
            pet_w: 220,
            foot_offset: 240,
            floor_win_y: 1032 - 240,
            scr: &scr,
            barriers: &[],
            free_roam: true,
            window_physics: true,
            is_grabbed: false,
            phase: "idle",
        };
        phys.step(&ctx);
        assert!(phys.just_landed);
        assert!(!phys.airborne);

        phys.step(&ctx);
        assert!(!phys.just_landed);
    }

    #[test]
    fn test_social_helpers_stance_and_oneshot() {
        let mut phys = PetPhysics::new(400.0, 792.0);
        phys.set_social_stance(false, RoamMode::Sit, 12.0);
        assert!(!phys.facing_left);
        assert_eq!(phys.roam_mode, RoamMode::Sit);
        assert_eq!(phys.roam_duration, 12.0);

        phys.set_oneshot("special", 2.0);
        assert_eq!(phys.active_clip(false, true, true, false), "special");
    }
}
