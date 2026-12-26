use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Once;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_MENU,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowLongW, GetWindowRect, LoadCursorW, RegisterClassW, SetWindowLongPtrW, SetWindowLongW,
    SetWindowPos, ShowWindow, CS_DBLCLKS, GWL_EXSTYLE, GWLP_USERDATA, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
    WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use super::render::{render_companion_frame, status_rgb, CachedBadge, SlotRenderCtx};
use super::CompanionInteraction;
use crate::core::constants::{
    COMPANION_MAX_SIZE_PX, DRAG_THROW_MAX_VEL_PX_SEC, MIN_DESKTOP_SIZE_PX, PET_HEIGHT_ASPECT_RATIO,
};
use crate::core::persona::{ParticleKind, PersonaStore, ReactionParticle};
use crate::core::settings::PetSettings;
use crate::engine::social_director::ActorDirective;
use crate::engine::physics::{PetPhysics, ScreenMetrics};
use crate::engine::poses::CustomPoseStore;
use crate::engine::spine::{list_cached_rig_keys, SpinePlayer};
use crate::engine::PetPlayer;
use crate::platform::gfx::{compute_visible_vbounds, wide_null, DibSurface, GdiTextMask};

static REGISTER_CLASS_ONCE: Once = Once::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompanionRole {
    Pinned,
    Swarm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DesiredSlot {
    pub slot_key: String,
    pub pet_id: String,
    pub role: CompanionRole,
    pub badge_label: String,
    pub swarm_status: String,
}

pub(super) fn phase_for_swarm_status(status: &str) -> &'static str {
    match status {
        "coding" | "editing" | "running" => "editing",
        "thinking" | "reading" | "searching" => "thinking",
        _ => "idle",
    }
}

pub(super) fn is_active_swarm_status(status: &str) -> bool {
    matches!(status, "thinking" | "coding" | "running" | "waiting")
}

pub(super) struct CompanionInputState {
    pub dragging: bool,
    pub drag_moved: bool,
    pub drag_off_x: i32,
    pub drag_off_y: i32,
    pub press_cursor: POINT,
    pub last_cursor: POINT,
    pub last_cursor_t: Instant,
    pub press_at: Instant,
    pub drag_vx: f32,
    pub drag_vy: f32,
    pub win_x: i32,
    pub win_y: i32,
    pub has_moved_pos: bool,
    pub pending_release: Option<(bool, i32, i32, f32, f32)>,
    pub pending_clicks: u64,
}

impl CompanionInputState {
    pub(super) fn new(x: i32, y: i32) -> Self {
        let now = Instant::now();
        Self {
            dragging: false, drag_moved: false, drag_off_x: 0, drag_off_y: 0,
            press_cursor: POINT { x: 0, y: 0 }, last_cursor: POINT { x: 0, y: 0 },
            last_cursor_t: now, press_at: now, drag_vx: 0.0, drag_vy: 0.0,
            win_x: x, win_y: y, has_moved_pos: false, pending_release: None, pending_clicks: 0,
        }
    }
}

unsafe extern "system" fn companion_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CompanionInputState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        WM_LBUTTONDOWN => {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut rc);
            {
                let st = &mut *ptr;
                st.dragging = true;
                st.drag_moved = false;
                st.press_cursor = cur;
                st.last_cursor = cur;
                st.last_cursor_t = Instant::now();
                st.press_at = st.last_cursor_t;
                st.drag_off_x = cur.x - rc.left;
                st.drag_off_y = cur.y - rc.top;
                st.drag_vx = 0.0;
                st.drag_vy = 0.0;
            }
            SetCapture(hwnd);
            return 0;
        }
        WM_MOUSEMOVE if (*ptr).dragging => {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            let (wx, wy) = {
                let st = &mut *ptr;
                if (cur.x - st.press_cursor.x).abs() + (cur.y - st.press_cursor.y).abs() > 5 {
                    st.drag_moved = true;
                }
                let now = Instant::now();
                let dt = now.duration_since(st.last_cursor_t).as_secs_f32().max(0.004);
                st.drag_vx = st.drag_vx * 0.5 + ((cur.x - st.last_cursor.x) as f32 / dt) * 0.5;
                st.drag_vy = st.drag_vy * 0.5 + ((cur.y - st.last_cursor.y) as f32 / dt) * 0.5;
                st.last_cursor = cur;
                st.last_cursor_t = now;
                st.win_x = cur.x - st.drag_off_x;
                st.win_y = cur.y - st.drag_off_y;
                st.has_moved_pos = true;
                (st.win_x, st.win_y)
            };
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                wx,
                wy,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
            return 0;
        }
        WM_CAPTURECHANGED if (*ptr).dragging => {
            let st = &mut *ptr;
            st.dragging = false;
            st.drag_moved = false;
            return 0;
        }
        WM_LBUTTONUP if (*ptr).dragging => {
            {
                let st = &mut *ptr;
                let was_drag = st.drag_moved || st.press_at.elapsed().as_secs_f32() >= 0.18;
                st.dragging = false;
                st.drag_moved = false;
                if was_drag {
                    st.pending_release = Some((
                        true,
                        st.win_x,
                        st.win_y,
                        st.drag_vx.clamp(-DRAG_THROW_MAX_VEL_PX_SEC, DRAG_THROW_MAX_VEL_PX_SEC),
                        st.drag_vy.clamp(-DRAG_THROW_MAX_VEL_PX_SEC, DRAG_THROW_MAX_VEL_PX_SEC),
                    ));
                } else {
                    st.pending_clicks += 1;
                    st.pending_release = Some((false, st.win_x, st.win_y, 0.0, 0.0));
                }
            }
            ReleaseCapture();
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_companion_window_class(hinstance: HINSTANCE) -> Vec<u16> {
    let cls_name = wide_null("RustDesktopPetCompanion");
    REGISTER_CLASS_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(companion_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);
    });
    cls_name
}

pub(super) struct CompanionSlot {
    pub slot_key: String,
    pub pet_id: String,
    pub role: CompanionRole,
    pub badge_label: String,
    pub swarm_status: String,
    pub needs_load: bool,
    pub hwnd: HWND,
    pub input: Box<CompanionInputState>,
    pub player: PetPlayer,
    pub phys: PetPhysics,
    pub surface: DibSurface,
    pub canvas_rgba: Vec<u8>,
    pub sprite_rgba: Vec<u8>,
    pub pet_size: i32,
    pub pet_h: i32,
    pub win_w: i32,
    pub win_h: i32,
    pub particles: Vec<ReactionParticle>,
    pub click_streak: u32,
    pub last_click_at: Option<Instant>,
    pub visible_now: bool,
    pub topmost_now: bool,
    pub ghost_now: bool,
    pub hover_translucent_now: bool,
    pub companion_scale: u8,
    pub capture_excluded_now: bool,
    pub cached_badge: Option<CachedBadge>,
    pub cached_scr: ScreenMetrics,
    pub scr_tick: u32,
    pub last_head_screen_y: i32,
    pub social_dir: Option<ActorDirective>,
    pub static_render_sig: Option<u64>,
    pub static_head_offset_y: i32,
    pub handoff: Option<super::handoff::SwarmHandoff>,
    pub bubble_was_visible: bool,
    pub pair_highlight: bool,
}

impl CompanionSlot {
    pub(super) fn create(
        hinstance: HINSTANCE,
        d: DesiredSlot,
        settings: &PetSettings,
        scr: ScreenMetrics,
        spawn_seq: usize,
    ) -> Self {
        let companion_scale = settings.companion_scale.clamp(75, 100);
        let (ps, ph, ww, wh) = Self::compute_dims_scaled(settings.desktop_size, companion_scale);
        let offset_x = ((spawn_seq.wrapping_sub(1) % 4) as i32) * 86 + 120;
        let max_x = (scr.work_right - ww).max(scr.work_left);
        let init_x = (scr.work_left + offset_x).clamp(scr.work_left, max_x) as f32;
        let init_y = (scr.work_bottom - wh - 120).max(scr.work_top) as f32;

        let mut input = Box::new(CompanionInputState::new(init_x as i32, init_y as i32));
        let input_ptr: *mut CompanionInputState = &mut *input;
        let cls_name = ensure_companion_window_class(hinstance);
        let title = wide_null("Rust Pet Companion");
        let ex_style = WS_EX_LAYERED
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | if settings.always_on_top { WS_EX_TOPMOST } else { 0 };
        let hwnd = unsafe {
            let h = CreateWindowExW(
                ex_style, cls_name.as_ptr(), title.as_ptr(), WS_POPUP,
                init_x as i32, init_y as i32, ww, wh,
                std::ptr::null_mut(), std::ptr::null_mut(), hinstance, std::ptr::null(),
            );
            if !h.is_null() {
                SetWindowLongPtrW(h, GWLP_USERDATA, input_ptr as isize);
            }
            h
        };

        let mut phys = PetPhysics::new(init_x, init_y);
        phys.rng_state = 0x517C_C1B7_2722_0A95 ^ (spawn_seq as u64).wrapping_mul(0x9E37_79B9);
        phys.roam_duration = 0.4 + ((spawn_seq % 4) as f32) * 0.55;
        Self {
            slot_key: d.slot_key, pet_id: d.pet_id, role: d.role,
            badge_label: d.badge_label, swarm_status: d.swarm_status,
            needs_load: true, hwnd, input, player: PetPlayer::None, phys,
            surface: DibSurface::new(ww, wh),
            canvas_rgba: vec![0u8; (ww as usize) * (wh as usize) * 4],
            sprite_rgba: Vec::new(), pet_size: ps, pet_h: ph, win_w: ww, win_h: wh,
            particles: Vec::new(), click_streak: 0, last_click_at: None,
            visible_now: false, topmost_now: false, ghost_now: false, hover_translucent_now: false,
            companion_scale, capture_excluded_now: false,
            cached_badge: None, cached_scr: scr, scr_tick: 0,
            last_head_screen_y: init_y as i32 + 24,
            social_dir: None,
            static_render_sig: None,
            static_head_offset_y: 24,
            handoff: None,
            bubble_was_visible: false,
            pair_highlight: false,
        }
    }

    #[cfg(test)]
    pub(super) fn compute_dims(desktop_size: i32) -> (i32, i32, i32, i32) {
        Self::compute_dims_scaled(desktop_size, 100)
    }

    pub(super) fn compute_dims_scaled(desktop_size: i32, scale_pct: u8) -> (i32, i32, i32, i32) {
        let scaled = ((desktop_size as f32) * (scale_pct.clamp(75, 100) as f32) / 100.0).round() as i32;
        let ps = scaled.clamp(MIN_DESKTOP_SIZE_PX, COMPANION_MAX_SIZE_PX);
        let ph = ((ps as f32) * PET_HEIGHT_ASPECT_RATIO).round() as i32;
        let ww = ((ps as f32) * 1.95).round().max((ps + 96) as f32) as i32;
        let wh = ((ph as f32) * 1.40).round() as i32 + 48;
        (ps, ph, ww.max(200), wh)
    }

    pub(super) fn foot_offset(&self) -> i32 {
        self.win_h - 14
    }

    pub(super) fn resize_if_needed(&mut self, desktop_size: i32, work_top: i32) {
        let (ps, ph, ww, wh) = Self::compute_dims_scaled(desktop_size, self.companion_scale);
        if ps == self.pet_size && ww == self.win_w && wh == self.win_h {
            return;
        }
        self.static_render_sig = None;
        let old_h = self.win_h;
        (self.pet_size, self.pet_h, self.win_w, self.win_h) = (ps, ph, ww, wh);
        self.phys.y = (self.phys.y - (wh - old_h) as f32).max(work_top as f32);
        self.surface = DibSurface::new(ww, wh);
        self.canvas_rgba.resize((ww as usize) * (wh as usize) * 4, 0);
        unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                self.phys.x.round() as i32,
                self.phys.y.round() as i32,
                ww,
                wh,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }

    fn load_primary_player(&self, rig_cache: &Path, poses: &CustomPoseStore) -> Option<PetPlayer> {
        let p = PetPlayer::load_by_id(&self.pet_id, rig_cache, poses);
        (!matches!(p, PetPlayer::None)).then_some(p)
    }

    pub(super) fn ensure_player_loaded(&mut self, rig_cache: &Path, poses: &CustomPoseStore) {
        if !self.needs_load {
            return;
        }
        self.needs_load = false;
        self.player = self
            .load_primary_player(rig_cache, poses)
            .unwrap_or_else(|| load_fallback_spine(rig_cache, poses));
    }

    pub(super) fn sync_topmost_flag(&mut self, always_on_top: bool, force_topmost: bool) {
        let ex = unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 };
        let missing_top = always_on_top && (ex & WS_EX_TOPMOST) == 0;
        let stale_top = !always_on_top && (ex & WS_EX_TOPMOST) != 0;
        if always_on_top == self.topmost_now
            && !missing_top
            && !stale_top
            && !(always_on_top && force_topmost)
        {
            return;
        }
        self.topmost_now = always_on_top;
        let z = if always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            SetWindowPos(
                self.hwnd,
                z,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub(super) fn sync_window_flags(
        &mut self,
        visible: bool,
        always_on_top: bool,
        want_ghost: bool,
        force_topmost: bool,
    ) -> bool {
        let mut just_shown = false;
        if visible != self.visible_now {
            self.visible_now = visible;
            just_shown = visible;
            unsafe {
                ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
        if !visible {
            return false;
        }
        self.sync_topmost_flag(always_on_top, force_topmost || just_shown);
        if want_ghost != self.ghost_now {
            self.ghost_now = want_ghost;
            self.apply_transparent_style(self.ghost_now || self.hover_translucent_now);
        }
        true
    }

    pub(super) fn sync_capture_excluded(&mut self, exclude: bool) {
        if self.hwnd.is_null() || exclude == self.capture_excluded_now {
            return;
        }
        self.capture_excluded_now = exclude;
        crate::platform::desktop_ctl::capture::set_exclude_from_capture(self.hwnd, exclude);
    }

    pub(super) fn drain_input(
        &mut self,
        personas: &PersonaStore,
        interactions: &mut Vec<CompanionInteraction>,
    ) {
        if self.input.has_moved_pos {
            (self.phys.x, self.phys.y) = (self.input.win_x as f32, self.input.win_y as f32);
            self.phys.vx =
                self.input.drag_vx.clamp(-DRAG_THROW_MAX_VEL_PX_SEC, DRAG_THROW_MAX_VEL_PX_SEC);
            self.input.has_moved_pos = false;
        }
        if let Some((was_drag, rx, ry, vx, vy)) = self.input.pending_release.take() {
            if was_drag {
                (
                    self.phys.x,
                    self.phys.y,
                    self.phys.vx,
                    self.phys.vy,
                    self.phys.airborne,
                ) = (rx as f32, ry as f32, vx, vy, true);
            } else {
                let now = Instant::now();
                let within_window = self.last_click_at.is_some_and(|t| {
                    now.duration_since(t).as_secs_f32() <= crate::engine::physics::CLICK_STREAK_WINDOW_SECS
                });
                self.click_streak = if within_window {
                    self.click_streak.saturating_add(1)
                } else {
                    1
                };
                self.last_click_at = Some(now);
                let spec = personas.resolve(&self.pet_id, "", "", 4);
                let (clip, kind) =
                    if self.click_streak >= crate::engine::physics::CLICK_STREAK_ESCALATE_THRESHOLD
                    {
                    let clip = self.player.pick_touch_clip(true, self.phys.next_rand_f32());
                    (clip, ParticleKind::escalated_for(spec.archetype))
                } else {
                    let clip = self.player.pick_touch_clip(false, self.phys.next_rand_f32());
                    (clip, spec.particle)
                };
                self.phys
                    .set_oneshot_sequence(self.player.resolve_transition_chain(&clip));
                let jitter = (self.phys.next_rand_f32() - 0.5) * 24.0;
                self.particles.push(ReactionParticle::new(
                    (self.win_w as f32) * 0.5 + jitter,
                    38.0,
                    1.0,
                    kind,
                ));
            }
        }
        if self.input.pending_clicks > 0 {
            let clicks = self.input.pending_clicks;
            self.input.pending_clicks = 0;
            interactions.push(CompanionInteraction {
                slot_key: self.slot_key.clone(),
                pet_id: self.pet_id.clone(),
                pet_increment: clicks,
            });
        }
    }

    pub(super) fn swarm_phase(&self) -> &'static str {
        if self.role != CompanionRole::Swarm {
            return "idle";
        }
        phase_for_swarm_status(&self.swarm_status)
    }

    pub(super) fn is_swarm_working(&self) -> bool {
        self.role == CompanionRole::Swarm && self.swarm_phase() != "idle"
    }

    pub(super) fn select_clip_from_fields<'a>(
        phys: &'a PetPhysics,
        player: &PetPlayer,
        is_grabbed: bool,
        is_working: bool,
        lock_work: bool,
        static_idle: bool,
        scr: &ScreenMetrics,
    ) -> &'a str {
        let (has_grab, has_fall) = (player.has_clip("grab"), player.has_clip("fall"));
        if lock_work {
            return if player.has_clip("work") { "work" } else { "interact" };
        }
        let mut clip = phys.active_clip(is_grabbed, has_grab, has_fall, static_idle);
        if !phys.can_sit(scr) && player.is_seated(clip) {
            clip = "idle";
        }
        if is_working
            && !is_grabbed
            && !phys.airborne
            && phys.oneshot_clip.is_none()
            && matches!(clip, "idle" | "interact")
            && player.has_clip("work")
        {
            clip = "work";
        }
        clip
    }

    #[cfg(test)]
    pub(super) fn select_animation_clip(&self, static_idle: bool, lock_when_working: bool, scr: &ScreenMetrics) -> &str {
        let is_grabbed = self.input.dragging && self.input.drag_moved;
        let is_working = self.is_swarm_working();
        let lock_work = is_working && lock_when_working && !is_grabbed && !self.phys.airborne && self.phys.oneshot_clip.is_none();
        Self::select_clip_from_fields(&self.phys, &self.player, is_grabbed, is_working, lock_work, static_idle, scr)
    }

    pub(super) fn render_frame(
        &mut self,
        dt: f32,
        settings: &PetSettings,
        scr: &ScreenMetrics,
        mask: &mut GdiTextMask,
        font_badge: HFONT,
    ) {
        for p in &mut self.particles {
            p.y -= 42.0 * dt;
            p.alpha -= dt * 0.9;
        }
        self.particles.retain(|p| p.alpha > 0.02);

        let want_scale = settings.companion_scale.clamp(75, 100);
        if want_scale != self.companion_scale {
            self.companion_scale = want_scale;
            self.resize_if_needed(settings.desktop_size, scr.work_top);
        }

        let is_grabbed = self.input.dragging && self.input.drag_moved;
        let want_hover_translucent = settings.translucent_on_hover
            && !settings.ghost_mode
            && !is_grabbed
            && !self.hwnd.is_null()
            && self.is_cursor_over_without_alt();
        if want_hover_translucent != self.hover_translucent_now {
            self.hover_translucent_now = want_hover_translucent;
            self.apply_transparent_style(self.ghost_now || self.hover_translucent_now);
        }
        let base_alpha = ((settings.pet_opacity.clamp(35, 100) as u32 * 255 + 50) / 100) as u8;
        let raw_alpha = if want_hover_translucent { base_alpha.min(72) } else { base_alpha };
        let handoff_mul = self.handoff.as_ref().map_or(1.0, |h| h.alpha_mul());
        let effective_alpha = ((raw_alpha as f32) * handoff_mul).round().clamp(0.0, 255.0) as u8;

        let is_working = self.is_swarm_working();
        let lock_work = is_working
            && settings.swarm_lock_interact_when_working
            && !is_grabbed
            && !self.phys.airborne
            && self.phys.oneshot_clip.is_none();
        let clip = Self::select_clip_from_fields(
            &self.phys,
            &self.player,
            is_grabbed,
            is_working,
            lock_work,
            settings.static_idle,
            scr,
        );
        let seated = self.player.is_seated(clip) && !self.phys.airborne;
        let halo_rgb = (self.role == CompanionRole::Swarm)
            .then(|| status_rgb(&self.swarm_status))
            .flatten();
        let badge_label = if self.role == CompanionRole::Swarm && !settings.swarm_show_badges {
            ""
        } else {
            self.badge_label.as_str()
        };
        let win_pos = (self.phys.x.round() as i32, self.phys.y.round() as i32);
        let is_calm = !is_grabbed
            && !self.phys.airborne
            && !self.phys.grab_sway.is_active()
            && self.phys.oneshot_clip.is_none()
            && self.particles.is_empty()
            && self.phys.vx.abs() <= 0.1
            && self.phys.vy.abs() <= 0.1;
        let static_sig = if is_calm && settings.static_idle {
            let mut h = DefaultHasher::new();
            clip.hash(&mut h);
            self.phys.facing_left.hash(&mut h);
            self.pet_size.hash(&mut h);
            self.pet_id.hash(&mut h);
            settings.show_shadow.hash(&mut h);
            halo_rgb.hash(&mut h);
            badge_label.hash(&mut h);
            self.swarm_status.hash(&mut h);
            win_pos.hash(&mut h);
            seated.hash(&mut h);
            effective_alpha.hash(&mut h);
            self.pair_highlight.hash(&mut h);
            let sig = h.finish();
            if self.static_render_sig == Some(sig) {
                self.last_head_screen_y = win_pos.1 + self.static_head_offset_y;
                return;
            }
            Some(sig)
        } else {
            None
        };

        let is_oneshot_play = !is_grabbed && !self.phys.airborne && self.phys.oneshot_clip.is_some();
        let loop_clip = !is_oneshot_play || crate::engine::spine::is_loop_stage_clip(clip);
        let oneshot_seq = if is_oneshot_play { self.phys.oneshot_seq } else { 0 };
        let urgent_interrupt = is_grabbed || self.phys.airborne;
        let base_h = ((self.pet_h as f32) * 1.04).round().max(1.0) as usize;
        let foot_off = self.foot_offset();
        let max_w = self.win_w.max(base_h as i32) as usize;
        let max_h = (foot_off - 28).max(base_h as i32) as usize;
        self.player.set_grab_tilt_deg(self.phys.grab_sway.tilt_deg());
        let (sprite_w, sprite_h) = self.player.step_and_render_desktop_rgba(
            clip, dt, self.phys.facing_left, loop_clip, oneshot_seq,
            urgent_interrupt, base_h, max_w, max_h, &mut self.sprite_rgba,
        );

        let (vis_top, vbot) = compute_visible_vbounds(&self.sprite_rgba, sprite_w, sprite_h);
        let seat_drop = if seated && (self.phys.standing_bar.is_some() || scr.taskbar_visible_bottom) {
            (self.pet_size as f32 * 0.06).round() as i32
        } else {
            0
        };
        let sprite_y = (foot_off - vbot as i32 + seat_drop).max(18);
        self.static_head_offset_y = sprite_y + vis_top as i32;
        self.last_head_screen_y = win_pos.1 + self.static_head_offset_y;
        self.static_render_sig = static_sig;
        let ctx = SlotRenderCtx {
            win_size: (self.win_w, self.win_h),
            win_pos,
            pet_size: self.pet_size,
            sprite_size: (sprite_w, sprite_h),
            foot_off,
            sprite_y,
            altitude: self.phys.altitude,
            show_shadow: settings.show_shadow,
            halo_rgb,
            badge_label,
            swarm_status: &self.swarm_status,
            particles: &self.particles,
            font_badge,
            alpha: effective_alpha,
            pair_highlight: self.pair_highlight,
        };
        render_companion_frame(self.hwnd, &mut self.surface, &mut self.canvas_rgba, &self.sprite_rgba, mask, &mut self.cached_badge, &ctx);
    }

    fn apply_transparent_style(&self, transparent: bool) {
        if self.hwnd.is_null() { return; }
        unsafe {
            let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            let next = if transparent { ex | WS_EX_TRANSPARENT } else { ex & !WS_EX_TRANSPARENT };
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, next as i32);
        }
    }

    fn is_cursor_over_without_alt(&self) -> bool {
        unsafe {
            if (GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 { return false; }
            let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
            GetCursorPos(&mut cur) != 0 && GetWindowRect(self.hwnd, &mut rc) != 0
                && cur.x >= rc.left && cur.x < rc.right && cur.y >= rc.top && cur.y < rc.bottom
        }
    }

    pub(super) fn recent_pet_combo(&self) -> u8 {
        if self.last_click_at.is_some_and(|t| t.elapsed().as_secs_f32() <= 4.0) {
            self.click_streak.min(255) as u8
        } else {
            0
        }
    }

    pub(super) fn raise_topmost_once(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    pub(super) fn destroy_window(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                if self.input.dragging {
                    ReleaseCapture();
                    self.input.dragging = false;
                    self.input.drag_moved = false;
                }
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
            self.visible_now = false;
            self.ghost_now = false;
            self.hover_translucent_now = false;
        }
    }
}

impl Drop for CompanionSlot {
    fn drop(&mut self) {
        self.destroy_window();
    }
}

fn load_fallback_spine(rig_cache: &Path, poses: &CustomPoseStore) -> PetPlayer {
    if let Ok(sp) = SpinePlayer::load(rig_cache, "2013_cerber", poses) {
        return PetPlayer::Spine(Box::new(sp));
    }
    for name in list_cached_rig_keys(rig_cache) {
        if let Ok(sp) = SpinePlayer::load(rig_cache, &name, poses) {
            return PetPlayer::Spine(Box::new(sp));
        }
    }
    PetPlayer::None
}
