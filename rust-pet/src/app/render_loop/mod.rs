use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongW, GetWindowRect, SetTimer, SetWindowLongW, SetWindowPos,
    ShowWindow, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use crate::app::{AppState, TIMER_FRAME, TIMER_SYNC};
use crate::core::constants::{
    is_working_hook_phase, HARD_LANDING_IMPACT_MIN_VEL, HARD_LANDING_QUOTE_IMPACT_VEL,
    LOCAL_BUBBLE_ALERT_SECS, LOCAL_BUBBLE_SECS, PET_HEIGHT_ASPECT_RATIO, RENDER_DT_MAX_SECS,
    RENDER_DT_MIN_SECS, SYNC_TIMER_HIDDEN_MS, SYNC_TIMER_ONLINE_MS, TIMER_DND_MS,
};
use crate::core::persona::ParticleKind;
use crate::core::settings::{
    clamp_desktop_size, clamp_pet_opacity, patch_settings_atomic, push_recent_pet,
};
use crate::engine::social_director::{apply_social_directive, SocialActorSnapshot};
use crate::engine::physics::{query_screen_metrics, RoamMode, StepCtx};
use crate::engine::PetPlayer;
use crate::platform::gfx::{
    blit_rgba_premul, compute_visible_vbounds, window_dpi_scale, DibSurface,
};
use crate::platform::sys::{is_fullscreen_app_active, play_subtle_chime};
use crate::ui::companions::CompanionStepCtx;
use crate::ui::hud::HudRenderCtx;


mod cadence;
mod hud_sync;
mod social;
pub mod wave_runtime;

#[allow(unused_imports)]
pub(crate) use cadence::{can_skip_dirty_frame, FrameDirtyKey};
use cadence::{
    cached_antigravity_running, compute_effective_alpha, desired_frame_timer_ms_power,
    get_last_dirty_key, is_on_battery, next_anim_track_q, present_layered_surface_alpha,
    set_bg_poll_low_power, set_last_dirty_key, AFK_SOFT_SECS, HOVER_TRANSLUCENT_ALPHA,
};

impl AppState {
    pub(crate) fn compute_layout(pet_size: i32, hud_style: &str) -> (i32, i32, i32, i32) {
        let ps = clamp_desktop_size(pet_size);
        let ph = ((ps as f32) * PET_HEIGHT_ASPECT_RATIO).round() as i32;
        let ww = ((ps as f32) * 2.15).round().max((ps + 220) as f32) as i32;
        let wh = if hud_style == "rings" { ph + 196 } else { ph + 136 };
        (ps, ph, ww.max(380), wh)
    }

    pub(crate) fn foot_offset(&self) -> i32 {
        if self.settings.desktop_hud_style == "rings" {
            86 + self.pet_h
        } else {
            118 + self.pet_h
        }
    }

    pub(crate) fn compute_floor_win_y(&self) -> i32 {
        let foot_off = self.foot_offset();
        let show_rings = self.settings.desktop_hud_style == "rings"
            && self.metrics_visible()
            && self.phys.standing_bar.is_none();
        let bottom_margin = if show_rings { 10 } else { self.win_h - foot_off };
        self.scr.work_bottom - self.win_h + bottom_margin
    }

    fn metrics_visible(&self) -> bool {
        if self.settings.hide_metrics_offline && !self.antigravity_open {
            return false;
        }
        self.metrics.quota_pct.is_some()
            || self.metrics.ctx_pct.is_some()
            || self.metrics.cache_pct.is_some()
    }

    pub(crate) fn open_native_studio(&mut self) {
        self.studio_win.set_catalog(Arc::clone(&self.catalog));
        self.studio_win.open(
            &self.settings,
            &self.metrics,
            self.antigravity_open,
            self.user_visible && !self.hidden_by_fullscreen,
        );
    }

    pub(crate) fn sync_timer_cadence(&mut self) {
        let visible = self.user_visible && !self.hidden_by_fullscreen;
        let meeting_dnd = self.is_meeting_dnd();
        let power_paused = self.is_power_paused();
        let idle_secs = crate::platform::sys::os_idle_secs();
        set_bg_poll_low_power(!visible || meeting_dnd || power_paused || idle_secs >= AFK_SOFT_SECS);
        // Keep 60 FPS for responsive grab/throw/airborne/oneshot/particles; ambient walk stays at smooth 30 FPS.
        let is_active = self.dragging
            || self.phys.airborne
            || self.phys.grab_sway.is_active()
            || !self.particles.is_empty()
            || self.phys.oneshot_clip.is_some()
            || self.hover_dwell_start.is_some()
            || self.companions.has_active_motion();
        let companion_count = self.settings.companion_pets.len()
            + if self.settings.swarm_companions {
                self.metrics
                    .active_swarms
                    .len()
                    .min(self.settings.swarm_max_companions.max(0) as usize)
            } else {
                0
            };
        let want_frame = desired_frame_timer_ms_power(
            visible,
            meeting_dnd,
            power_paused,
            is_active,
            self.settings.static_idle,
            &self.settings.fps_mode,
            is_on_battery(),
            companion_count,
            idle_secs,
        );
        let want_sync = if meeting_dnd || power_paused {
            TIMER_DND_MS
        } else if visible {
            SYNC_TIMER_ONLINE_MS
        } else {
            SYNC_TIMER_HIDDEN_MS
        };
        if self.frame_timer_ms != want_frame {
            self.frame_timer_ms = want_frame;
            unsafe {
                SetTimer(self.hwnd, TIMER_FRAME, want_frame, None);
            }
        }
        if self.sync_timer_ms != want_sync {
            self.sync_timer_ms = want_sync;
            unsafe {
                SetTimer(self.hwnd, TIMER_SYNC, want_sync, None);
            }
        }
    }

    pub(crate) fn apply_size(&mut self, new_size: i32, save: bool) {
        let (ps, ph, ww, wh) = Self::compute_layout(new_size, &self.settings.desktop_hud_style);
        if ps == self.pet_size && ww == self.win_w && wh == self.win_h {
            return;
        }
        let was_grounded = !self.phys.airborne && self.phys.standing_bar.is_none();
        let old_h = self.win_h;
        self.pet_size = ps;
        self.pet_h = ph;
        self.win_w = ww;
        self.win_h = wh;
        self.static_render_sig = None;
        set_last_dirty_key(None);
        self.surface = DibSurface::new(ww, wh);
        self.canvas_rgba.resize((ww as usize) * (wh as usize) * 4, 0);
        self.settings.desktop_size = ps;
        if was_grounded {
            self.phys.y = self.compute_floor_win_y() as f32;
        } else {
            self.phys.y = (self.phys.y - (wh - old_h) as f32).max(self.scr.work_top as f32);
        }
        if save {
            self.patch_setting("desktopSize", Value::from(ps));
        }
    }

    pub(crate) fn apply_topmost(&mut self) {
        unsafe {
            let insert_after = if self.settings.always_on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            SetWindowPos(
                self.hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        self.companions.sync_topmost(self.settings.always_on_top);
    }

    fn apply_ghost_clickthrough(&mut self, want: bool) {
        if want == self.ghost_clickthrough {
            return;
        }
        self.ghost_clickthrough = want;
        unsafe {
            let mut ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
            if want {
                ex |= WS_EX_TRANSPARENT;
            } else {
                ex &= !WS_EX_TRANSPARENT;
            }
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex as i32);
        }
    }

    fn sync_ghost_clickthrough(&mut self) -> (bool, bool) {
        let need_alt = self.settings.ghost_mode || self.settings.translucent_on_hover;
        let alt_down = if need_alt {
            unsafe { GetAsyncKeyState(VK_MENU as i32) < 0 }
        } else {
            false
        };
        let hover_translucent = if !self.settings.ghost_mode
            && self.settings.translucent_on_hover
            && !alt_down
            && !self.dragging
            && !self.tray_menu.is_open()
        {
            let mut pt = POINT { x: 0, y: 0 };
            let mut wr = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let ok = unsafe { GetCursorPos(&mut pt) != 0 && GetWindowRect(self.hwnd, &mut wr) != 0 };
            ok && pt.x >= wr.left && pt.x <= wr.right && pt.y >= wr.top && pt.y <= wr.bottom
        } else {
            false
        };
        let want = (self.settings.ghost_mode && !alt_down) || hover_translucent;
        self.apply_ghost_clickthrough(want);
        (alt_down, hover_translucent)
    }

    pub(crate) fn switch_pet_by_id(&mut self, pet_id: &str, _display_name: &str, save_settings: bool) {
        let next = PetPlayer::load_by_id(pet_id, &self.cache_root, &self.poses);
        if matches!(next, PetPlayer::None) {
            return;
        }
        self.player = next;
        self.pinned_action = None;
        self.smooth_vis_bot = 0.0;
        self.static_render_sig = None;
        set_last_dirty_key(None);
        self.click_streak = 0;
        self.last_click_at = None;
        // Refresh cached avatar sprite immediately so Tray Menu & name never show mismatched previous pet frames.
        let base_sh = ((self.pet_h as f32) * 1.06).round().max(1.0) as usize;
        let max_sh = (self.foot_offset() - 4).max(base_sh as i32) as usize;
        let max_sw = (self.win_w.max(base_sh as i32)) as usize;
        let (seed_w, seed_h) = self.player.step_and_render_desktop_rgba(
            "idle",
            0.016,
            self.phys.facing_left,
            true,
            0,
            true,
            base_sh,
            max_sw,
            max_sh,
            &mut self.sprite_rgba,
        );
        self.sprite_w = seed_w;
        self.sprite_h = seed_h;
        let greet_dur = self.player.clip_duration("interact");
        self.phys.set_oneshot("interact", greet_dur);
        self.settings.pet_id = pet_id.to_string();
        push_recent_pet(&mut self.settings.recent_pets, pet_id);
        let q = self.pick_pet_quote("greetSelect", 0, None);
        if !q.is_empty() {
            self.local_bubble = Some((q, Instant::now() + std::time::Duration::from_secs_f32(3.0)));
        }
        if save_settings {
            let mut patch = Map::new();
            patch.insert("petId".into(), Value::from(pet_id));
            patch.insert(
                "recentPets".into(),
                serde_json::to_value(&self.settings.recent_pets).unwrap_or(Value::Array(vec![])),
            );
            patch_settings_atomic(&self.rt_dir, patch);
        }
        self.sync_studio_shared();
        self.refresh_tray_badge(true);
        if self.tray_menu.is_open() {
            let snap = self.build_tray_snapshot();
            self.tray_menu.refresh_if_open(snap);
        }
    }

    pub(crate) fn switch_random_model(&mut self) {
        if self.all_models.is_empty() {
            return;
        }
        let idx = (self.phys.rng_state as usize)
            .wrapping_add(self.last_frame_t.elapsed().subsec_nanos() as usize)
            % self.all_models.len();
        let key = self.all_models[idx].clone();
        let pet_id = self
            .find_catalog_entry(&key)
            .map(|v| v.id.clone())
            .unwrap_or_else(|| format!("ark:{key}"));
        let display = self.resolve_pet_display(&pet_id);
        self.switch_pet_by_id(&pet_id, &display, true);
    }

    pub(crate) fn bring_to_front(&mut self) {
        self.user_visible = true;
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.apply_topmost();
        let off_x = self.phys.x < (self.scr.work_left - self.win_w + 40) as f32
            || self.phys.x > (self.scr.work_right - 40) as f32;
        let off_y = self.phys.y < (self.scr.work_top - self.win_h + 40) as f32
            || self.phys.y > (self.scr.work_bottom - 40) as f32;
        if off_x || off_y {
            self.phys.x = (self.scr.work_right - self.win_w - 40).max(self.scr.work_left) as f32;
            self.phys.y = self.compute_floor_win_y() as f32;
        }
        self.sync_timer_cadence();
        self.sync_studio_shared();
    }

    fn smooth_visible_bottom(&mut self, raw_bot: usize) -> usize {
        if self.smooth_vis_bot <= 0.0 || (raw_bot as f32 - self.smooth_vis_bot).abs() > 10.0 {
            self.smooth_vis_bot = raw_bot as f32;
            return raw_bot;
        }
        self.smooth_vis_bot += (raw_bot as f32 - self.smooth_vis_bot) * 0.25;
        self.smooth_vis_bot.round() as usize
    }

    fn present_layered_window(&self, pt_dst: POINT, alpha: u8) {
        present_layered_surface_alpha(self.hwnd, &self.surface, pt_dst, alpha);
    }


    fn step_physics_and_particles(&mut self, now: Instant, dt: f32, is_grabbed: bool, foot_off: i32) {
        let cur_cx = self.phys.x.round() as i32 + self.win_w / 2;
        let cur_cy = self.phys.y.round() as i32 + self.win_h / 2;
        if is_grabbed || !self.scr.contains_point(cur_cx, cur_cy) {
            self.scr = query_screen_metrics(cur_cx, cur_cy, self.settings.multi_monitor);
        }
        let floor_win_y = self.compute_floor_win_y();
        let phase = if self.antigravity_open && self.metrics.source == "hook" {
            self.metrics.phase.as_str()
        } else {
            "idle"
        };
        let hold_still = self.approval_card.is_open() || self.tray_menu.is_open();
        if hold_still {
            self.phys.pause_walk();
        }
        let pin_locks_roam = self.pinned_action.as_deref().is_some_and(|p| p != "move");
        let pin_forces_walk = self.pinned_action.as_deref() == Some("move");
        let is_main_working = self.antigravity_open
            && self.metrics.source == "hook"
            && is_working_hook_phase(&self.metrics.phase);
        let work_locks_roam = (is_main_working && self.settings.swarm_stand_still_when_working)
            || self.player.is_finishing_action();
        let social_locks_roam = self
            .social_main_dir
            .as_ref()
            .is_some_and(|d| d.hold_roam || d.target_x.is_some() || d.clip_override.is_some());
        let social_freezes_walk = self.social_main_dir.as_ref().is_some_and(|d| {
            (d.hold_roam || d.clip_override.is_some())
                && d.target_x.is_none()
                && d.roam_mode_hint.is_none()
        });
        if work_locks_roam || pin_locks_roam || social_freezes_walk || !self.settings.free_roam {
            self.phys.pause_walk();
        } else if pin_forces_walk && !hold_still && !social_locks_roam && !self.phys.airborne {
            self.phys.ensure_walking(&self.scr, self.win_w, self.pet_size);
        }
        let step_ctx = StepCtx {
            dt,
            win_w: self.win_w,
            pet_w: self.pet_size,
            foot_offset: foot_off,
            floor_win_y,
            scr: &self.scr,
            barriers: &self.barriers,
            free_roam: self.settings.free_roam
                && !hold_still
                && !social_locks_roam
                && !pin_locks_roam
                && !work_locks_roam,
            window_physics: self.settings.window_physics,
            is_grabbed,
            phase,
        };
        let prev_roam_mode = self.phys.roam_mode;
        self.phys.set_taskbar_y_offset(self.settings.taskbar_y_offset);
        self.phys.step(&step_ctx);
        let cursor_idle_ms = self.last_cursor_t.elapsed().as_millis();
        self.phys.step_grab_sway(dt, cursor_idle_ms);
        let shift_held = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x10) < 0 };
        let _ = self.phys.step_window_snap(&self.barriers, (self.win_w, self.pet_size, foot_off), dt, shift_held);
        if pin_forces_walk
            && self.settings.free_roam
            && !hold_still
            && !work_locks_roam
            && !social_locks_roam
            && !self.phys.airborne
        {
            self.phys.ensure_walking(&self.scr, self.win_w, self.pet_size);
        }
        if prev_roam_mode == crate::engine::physics::RoamMode::Sleep
            && self.phys.roam_mode != crate::engine::physics::RoamMode::Sleep
            && !is_grabbed
            && !self.phys.airborne
            && self.phys.oneshot_clip.is_none()
        {
            if let Some((end_clip, end_dur)) = self.player.wake_transition_clip() {
                self.phys.set_oneshot(end_clip, end_dur);
            }
        }
        if self.phys.just_landed && self.phys.just_landed_impact >= HARD_LANDING_IMPACT_MIN_VEL {
            let dur = self.player.clip_duration("interact");
            self.phys.set_oneshot("interact", dur);
        }
        if !is_grabbed {
            self.phys.clamp_to_screen(&self.scr, self.win_w, foot_off);
        }
        if !self.phys.airborne {
            self.fall_quote_shown = false;
        } else if !is_grabbed && self.phys.vy > 360.0 && !self.fall_quote_shown {
            self.fall_quote_shown = true;
            let q = self.pick_pet_quote("falling", 0, None);
            if !q.is_empty() {
                self.local_bubble =
                    Some((q, now + std::time::Duration::from_secs_f32(LOCAL_BUBBLE_SECS)));
            }
        }
        if self.phys.just_landed_impact >= HARD_LANDING_QUOTE_IMPACT_VEL {
            let spec = self.current_persona();
            let q = self.pick_pet_quote("landedHard", 0, None);
            if !q.is_empty() {
                self.local_bubble =
                    Some((q, now + std::time::Duration::from_secs_f32(LOCAL_BUBBLE_ALERT_SECS)));
            }
            self.push_pet_particle(
                (self.win_w as f32) * 0.5,
                76.0,
                ParticleKind::escalated_for(spec.archetype),
            );
        }
        for p in &mut self.particles {
            p.y -= 28.0 * dt;
            p.alpha -= 0.9 * dt;
        }
        self.particles.retain(|p| p.alpha > 0.02);
    }

    pub(crate) fn sync_meeting_dnd(&mut self) {
        if let Some(Some(deadline)) = self.meeting_dnd_until {
            if Instant::now() >= deadline {
                self.meeting_dnd_until = None;
                if self.user_visible && !self.hidden_by_fullscreen {
                    unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
                    self.apply_topmost();
                }
                self.step_companions(0.0);
                self.sync_timer_cadence();
                self.sync_studio_shared();
                if self.tray_menu.is_open() {
                    let snap = self.build_tray_snapshot();
                    self.tray_menu.refresh_if_open(snap);
                }
            }
        }
    }

    fn update_hover_dock(
        &mut self,
        now: Instant,
        alt_down: bool,
        hover_translucent: bool,
        is_grabbed: bool,
        foot_off: i32,
    ) {
        let can_dock = self.settings.show_hover_dock
            && !hover_translucent
            && !is_grabbed
            && !self.dragging
            && !self.tray_menu.is_open()
            && (!self.settings.ghost_mode || alt_down);
        if !can_dock {
            self.hover_dwell_start = None;
            self.hover_leave_start = None;
            self.hover_dock.hide();
            return;
        }
        let mut pt = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut pt) };
        let wx = self.phys.x.round() as i32;
        let wy = self.phys.y.round() as i32;
        let pet_left = wx + (self.win_w - self.pet_size) / 2;
        let pet_right = pet_left + self.pet_size;
        let pet_top = wy + foot_off - self.pet_h;
        let pet_bot = wy + foot_off;
        let on_pet = pt.x >= pet_left && pt.x <= pet_right && pt.y >= pet_top && pt.y <= pet_bot;
        let on_dock = self.hover_dock.is_visible() && self.hover_dock.contains_cursor(pt);

        if on_pet || on_dock {
            self.hover_leave_start = None;
            let should_show = self.hover_dock.is_visible()
                || (on_pet
                    && ((self.settings.ghost_mode && alt_down)
                        || now
                            .duration_since(*self.hover_dwell_start.get_or_insert(now))
                            .as_millis()
                            >= 320));
            if should_show {
                self.hover_dock.set_language(&self.settings.language);
                self.hover_dock.show_at(
                    wx + self.win_w / 2,
                    pet_top,
                    pet_bot,
                    &self.scr,
                    self.settings.ghost_mode,
                    !self.settings.favorite_pets.is_empty(),
                );
            }
        } else {
            self.hover_dwell_start = None;
            if self.hover_dock.is_visible() {
                let leave_start = *self.hover_leave_start.get_or_insert(now);
                if now.duration_since(leave_start).as_millis() >= 220 {
                    self.hover_dock.hide();
                    self.hover_leave_start = None;
                }
            }
        }
    }

    pub(crate) fn render_and_present(&mut self) {
        self.sync_meeting_dnd();
        if self.is_meeting_dnd() || self.is_power_paused() || !self.user_visible || self.hidden_by_fullscreen {
            return;
        }
        let now = Instant::now();
        let dt = (now - self.last_frame_t)
            .as_secs_f32()
            .clamp(RENDER_DT_MIN_SECS, RENDER_DT_MAX_SECS);
        self.last_frame_t = now;
        let (ghost_alt_active, hover_translucent) = self.sync_ghost_clickthrough();

        let is_grabbed = self.dragging && self.drag_moved;
        self.update_grab_bubble(now, is_grabbed);

        let foot_off = self.foot_offset();
        self.step_physics_and_particles(now, dt, is_grabbed, foot_off);
        self.step_companions(dt);
        let ghost_dim = self.settings.ghost_mode && !ghost_alt_active;
        self.step_social_director(dt, ghost_dim);
        self.update_hover_dock(now, ghost_alt_active, hover_translucent, is_grabbed, foot_off);
        self.step_wave_runtime(now, dt, foot_off);
        let active_bubble_text = self.current_bubble_text(now);

        let has_grab = self.player.has_clip("grab");
        let has_fall = self.player.has_clip("fall");
        let is_main_working = self.antigravity_open
            && self.metrics.source == "hook"
            && is_working_hook_phase(&self.metrics.phase);
        if !is_grabbed
            && !self.phys.airborne
            && self.phys.oneshot_clip.is_none()
            && self.pinned_action.is_none()
            && self.phys.roam_mode == RoamMode::Interact
            && !(is_main_working && self.player.has_clip("work"))
        {
            let dur = self.player.clip_duration("interact");
            if dur > 0.05 {
                self.phys.roam_duration = dur.clamp(0.4, 2.6);
            }
        }
        let clip_owned: String;
        let mut clip = if is_grabbed || self.phys.airborne || self.phys.oneshot_clip.is_some() {
            self.phys.active_clip(is_grabbed, has_grab, has_fall, self.settings.static_idle)
        } else if let Some(pin) = self.pinned_action.as_deref().filter(|p| self.player.has_clip(p)) {
            clip_owned = pin.to_string();
            clip_owned.as_str()
        } else {
            let base = self.phys.active_clip(false, has_grab, has_fall, self.settings.static_idle);
            if is_main_working
                && self.player.has_clip("work")
                && matches!(base, "idle" | "interact")
            {
                "work"
            } else {
                base
            }
        };
        if self.pinned_action.is_none() && !self.phys.can_sit(&self.scr) && self.player.is_seated(clip) {
            clip = "idle";
        }

        let is_oneshot_play = !is_grabbed && !self.phys.airborne && self.phys.oneshot_clip.is_some();
        let is_free_interact = clip == "interact" && self.pinned_action.is_none();
        let loop_clip = if is_free_interact {
            false
        } else {
            !is_oneshot_play || crate::engine::spine::is_loop_stage_clip(clip)
        };
        let oneshot_seq = if is_oneshot_play { self.phys.oneshot_seq } else { 0 };
        let urgent_interrupt = is_grabbed || self.phys.airborne || self.pinned_action.is_some();
        let base_sh = ((self.pet_h as f32) * 1.06).round().max(1.0) as usize;
        let max_sh = (foot_off - 4).max(base_sh as i32) as usize;
        let max_sw = (self.win_w.max(base_sh as i32)) as usize;
        let (sprite_w, sprite_h) = self.player.desktop_canvas_dims(clip, base_sh, max_sw, max_sh);
        self.sprite_w = sprite_w;
        self.sprite_h = sprite_h;

        let pt_dst = POINT {
            x: self.phys.x.round() as i32,
            y: self.phys.y.round() as i32,
        };
        let grab_sway_active = is_grabbed || self.phys.grab_sway.is_active();
        let has_active_particles = !self.particles.is_empty();
        let has_active_bubble = active_bubble_text.is_some();
        let has_animated_hud = self.hover_dock.is_visible()
            || self.hover_dwell_start.is_some()
            || self.focus_until.is_some()
            || self.wave_rt.is_live_anim_active()
            || self.phys.airborne
            || self.phys.oneshot_clip.is_some();
        let is_calm = !grab_sway_active
            && !self.phys.airborne
            && self.phys.oneshot_clip.is_none()
            && !has_active_particles
            && self.phys.vx.abs() <= 0.1
            && self.phys.vy.abs() <= 0.1;
        let effective_alpha = compute_effective_alpha(self.settings.pet_opacity, ghost_dim, hover_translucent);
        let hud_sig = {
            let mut h = DefaultHasher::new();
            (self.metrics_visible(), self.antigravity_open, self.phys.standing_bar.is_some()).hash(&mut h);
            (self.settings.hide_metrics_offline, &self.settings.pinned_quota_id, &self.settings.pet_id).hash(&mut h);
            (self.settings.show_shadow, &self.settings.desktop_hud_style, ghost_alt_active, ghost_dim).hash(&mut h);
            (self.metrics.quota_pct.map(f32::to_bits), &self.metrics.quota_label, self.metrics.ctx_pct.map(f32::to_bits)).hash(&mut h);
            (&self.metrics.ctx_cap_label, self.metrics.cache_pct.map(f32::to_bits), &self.metrics.phase, &self.metrics.source).hash(&mut h);
            (self.metrics.context_used, self.metrics.context_limit, sprite_w, sprite_h, self.pet_size, pt_dst.x, pt_dst.y).hash(&mut h);
            h.finish()
        };
        let curr_key = FrameDirtyKey {
            clip: clip.to_string(),
            track_time_q: next_anim_track_q(is_calm && self.settings.static_idle),
            facing_left: self.phys.facing_left,
            opacity: clamp_pet_opacity(self.settings.pet_opacity),
            hover_dim_alpha: if hover_translucent { HOVER_TRANSLUCENT_ALPHA } else if ghost_dim { 209 } else { 255 },
            hud_sig,
            win_w: self.win_w,
            win_h: self.win_h,
        };
        let prev_key = get_last_dirty_key();
        if can_skip_dirty_frame(prev_key.as_ref(), &curr_key, grab_sway_active, has_active_particles, has_active_bubble, has_animated_hud) {
            self.sync_timer_cadence();
            return;
        }
        if !grab_sway_active && !has_active_particles && !has_active_bubble && !has_animated_hud
            && prev_key.as_ref().is_some_and(|p| curr_key.only_alpha_changed(p))
        {
            self.present_layered_window(pt_dst, effective_alpha);
            set_last_dirty_key(Some(curr_key));
            self.sync_timer_cadence();
            return;
        }

        self.player.set_grab_tilt_deg(self.phys.grab_sway.tilt_deg());
        let (sprite_w, sprite_h) = self.player.step_and_render_desktop_rgba(
            clip,
            dt,
            self.phys.facing_left,
            loop_clip,
            oneshot_seq,
            urgent_interrupt,
            base_sh,
            max_sw,
            max_sh,
            &mut self.sprite_rgba,
        );
        self.sprite_w = sprite_w;
        self.sprite_h = sprite_h;
        let (vis_top, raw_bot) = compute_visible_vbounds(&self.sprite_rgba, sprite_w, sprite_h);
        let vis_bot = if vis_top == 0 && raw_bot == sprite_h && self.smooth_vis_bot > 0.0 {
            self.smooth_vis_bot.round() as usize
        } else {
            self.smooth_visible_bottom(raw_bot)
        };
        self.static_vis_bounds = (vis_top, vis_bot);

        let (cw, ch) = (self.win_w as usize, self.win_h as usize);
        self.canvas_rgba.resize(cw * ch * 4, 0);
        self.canvas_rgba.fill(0);

        let cx = (self.win_w as f32) * 0.5;
        let sprite_x = (self.win_w - sprite_w as i32) / 2;
        let sprite_y = foot_off - vis_bot as i32;
        let head_y = (sprite_y + vis_top as i32) as f32;

        if self.settings.show_shadow {
            self.hud.draw_ground_shadow(
                &mut self.canvas_rgba,
                (cw as u32, ch as u32),
                cx,
                (foot_off - 2) as f32,
                self.pet_size as f32,
                self.phys.altitude,
            );
        }
        blit_rgba_premul(
            &mut self.canvas_rgba,
            (cw, ch),
            &self.sprite_rgba,
            (sprite_w, sprite_h),
            (sprite_x, sprite_y),
        );
        if !self.particles.is_empty() {
            self.hud.draw_particles(&mut self.canvas_rgba, cw as u32, ch as u32, &self.particles);
        }

        self.draw_hud_and_bubble(
            (cw as u32, ch as u32),
            cx,
            head_y,
            foot_off,
            ghost_alt_active,
            active_bubble_text.as_deref(),
        );
        self.surface.present_rgba(&self.canvas_rgba);
        self.present_layered_window(pt_dst, effective_alpha);
        self.static_render_sig = Some(curr_key.hud_sig);
        set_last_dirty_key(Some(curr_key));
        self.sync_timer_cadence();
    }

    fn draw_hud_and_bubble(
        &mut self,
        csize: (u32, u32),
        cx: f32,
        head_y: f32,
        foot_off: i32,
        ghost_alt_ring: bool,
        bubble: Option<&str>,
    ) {
        let show_metrics = self.metrics_visible() && self.settings.desktop_hud_style != "off";
        let scale = window_dpi_scale(self.hwnd);
        let ctx = HudRenderCtx {
            csize,
            cx,
            head_y,
            foot_off,
            pet_size: self.pet_size,
            standing_on_bar: self.phys.standing_bar.is_some(),
            show_metrics,
            scale,
            ghost_alt_ring,
            bubble,
            metrics: &self.metrics,
            settings: &self.settings,
            desktop_badge: {
                use crate::core::desktop_control::SessionState as S;
                let s = self.desktop_ctl.status();
                matches!(s.state, S::Running | S::Reviewing | S::Paused).then_some((s.state, s.actions_done))
            },
        };
        self.hud.draw_hud_cached(&mut self.canvas_rgba, &ctx);
    }
}



