use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongW, SetTimer, SetWindowLongW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
    HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};

use crate::app::{AppState, TIMER_FRAME, TIMER_SYNC};
use crate::core::persona::ParticleKind;
use crate::core::settings::{
    clamp_desktop_size, file_mtime, parse_snapshot_merged, patch_settings_atomic, push_recent_pet,
};
use crate::core::social_director::{apply_social_directive, SocialActorSnapshot};
use crate::engine::physics::{enumerate_window_barriers, query_screen_metrics, StepCtx};
use crate::engine::PetPlayer;
use crate::platform::gfx::{
    blit_rgba_premul, compute_visible_vbounds, present_layered_surface, window_dpi_scale,
    DibSurface,
};
use crate::platform::sys::{is_antigravity_running, is_fullscreen_app_active, play_subtle_chime};
use crate::ui::companions::CompanionStepCtx;
use crate::ui::hud::HudRenderCtx;

static AGY_RUNNING_CACHE: OnceLock<Arc<AtomicBool>> = OnceLock::new();

fn cached_antigravity_running() -> bool {
    let flag = AGY_RUNNING_CACHE.get_or_init(|| {
        let initial = is_antigravity_running();
        let state = Arc::new(AtomicBool::new(initial));
        let bg = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("agy-proc-poll".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                bg.store(is_antigravity_running(), Ordering::Relaxed);
            });
        state
    });
    flag.load(Ordering::Relaxed)
}

impl AppState {
    pub(crate) fn compute_layout(pet_size: i32, hud_style: &str) -> (i32, i32, i32, i32) {
        let ps = clamp_desktop_size(pet_size);
        let ph = ((ps as f32) * (208.0 / 192.0)).round() as i32;
        let ww = (ps + 188).max(348);
        let wh = if hud_style == "rings" { ph + 166 } else { ph + 114 };
        (ps, ph, ww, wh)
    }

    pub(crate) fn foot_offset(&self) -> i32 {
        if self.settings.desktop_hud_style == "rings" {
            56 + self.pet_h
        } else {
            98 + self.pet_h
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
        let (want_frame, want_sync) = if self.is_meeting_dnd() {
            (1000u32, 1000u32)
        } else {
            let visible = self.user_visible && !self.hidden_by_fullscreen;
            (
                if visible { 16 } else { 250 },
                if visible { 500 } else { 1500 },
            )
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

    fn sync_ghost_clickthrough(&mut self) -> bool {
        let alt_down = if self.settings.ghost_mode {
            unsafe { GetAsyncKeyState(VK_MENU as i32) < 0 }
        } else {
            false
        };
        let want = self.settings.ghost_mode && !alt_down;
        self.apply_ghost_clickthrough(want);
        alt_down
    }

    pub(crate) fn switch_pet_by_id(&mut self, pet_id: &str, _display_name: &str, save_settings: bool) {
        let next = PetPlayer::load_by_id(pet_id, &self.cache_root, &self.poses);
        if matches!(next, PetPlayer::None) {
            return;
        }
        self.player = next;
        self.smooth_vis_bot = 0.0;
        self.click_streak = 0;
        self.last_click_at = None;
        self.phys.oneshot_clip = Some("interact");
        self.phys.oneshot_timer = 1.6;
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

    pub(crate) fn poll_antigravity_sync(&mut self) {
        let now = Instant::now();
        if self.user_visible && !self.hidden_by_fullscreen {
            let cx = self.phys.x.round() as i32 + self.win_w / 2;
            let cy = self.phys.y.round() as i32 + self.win_h / 2;
            let is_grabbed = self.dragging && self.drag_moved;
            if !is_grabbed && (self.topmost_tick.is_multiple_of(5) || !self.scr.contains_point(cx, cy)) {
                self.scr = query_screen_metrics(cx, cy, self.settings.multi_monitor);
                if self.settings.window_physics {
                    self.barriers = enumerate_window_barriers(self.hwnd);
                } else {
                    self.barriers.clear();
                }
            } else if is_grabbed && !self.scr.contains_point(cx, cy) {
                self.scr = query_screen_metrics(cx, cy, self.settings.multi_monitor);
            } else if !self.settings.window_physics && !self.barriers.is_empty() {
                self.barriers.clear();
            }
            self.topmost_tick = self.topmost_tick.wrapping_add(1);
            self.maintain_topmost();
        }

        if now.duration_since(self.last_sync_check).as_secs_f32() >= 1.2 {
            self.last_sync_check = now;
            self.tick_slow_sync(now);
        }

        let snap_path = self.rt_dir.join("snapshot.json");
        let mt = file_mtime(&snap_path);
        if mt.is_some() && mt != self.last_snap_mtime {
            self.last_snap_mtime = mt;
            if let Some((metrics, merged_st)) = parse_snapshot_merged(&self.rt_dir, &self.settings) {
                self.apply_snapshot_result(metrics, merged_st);
            }
        }
        self.drain_quick_chat_and_agy();
        self.sync_timer_cadence();
    }

    fn sync_fullscreen_visibility(&mut self) {
        let fs = self.settings.auto_hide_fullscreen && is_fullscreen_app_active(self.hwnd);
        if fs == self.hidden_by_fullscreen {
            return;
        }
        self.hidden_by_fullscreen = fs;
        if !self.user_visible {
            return;
        }
        unsafe {
            ShowWindow(self.hwnd, if fs { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        if !fs {
            self.apply_topmost();
        }
        self.step_companions(0.0);
        self.sync_timer_cadence();
    }

    fn maintain_topmost(&mut self) {
        let should_keep = self.settings.always_on_top
            && self.user_visible
            && !self.hidden_by_fullscreen
            && !self.in_menu
            && !self.tray_menu.is_open();
        if !should_keep {
            return;
        }
        let ex = unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 };
        if (ex & WS_EX_TOPMOST) == 0 {
            self.apply_topmost();
        }
    }

    fn tick_slow_sync(&mut self, now: Instant) {
        self.antigravity_open = cached_antigravity_running();
        self.sync_fullscreen_visibility();
        self.flush_pet_count();
        self.check_due_alarms(now);
        self.push_mcp_pet_status();
        self.sync_studio_shared();
        self.refresh_tray_badge(false);
    }

    fn check_due_alarms(&mut self, now: Instant) {
        let due = self.assistant.pop_due_reminders();
        if !due.is_empty() {
            let first_txt = due.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" · ");
            self.trigger_alarm(
                format!("Nhắc nhở: {first_txt}"),
                now + std::time::Duration::from_secs_f32(6.0),
                true,
            );
        }
        if self.focus_until.is_some_and(|u| now >= u) {
            self.focus_until = None;
            let mins = self.focus_mins;
            self.trigger_alarm(
                format!("Hoàn thành {mins} phút tập trung! Nghỉ ngơi chút nhé!"),
                now + std::time::Duration::from_secs_f32(5.5),
                false,
            );
        }
    }

    fn trigger_alarm(&mut self, msg: String, until: Instant, add_particle: bool) {
        self.local_bubble = Some((msg, until));
        self.phys.oneshot_clip = Some("special");
        self.phys.oneshot_timer = 2.0;
        if add_particle {
            let kind = self.current_persona().particle;
            self.push_pet_particle((self.win_w as f32) * 0.5, 76.0, kind);
        }
        if self.settings.sound_alert && !self.is_meeting_dnd() {
            play_subtle_chime();
        }
    }

    fn current_bubble_text(&mut self, now: Instant) -> Option<String> {
        if !self.settings.show_bubble {
            return None;
        }
        if let Some((txt, until)) = &self.local_bubble {
            if now < *until {
                return Some(txt.clone());
            }
            self.local_bubble = None;
        }
        if self.antigravity_open && self.metrics.source == "hook" {
            if !self.metrics.bubble.is_empty() {
                self.last_hook_phase = self.metrics.phase.clone();
                return Some(self.metrics.bubble.clone());
            }
            if self.metrics.phase != self.last_hook_phase {
                let ph = self.metrics.phase.clone();
                self.last_hook_phase = ph.clone();
                if matches!(ph.as_str(), "thinking" | "editing" | "running" | "done" | "error") {
                    let q = self.pick_pet_quote(&ph, 0, None);
                    if !q.is_empty() {
                        self.local_bubble =
                            Some((q.clone(), now + std::time::Duration::from_secs_f32(3.8)));
                        return Some(q);
                    }
                }
            }
        }
        if let Some(ref sb) = self.social_main_bubble {
            return Some(sb.clone());
        }
        if now >= self.next_ambient_at {
            let secs = 36.0 + self.phys.next_rand_f32() * 34.0;
            self.next_ambient_at = now + std::time::Duration::from_secs_f32(secs);
            let q = self.pick_pet_quote("ambientIdle", 0, None);
            if !q.is_empty() {
                self.local_bubble = Some((q.clone(), now + std::time::Duration::from_secs_f32(4.2)));
                return Some(q);
            }
        }
        None
    }

    fn update_grab_bubble(&mut self, now: Instant, is_grabbed: bool) {
        if !is_grabbed {
            self.grab_quote_shown = false;
            return;
        }
        if self.grab_quote_shown {
            return;
        }
        self.grab_quote_shown = true;
        let q = self.pick_pet_quote("grabbed", 0, None);
        if !q.is_empty() {
            self.local_bubble = Some((q, now + std::time::Duration::from_secs_f32(2.6)));
        }
    }

    fn smooth_visible_bottom(&mut self, raw_bot: usize) -> usize {
        if self.smooth_vis_bot <= 0.0 || (raw_bot as f32 - self.smooth_vis_bot).abs() > 10.0 {
            self.smooth_vis_bot = raw_bot as f32;
            return raw_bot;
        }
        self.smooth_vis_bot += (raw_bot as f32 - self.smooth_vis_bot) * 0.25;
        self.smooth_vis_bot.round() as usize
    }

    fn present_layered_window(&self, pt_dst: POINT) {
        present_layered_surface(self.hwnd, &self.surface, pt_dst);
    }

    fn build_main_social_snapshot(&self) -> SocialActorSnapshot {
        let (series, rarity) = self
            .find_catalog_entry(&self.settings.pet_id)
            .map_or((String::new(), 4), |e| (e.series.clone(), e.rarity));
        let (work_left, work_right) = self
            .phys
            .standing_bar
            .map_or((self.scr.work_left, self.scr.work_right), |b| (b.left, b.right));
        let foot_y = if let Some(b) = self.phys.standing_bar {
            b.top as f32
        } else if !self.phys.airborne {
            self.scr.work_bottom as f32
        } else {
            self.phys.y + (self.foot_offset() as f32)
        };
        SocialActorSnapshot {
            actor_id: "main".to_string(),
            pet_id: self.settings.pet_id.clone(),
            display_name: self.resolve_pet_display_name(),
            series,
            rarity,
            persona: self.current_persona(),
            center_x: self.phys.x + (self.win_w as f32) * 0.5,
            foot_y,
            standing_hwnd: self.phys.standing_hwnd,
            work_left,
            work_right,
            is_grabbed: self.dragging && self.drag_moved,
            airborne: self.phys.airborne,
            is_busy: self.approval_card.is_open()
                || self.quick_chat.is_visible()
                || self.tray_menu.is_open(),
            just_landed: self.phys.just_landed,
        }
    }

    fn collect_all_social_actors(&self) -> Vec<SocialActorSnapshot> {
        let mut actors = Vec::new();
        if self.user_visible && !self.hidden_by_fullscreen && !self.is_meeting_dnd() {
            actors.push(self.build_main_social_snapshot());
        }
        actors.extend(
            self.companions
                .collect_social_snapshots(&self.catalog_entries, &self.personas),
        );
        actors
    }

    pub(crate) fn trigger_squad_encounter(&mut self) {
        let actors = self.collect_all_social_actors();
        let _ = self.social.trigger_squad_encounter(
            &actors,
            "main",
            &self.affinity,
            &self.settings.language,
        );
    }

    pub(crate) fn trigger_pair_encounter(&mut self, id_a: &str, id_b: &str) {
        let actors = self.collect_all_social_actors();
        let _ = self.social.trigger_pair_encounter(
            id_a,
            id_b,
            &actors,
            &self.affinity,
            &self.settings.language,
        );
    }

    pub(crate) fn trigger_circle_encounter(&mut self, ids: [String; 3]) {
        let actors = self.collect_all_social_actors();
        let _ = self.social.trigger_circle_encounter(
            [&ids[0], &ids[1], &ids[2]],
            &actors,
            &self.affinity,
            &self.settings.language,
        );
    }

    fn step_social_director(&mut self, dt: f32, ghost_dim: bool) {
        let visible = self.user_visible && !self.hidden_by_fullscreen && !self.is_meeting_dnd();
        let quiet_mode =
            self.approval_card.is_open() || self.quick_chat.is_visible() || self.is_meeting_dnd();
        let os_idle_secs = crate::platform::sys::os_idle_secs();
        let actors = self.collect_all_social_actors();
        let mut dirs = self.social.step(
            dt,
            &actors,
            &self.affinity,
            &self.settings.language,
            quiet_mode,
            os_idle_secs,
            self.settings.living_idle,
            &self.settings.social_frequency,
        );
        if let Some(dir) = dirs.remove("main") {
            let is_grabbed = self.dragging && self.drag_moved;
            if !is_grabbed {
                let prev_locked = self
                    .social_main_dir
                    .as_ref()
                    .is_some_and(|d| d.hold_roam || d.target_x.is_some() || d.clip_override.is_some());
                let steer_dt = if prev_locked { dt } else { 0.0 };
                apply_social_directive(
                    &mut self.phys,
                    &mut self.particles,
                    &dir,
                    self.win_w,
                    steer_dt,
                    &self.scr,
                    76.0,
                );
            }
            self.social_main_bubble = dir.bubble_text.clone();
            self.social_main_dir = Some(dir);
        } else {
            self.social_main_dir = None;
            self.social_main_bubble = None;
        }
        self.companions.apply_social_directives(
            &dirs,
            dt,
            visible,
            &self.settings,
            ghost_dim,
        );
    }

    pub(crate) fn step_companions(&mut self, dt: f32) {
        let comp_hits = self.companions.step_and_draw(&CompanionStepCtx {
            dt,
            visible: self.user_visible && !self.hidden_by_fullscreen && !self.is_meeting_dnd(),
            allow_topmost_assert: !self.in_menu && !self.tray_menu.is_open(),
            settings: &self.settings,
            barriers: &self.barriers,
            screen: &self.scr,
            poses: &self.poses,
            personas: &self.personas,
        });
        for hit in comp_hits {
            self.settings.pet_count += hit.pet_increment;
            self.pet_count_dirty = true;
        }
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
        let social_locks_roam = self
            .social_main_dir
            .as_ref()
            .is_some_and(|d| d.hold_roam || d.target_x.is_some() || d.clip_override.is_some());
        let step_ctx = StepCtx {
            dt,
            win_w: self.win_w,
            pet_w: self.pet_size,
            foot_offset: foot_off,
            floor_win_y,
            scr: &self.scr,
            barriers: &self.barriers,
            free_roam: self.settings.free_roam && !hold_still && !social_locks_roam,
            window_physics: self.settings.window_physics,
            is_grabbed,
            phase,
        };
        self.phys.step(&step_ctx);
        if !is_grabbed {
            self.phys.clamp_to_screen(&self.scr, self.win_w, foot_off);
        }
        if !self.phys.airborne {
            self.fall_quote_shown = false;
        } else if !is_grabbed && self.phys.vy > 360.0 && !self.fall_quote_shown {
            self.fall_quote_shown = true;
            let q = self.pick_pet_quote("falling", 0, None);
            if !q.is_empty() {
                self.local_bubble = Some((q, now + std::time::Duration::from_secs_f32(2.6)));
            }
        }
        if self.phys.just_landed_impact >= 220.0 {
            let spec = self.current_persona();
            let q = self.pick_pet_quote("landedHard", 0, None);
            if !q.is_empty() {
                self.local_bubble = Some((q, now + std::time::Duration::from_secs_f32(2.8)));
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

    fn update_hover_dock(&mut self, now: Instant, alt_down: bool, is_grabbed: bool, foot_off: i32) {
        let can_dock = self.settings.show_hover_dock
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
        if self.is_meeting_dnd() || !self.user_visible || self.hidden_by_fullscreen {
            return;
        }
        let now = Instant::now();
        let dt = (now - self.last_frame_t).as_secs_f32().clamp(0.005, 0.05);
        self.last_frame_t = now;
        let ghost_alt_active = self.sync_ghost_clickthrough();

        let is_grabbed = self.dragging && self.drag_moved;
        self.update_grab_bubble(now, is_grabbed);

        let foot_off = self.foot_offset();
        self.step_physics_and_particles(now, dt, is_grabbed, foot_off);
        self.step_companions(dt);
        let ghost_dim = self.settings.ghost_mode && !ghost_alt_active;
        self.step_social_director(dt, ghost_dim);
        self.update_hover_dock(now, ghost_alt_active, is_grabbed, foot_off);

        let mut clip = self.phys.active_clip(
            is_grabbed,
            self.player.has_clip("grab"),
            self.player.has_clip("fall"),
            self.settings.static_idle,
        );
        if !self.phys.can_sit(&self.scr) && self.player.is_seated(clip) {
            clip = "idle";
        }

        let sprite_h = ((self.pet_h as f32) * 1.06).round() as usize;
        let sprite_w = ((sprite_h as f32) * self.player.ideal_aspect())
            .round()
            .clamp(sprite_h as f32, (self.win_w.max(sprite_h as i32)) as f32) as usize;
        self.sprite_w = sprite_w;
        self.sprite_h = sprite_h;
        self.player.step_and_render_rgba(
            clip,
            dt,
            self.phys.facing_left,
            sprite_w,
            sprite_h,
            &mut self.sprite_rgba,
        );
        let (vis_top, raw_bot) = compute_visible_vbounds(&self.sprite_rgba, sprite_w, sprite_h);
        let vis_bot = if vis_top == 0 && raw_bot == sprite_h && self.smooth_vis_bot > 0.0 {
            self.smooth_vis_bot.round() as usize
        } else {
            self.smooth_visible_bottom(raw_bot)
        };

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
            now,
            (cw as u32, ch as u32),
            cx,
            head_y,
            foot_off,
            ghost_alt_active,
        );
        if self.settings.ghost_mode && !ghost_alt_active {
            for ch in self.canvas_rgba.iter_mut() {
                *ch = ((*ch as u32 * 209) >> 8) as u8;
            }
        }
        self.surface.present_rgba(&self.canvas_rgba);

        let pt_dst = POINT {
            x: self.phys.x.round() as i32,
            y: self.phys.y.round() as i32,
        };
        self.present_layered_window(pt_dst);
    }

    fn draw_hud_and_bubble(
        &mut self,
        now: Instant,
        csize: (u32, u32),
        cx: f32,
        head_y: f32,
        foot_off: i32,
        ghost_alt_ring: bool,
    ) {
        let bubble = self.current_bubble_text(now);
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
            bubble: bubble.as_deref(),
            metrics: &self.metrics,
            settings: &self.settings,
        };
        self.hud.draw_hud_cached(&mut self.canvas_rgba, &ctx);
    }
}
