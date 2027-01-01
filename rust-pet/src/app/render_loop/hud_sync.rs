use std::time::Instant;

use super::*;

impl AppState {
    pub(crate) fn poll_antigravity_sync(&mut self) {
        let now = Instant::now();
        if self.user_visible && !self.hidden_by_fullscreen && !self.is_power_paused() {
            let cx = self.phys.x.round() as i32 + self.win_w / 2;
            let cy = self.phys.y.round() as i32 + self.win_h / 2;
            let is_grabbed = self.dragging && self.drag_moved;
            let off_screen = !self.scr.contains_point(cx, cy);
            let is_moving_or_standing = self.phys.airborne
                || self.phys.vx.abs() > 0.1
                || self.phys.vy.abs() > 0.1
                || self.phys.standing_bar.is_some();
            if !is_grabbed
                && should_refresh_window_barriers(self.topmost_tick, is_moving_or_standing, off_screen)
            {
                self.scr = query_screen_metrics(cx, cy, self.settings.multi_monitor);
                if self.settings.window_physics {
                    self.barriers = crate::engine::physics::enumerate_window_barriers_filtered(
                        self.hwnd,
                        &self.settings.window_blacklist,
                    );
                } else {
                    self.barriers.clear();
                }
            } else if is_grabbed && off_screen {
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

        self.drain_telemetry_events();
        self.drain_quick_chat_and_agy();
        self.sync_pomodoro_hud(now);
        self.sync_prts_overlay_banner();
        self.sync_timer_cadence();
    }

    pub(crate) fn set_pomodoro_ring_snapshot(&mut self, ring: Option<(f32, bool)>) {
        self.hud.set_pomodoro_ring(ring);
    }

    /// Pure-data HUD hint for long AI/dev runs (no compile-time cross-import on N3 modules).
    pub(crate) fn apply_dev_reaction_hud_hint(&mut self, is_long_ai_run: bool) {
        if !is_long_ai_run || !self.settings.show_bubble {
            return;
        }
        if self.local_bubble.is_none() {
            let msg = match self.settings.language.as_str() {
                "en" => "Deep AI run in progress...",
                "zh" => "AI 正在深度处理中…",
                _ => "AI đang xử lý tác vụ dài...",
            };
            self.local_bubble = Some((
                msg.to_string(),
                Instant::now() + std::time::Duration::from_secs_f32(3.5),
            ));
        }
        self.push_pet_particle((self.win_w as f32) * 0.5, 76.0, crate::core::persona::ParticleKind::TechPulse);
    }

    pub(super) fn sync_pomodoro_hud(&mut self, now: Instant) {
        let ring = self.focus_until.and_then(|until| {
            let total = (self.focus_mins as f32) * 60.0;
            if total <= 0.0 {
                return None;
            }
            let rem = until.saturating_duration_since(now).as_secs_f32();
            Some(((rem / total).clamp(0.0, 1.0), true))
        });
        self.hud.set_pomodoro_ring(ring);
    }

    pub(super) fn sync_prts_overlay_banner(&self) {
        use crate::core::desktop_control::SessionState as S;
        use std::sync::atomic::{AtomicU64, Ordering};
        static LAST_BANNER_KEY: AtomicU64 = AtomicU64::new(u64::MAX);

        let st = self.desktop_ctl.status();
        let state_id = match st.state {
            S::Ready => 0u64,
            S::Running => 1u64,
            S::Reviewing => 2u64,
            S::Paused => 3u64,
            S::Stopped => 4u64,
        };
        let bounds = if matches!(st.state, S::Running | S::Reviewing | S::Paused) {
            crate::platform::desktop_ctl::dpi::enum_monitors()
                .ok()
                .and_then(|ms| {
                    crate::platform::desktop_ctl::dpi::select_monitor(&ms, None).map(|m| m.bounds)
                })
        } else {
            None
        };
        let key = banner_cache_key(
            state_id,
            st.actions_done,
            bounds.map(|b| (b.x, b.y, b.width as i32, b.height as i32)),
        );
        if LAST_BANNER_KEY.swap(key, Ordering::Relaxed) == key {
            return;
        }
        let banner = match st.state {
            S::Running | S::Reviewing | S::Paused => {
                let (tag, is_amber) = match st.state {
                    S::Running => ("LIVE", false),
                    S::Reviewing => ("REVIEW", false),
                    S::Paused => ("PAUSED", true),
                    _ => unreachable!(),
                };
                let label = if st.state == S::Paused {
                    format!("DESKTOP PAUSED · R-CLICK PET TO RESUME · {} ACT", st.actions_done)
                } else {
                    format!("DESKTOP CONTROL · {tag} · {} ACT", st.actions_done)
                };
                bounds.map(|b| (b, crate::ui::overlay::SessionHudBanner { label, is_amber }))
            }
            _ => None,
        };
        self.prts_overlay.set_session_banner(banner);
    }

    pub(crate) fn sync_fullscreen_visibility(&mut self) {
        let fs = self.settings.auto_hide_fullscreen && cached_fullscreen_app_active(self.hwnd);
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

    pub(super) fn maintain_topmost(&mut self) {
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

    pub(super) fn tick_slow_sync(&mut self, now: Instant) {
        self.antigravity_open = cached_antigravity_running();
        self.sync_fullscreen_visibility();
        let pause_telem = (!self.user_visible || self.hidden_by_fullscreen || self.is_meeting_dnd())
            && !self.studio_win.is_visible()
            && !self.quick_chat.is_visible();
        self.telemetry.set_paused(pause_telem);
        self.flush_pet_count();
        self.check_due_alarms(now);
        self.poll_sys_health(now);
        self.push_mcp_pet_status();
        let studio_open = self.studio_win.is_visible();
        if studio_open {
            self.sync_studio_shared();
        }
        let now_secs = now.duration_since(self.app_boot_t).as_secs();
        if self.was_studio_visible && !studio_open {
            self.ws_trim_gate.on_studio_closed(now_secs);
        }
        self.was_studio_visible = studio_open;
        if self
            .ws_trim_gate
            .should_trim(now_secs, studio_open, self.quick_chat.is_visible())
        {
            let _ = crate::platform::sys::memory::trim_process_working_set();
        }
        self.refresh_tray_badge(false);
    }

    pub(super) fn check_due_alarms(&mut self, now: Instant) {
        let lc = crate::core::i18n::I18nStore::normalize_lang(&self.settings.language);
        let due = self.assistant.pop_due_reminders();
        if !due.is_empty() {
            let first_txt = due.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(" · ");
            let msg = match lc {
                "en" => format!("Reminder: {first_txt}"),
                "zh" => format!("提醒：{first_txt}"),
                _ => format!("Nhắc nhở: {first_txt}"),
            };
            self.trigger_alarm(
                msg,
                now + std::time::Duration::from_secs_f32(6.0),
                true,
            );
        }
        if self.focus_until.is_some_and(|u| now >= u) {
            self.focus_until = None;
            let mins = self.focus_mins;
            let msg = match lc {
                "en" => format!("Completed {mins} min focus session! Take a short break!"),
                "zh" => format!("已完成 {mins} 分钟专注！稍微休息一下吧！"),
                _ => format!("Hoàn thành {mins} phút tập trung! Nghỉ ngơi chút nhé!"),
            };
            self.trigger_alarm(
                msg,
                now + std::time::Duration::from_secs_f32(5.5),
                false,
            );
        }
    }

    pub(super) fn trigger_alarm(&mut self, msg: String, until: Instant, add_particle: bool) {
        self.local_bubble = Some((msg, until));
        let dur = self.player.clip_duration("special").max(2.0);
        self.phys.set_oneshot("special", dur);
        if add_particle {
            let kind = self.current_persona().particle;
            self.push_pet_particle((self.win_w as f32) * 0.5, 76.0, kind);
        }
        if self.settings.sound_alert && !self.is_meeting_dnd() {
            play_subtle_chime();
        }
    }

    pub(super) fn current_bubble_text(&mut self, now: Instant) -> Option<String> {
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

    pub(super) fn update_grab_bubble(&mut self, now: Instant, is_grabbed: bool) {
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
            self.local_bubble =
                Some((q, now + std::time::Duration::from_secs_f32(LOCAL_BUBBLE_SECS)));
        }
    }

    pub(super) fn poll_sys_health(&mut self, now: Instant) {
        if let Some(rx) = self.cached_models_rx.as_ref() {
            match rx.try_recv() {
                Ok(models) => {
                    if !models.is_empty() {
                        self.all_models = models;
                    }
                    self.cached_models_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.cached_models_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = self.ram_flush_rx.as_ref() {
            match rx.try_recv() {
                Ok(rep) => {
                    self.ram_flush_busy = false;
                    self.ram_flush_rx = None;
                    self.ram_worker.request_refresh(false);
                    let lc = crate::core::i18n::I18nStore::normalize_lang(&self.settings.language);
                    let msg = if rep.cancelled {
                        crate::core::i18n::tr(
                            lc,
                            "Đã hủy cấp quyền dọn RAM.",
                            "RAM flush elevation cancelled.",
                            "已取消内存清理授权。",
                        )
                        .to_string()
                    } else if rep.ok {
                        let freed_mb = rep.after_avail_mb.saturating_sub(rep.before_avail_mb);
                        let freed_gb = freed_mb as f64 / 1024.0;
                        let avail_gb = rep.after_avail_mb as f64 / 1024.0;
                        match lc {
                            "en" => format!("Freed +{freed_gb:.1} GB · Avail {avail_gb:.1} GB"),
                            "zh" => format!("已释放 +{freed_gb:.1} GB · 可用 {avail_gb:.1} GB"),
                            _ => format!("Đã giải phóng +{freed_gb:.1} GB · Trống {avail_gb:.1} GB"),
                        }
                    } else {
                        let err = rep.error.as_deref().unwrap_or("error");
                        match lc {
                            "en" => format!("RAM flush failed: {err}"),
                            "zh" => format!("内存清理失败: {err}"),
                            _ => format!("Dọn RAM không thành công: {err}"),
                        }
                    };
                    if self.settings.show_bubble {
                        self.local_bubble = Some((msg, now + std::time::Duration::from_secs(5)));
                    }
                    if self.tray_menu.is_open() {
                        let snap = self.build_tray_snapshot();
                        self.tray_menu.refresh_if_open(snap);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.ram_flush_busy = false;
                    self.ram_flush_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        let snap = self.ram_worker.latest();
        let seq_changed = snap.seq != self.last_sys_seq;
        if seq_changed {
            self.cached_power_info = crate::platform::sys::ram_worker::read_system_power_status();
        }
        let pwr = self.cached_power_info;
        let want_ms = crate::platform::sys::ram_worker::recommended_poll_interval_ms(
            pwr.on_battery,
            pwr.battery_pct,
            pwr.power_saver,
            self.hidden_by_fullscreen,
            self.studio_win.is_system_tab_open(),
        );
        if want_ms != self.last_ram_interval_ms {
            self.last_ram_interval_ms = want_ms;
            self.ram_worker.set_interval_ms(want_ms);
        }

        if !seq_changed {
            return;
        }
        self.last_sys_seq = snap.seq;
        self.sys_ram = snap.ram.clone();
        let (top_exe, top_mb) = snap
            .top_procs
            .first()
            .map(|p| (p.exe_name.as_str(), p.working_set_mb.min(u32::MAX as u64) as u32))
            .unwrap_or(("", 0));
        if let Ok(mut ring) = self.ram_history.lock() {
            ring.push_snapshot_with_top(&self.sys_ram, top_exe, top_mb);
        }
        self.sys_top_procs = snap.top_procs.iter().take(5).cloned().collect();

        let cfg = crate::core::sys_health::RamAlertConfig::from_settings(&self.settings);
        let suppressed = self.is_meeting_dnd() || self.hidden_by_fullscreen;
        let now_secs = now.duration_since(self.app_boot_t).as_secs();
        if let Some(alert) = self.sys_health_mon.evaluate(&self.sys_ram, &cfg, suppressed, now_secs) {
            if self.settings.show_bubble {
                let msg = alert.format_bubble(&self.settings.language);
                self.local_bubble = Some((msg, now + std::time::Duration::from_secs(6)));
            }
        }
        if self.tray_menu.is_open() {
            let snap = self.build_tray_snapshot();
            self.tray_menu.refresh_if_open(snap);
        }
    }

    pub(super) fn update_hover_dock(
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
                self.hover_dock.set_focus_mode_active(self.settings.auto_hide_fullscreen);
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

    pub(super) fn draw_hud_and_bubble(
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

pub(super) fn should_refresh_window_barriers(
    topmost_tick: u32,
    is_moving_or_standing: bool,
    off_screen: bool,
) -> bool {
    if off_screen {
        true
    } else if is_moving_or_standing {
        topmost_tick.is_multiple_of(2)
    } else {
        topmost_tick.is_multiple_of(6)
    }
}

pub(super) fn banner_cache_key(
    state_id: u64,
    actions_done: u64,
    bounds: Option<(i32, i32, i32, i32)>,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [state_id, actions_done] {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if let Some((x, y, w, bh)) = bounds {
        for v in [1u64, x as u64, y as u64, w as u64, bh as u64] {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_cache_key_changes_with_monitor_bounds() {
        let k1 = banner_cache_key(1, 5, Some((0, 0, 1920, 1080)));
        let k2 = banner_cache_key(1, 5, Some((0, 0, 2560, 1440)));
        let k3 = banner_cache_key(1, 5, Some((1920, 0, 1920, 1080)));
        let k4 = banner_cache_key(1, 5, None);
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
        assert_ne!(k1, k4);
        assert_eq!(k1, banner_cache_key(1, 5, Some((0, 0, 1920, 1080))));
    }

    #[test]
    fn should_refresh_window_barriers_tiers() {
        assert!(should_refresh_window_barriers(1, false, true));
        assert!(should_refresh_window_barriers(0, true, false));
        assert!(!should_refresh_window_barriers(1, true, false));
        assert!(should_refresh_window_barriers(2, true, false));
        assert!(should_refresh_window_barriers(0, false, false));
        assert!(!should_refresh_window_barriers(2, false, false));
        assert!(!should_refresh_window_barriers(4, false, false));
        assert!(should_refresh_window_barriers(6, false, false));
    }
}