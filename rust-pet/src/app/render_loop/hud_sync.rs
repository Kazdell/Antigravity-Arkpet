use std::time::Instant;

use super::*;

impl AppState {
    pub(crate) fn poll_antigravity_sync(&mut self) {
        let now = Instant::now();
        if self.user_visible && !self.hidden_by_fullscreen && !self.is_power_paused() {
            let cx = self.phys.x.round() as i32 + self.win_w / 2;
            let cy = self.phys.y.round() as i32 + self.win_h / 2;
            let is_grabbed = self.dragging && self.drag_moved;
            if !is_grabbed && (self.topmost_tick.is_multiple_of(2) || !self.scr.contains_point(cx, cy)) {
                self.scr = query_screen_metrics(cx, cy, self.settings.multi_monitor);
                if self.settings.window_physics {
                    self.barriers = crate::engine::physics::enumerate_window_barriers_filtered(
                        self.hwnd,
                        &self.settings.window_blacklist,
                    );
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

        self.drain_telemetry_events();
        self.drain_quick_chat_and_agy();
        self.sync_pomodoro_hud(now);
        self.sync_prts_overlay_banner();
        self.sync_timer_cadence();
    }

    #[allow(dead_code)]
    pub(crate) fn set_pomodoro_ring_snapshot(&mut self, ring: Option<(f32, bool)>) {
        self.hud.set_pomodoro_ring(ring);
    }

    /// Pure-data HUD hint for long AI/dev runs (no compile-time cross-import on N3 modules).
    #[allow(dead_code)]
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
        let key = (state_id << 56) | (st.actions_done & 0x00FF_FFFF_FFFF_FFFF);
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
                    format!("PRTS // PAUSED · R-CLICK PET TO RESUME · {} ACT", st.actions_done)
                } else {
                    format!("PRTS // DESKTOP INTERACT · {tag} · {} ACT", st.actions_done)
                };
                let bounds = crate::platform::desktop_ctl::dpi::enum_monitors()
                    .ok()
                    .and_then(|ms| {
                        crate::platform::desktop_ctl::dpi::select_monitor(&ms, None)
                            .map(|m| m.bounds)
                    });
                bounds.map(|b| (b, crate::ui::overlay::SessionHudBanner { label, is_amber }))
            }
            _ => None,
        };
        self.prts_overlay.set_session_banner(banner);
    }

    pub(super) fn sync_fullscreen_visibility(&mut self) {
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
        self.push_mcp_pet_status();
        if self.studio_win.is_visible() {
            self.sync_studio_shared();
        }
        self.refresh_tray_badge(false);
    }

    pub(super) fn check_due_alarms(&mut self, now: Instant) {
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
}
