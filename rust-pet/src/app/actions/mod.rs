mod chat_actions;
mod ipc_actions;
mod menu_actions;

use serde_json::Value;
use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};

use crate::app::{AppState, HOTKEY_ID_QUICK_CHAT};
use crate::core::settings::{
    load_settings, PetSettings, SnapshotMetrics,
};
use crate::platform::desktop_ctl::capture::set_exclude_from_capture;
use crate::platform::sys::{register_global_hotkey, unregister_global_hotkey};

impl AppState {
    pub(crate) fn flush_pet_count(&mut self) -> bool {
        if !self.pet_count_dirty {
            return false;
        }
        self.pet_count_dirty = false;
        self.patch_setting("petCount", Value::from(self.settings.pet_count));
        true
    }

    pub(crate) fn set_visible(&mut self, vis: bool) {
        self.user_visible = vis;
        unsafe {
            ShowWindow(self.hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if vis {
            self.apply_topmost();
        }
        self.step_companions(0.0);
        self.sync_timer_cadence();
        self.sync_studio_shared();
    }

    pub(super) fn toggle_favorite(&mut self, pid: String) {
        if let Some(pos) = self.settings.favorite_pets.iter().position(|x| x == &pid) {
            self.settings.favorite_pets.remove(pos);
        } else {
            self.settings.favorite_pets.push(pid);
        }
        let val = serde_json::to_value(&self.settings.favorite_pets).unwrap_or(Value::Array(vec![]));
        self.patch_setting("favoritePets", val);
    }

    pub(super) fn toggle_current_favorite(&mut self) {
        let canonical_id = self
            .find_catalog_entry(&self.settings.pet_id)
            .map(|v| v.id.clone())
            .unwrap_or_else(|| self.settings.pet_id.clone());
        let target = if self.settings.favorite_pets.iter().any(|x| x == &self.settings.pet_id) {
            self.settings.pet_id.clone()
        } else {
            canonical_id
        };
        self.toggle_favorite(target);
    }

    pub(crate) fn drain_telemetry_events(&mut self) {
        let mut latest = None;
        while let Ok(item) = self.telemetry_rx.try_recv() {
            latest = Some(item);
        }
        if let Some((tm, clear_pin)) = latest {
            self.apply_telemetry_metrics(tm, clear_pin);
        }
    }

    pub(crate) fn apply_telemetry_metrics(&mut self, mut tm: SnapshotMetrics, clear_stale_pin: bool) {
        if clear_stale_pin && !self.settings.pinned_conversation_id.is_empty() {
            self.settings.pinned_conversation_id.clear();
            self.patch_setting("pinnedConversationId", Value::from(""));
            self.sync_telemetry_prefs();
        }
        // Live hook/IPC fields are not produced by telemetry: carry them over.
        let old = &self.metrics;
        tm.phase = old.phase.clone();
        tm.source = old.source.clone();
        tm.ark_clip = old.ark_clip.clone();
        tm.action = old.action.clone();
        tm.bubble = old.bubble.clone();
        tm.pet_id = old.pet_id.clone();
        tm.pet_display_name = old.pet_display_name.clone();
        tm.active_swarms = old.active_swarms.clone();
        if tm.cwd.is_empty() {
            tm.cwd = old.cwd.clone();
        }
        self.metrics = tm;
        self.push_mcp_pet_status();
        self.broadcast_state_sync();
    }

    pub(crate) fn sync_telemetry_prefs(&self) {
        self.telemetry
            .update_prefs(crate::core::telemetry::TelemetryPrefs::from_settings(&self.settings));
    }

    pub(crate) fn set_pinned_conversation(&mut self, conv_id: String) {
        self.settings.pinned_conversation_id = conv_id.clone();
        self.patch_setting("pinnedConversationId", Value::from(conv_id));
        self.sync_telemetry_prefs();
    }

    pub(crate) fn apply_snapshot_result(&mut self, metrics: SnapshotMetrics, merged_st: PetSettings) {
        let prev_metrics_pet = self.metrics.pet_id.clone();
        let prev_active_pet = self.settings.pet_id.clone();
        let prev_top = self.settings.always_on_top;
        let prev_hud = self.settings.desktop_hud_style.clone();
        let prev_sz = self.pet_size;
        let prev_ui = (
            self.settings.ui_theme,
            self.settings.ui_theme_mode,
            self.settings.ui_accent,
            self.settings.dev_mode,
            self.settings.sidebar_collapsed,
        );
        self.metrics = metrics;
        self.settings = merged_st;
        let ui_changed = prev_ui
            != (
                self.settings.ui_theme,
                self.settings.ui_theme_mode,
                self.settings.ui_accent,
                self.settings.dev_mode,
                self.settings.sidebar_collapsed,
            );
        if self.settings.desktop_size != prev_sz || self.settings.desktop_hud_style != prev_hud {
            self.apply_size(self.settings.desktop_size, false);
        }
        if prev_top != self.settings.always_on_top {
            self.apply_topmost();
        }
        if self.settings.pet_id != prev_active_pet {
            let pid = self.settings.pet_id.clone();
            let dname = self.resolve_pet_display(&pid);
            self.switch_pet_by_id(&pid, &dname, false);
        } else if !self.metrics.pet_id.is_empty()
            && self.metrics.pet_id != prev_metrics_pet
            && self.metrics.pet_id != self.settings.pet_id
        {
            let pid = self.metrics.pet_id.clone();
            let dname = self.metrics.pet_display_name.clone();
            self.switch_pet_by_id(&pid, &dname, false);
        }
        if ui_changed {
            self.sync_ui_theme_surfaces();
            self.sync_studio_shared();
        }
        self.push_mcp_pet_status();
        self.broadcast_state_sync();
    }

    pub(crate) fn apply_hot_settings(&mut self) {
        let prev_pet = self.settings.pet_id.clone();
        let prev_top = self.settings.always_on_top;
        let prev_sz = self.pet_size;
        let prev_hud = self.settings.desktop_hud_style.clone();
        let prev_hk = self.registered_hotkey.clone();
        let prev_ui = (
            self.settings.ui_theme,
            self.settings.ui_theme_mode,
            self.settings.ui_accent,
            self.settings.dev_mode,
            self.settings.sidebar_collapsed,
        );
        self.settings = load_settings(&self.rt_dir);
        let ui_changed = prev_ui
            != (
                self.settings.ui_theme,
                self.settings.ui_theme_mode,
                self.settings.ui_accent,
                self.settings.dev_mode,
                self.settings.sidebar_collapsed,
            );
        if self.settings.desktop_size != prev_sz || self.settings.desktop_hud_style != prev_hud {
            self.apply_size(self.settings.desktop_size, false);
        }
        if self.settings.always_on_top != prev_top {
            self.apply_topmost();
        }
        if self.settings.pet_id != prev_pet {
            let pid = self.settings.pet_id.clone();
            let dname = self.resolve_pet_display(&pid);
            self.switch_pet_by_id(&pid, &dname, false);
        }
        if self.settings.global_hotkey != prev_hk {
            unregister_global_hotkey(self.hwnd, HOTKEY_ID_QUICK_CHAT);
            let hk = self.settings.global_hotkey.trim();
            let disabled = hk.is_empty() || hk.eq_ignore_ascii_case("off") || hk.eq_ignore_ascii_case("none");
            let ok = if disabled {
                true
            } else {
                register_global_hotkey(self.hwnd, HOTKEY_ID_QUICK_CHAT, hk)
            };
            if !ok {
                crate::core::record_diagnostic("hotkey", &format!("register_global_hotkey failed for '{hk}'"));
            }
            crate::core::set_hotkey_registered_ok(ok);
            self.hotkey_ok = ok;
            self.registered_hotkey = self.settings.global_hotkey.clone();
        }
        if ui_changed {
            self.sync_ui_theme_surfaces();
            self.sync_studio_shared();
        }
        self.sync_desktop_control_settings();
        self.sync_telemetry_prefs();
        self.broadcast_state_sync();
    }

    pub(crate) fn sync_ui_theme_surfaces(&mut self) {
        let flavor = self
            .settings
            .resolved_theme(crate::platform::gfx::backdrop::BackdropKind::is_windows_dark_mode());
        let accent = self.settings.ui_accent;
        self.hover_dock.set_theme(flavor, accent);
        self.quick_chat.set_theme(flavor, accent);
        self.approval_card.set_theme(flavor, accent);
        self.prts_overlay.set_theme(flavor, accent);
    }

    fn sync_desktop_control_settings(&mut self) {
        self.desktop_ctl.set_remote_enabled(self.settings.desktop_control_enabled);
        let exclude = self.settings.capture_exclude_pet;
        set_exclude_from_capture(self.hwnd, exclude);
        self.approval_card.set_capture_excluded(true);
        self.hover_dock.set_capture_excluded(exclude);
        self.companions.sync_capture_excluded(exclude);
    }

    pub(crate) fn stop_desktop_control(&mut self) {
        let msg = match self.desktop_ctl.stop() {
            Ok(()) => "Desktop Control: STOPPED".to_string(),
            Err(e) => {
                crate::core::record_diagnostic("desktop_ctl", &format!("stop failed: {e}"));
                format!("Desktop Control: STOP ERROR ({})", e.code())
            }
        };
        self.local_bubble = Some((msg, std::time::Instant::now() + std::time::Duration::from_secs_f32(3.0)));
    }

    fn save_companions(&mut self) {
        self.settings.sync_companion_configs();
        let val = serde_json::to_value(&self.settings.companion_pets).unwrap_or(Value::Array(vec![]));
        self.patch_setting("companionPets", val);
        let cfg_val = serde_json::to_value(&self.settings.companion_configs).unwrap_or(Value::Array(vec![]));
        self.patch_setting("companion_configs", cfg_val);
        self.companions.sync_desired(
            &self.settings,
            &self.metrics,
            &self.catalog,
            &self.settings.language,
        );
    }

    pub(crate) fn add_companion_pet(&mut self, opt_pid: Option<String>) {
        let max_c = self
            .settings
            .swarm_max_companions
            .clamp(1, crate::core::constants::MAX_COMPANIONS as i32) as usize;
        if self.settings.companion_pets.len() >= max_c {
            return;
        }
        let chosen = opt_pid
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let mut pool: Vec<String> = self
                    .all_models
                    .iter()
                    .map(|k| format!("ark:{k}"))
                    .filter(|pid| {
                        pid != &self.settings.pet_id && !self.settings.companion_pets.contains(pid)
                    })
                    .collect();
                if pool.is_empty() {
                    return None;
                }
                let idx = (self.phys.next_rand_f32() * pool.len() as f32) as usize % pool.len();
                Some(pool.swap_remove(idx))
            });
        if let Some(pid) = chosen.filter(|p| !self.settings.companion_pets.contains(p)) {
            self.settings.companion_pets.push(pid);
            self.save_companions();
        }
    }

    pub(crate) fn remove_companion_pet(&mut self, pid: &str) {
        self.settings.companion_pets.retain(|x| x != pid);
        self.save_companions();
    }

    pub(crate) fn clear_companion_pets(&mut self) {
        self.settings.companion_pets.clear();
        self.save_companions();
    }

    pub(crate) fn pet_anchor(&self) -> (i32, i32, i32, i32) {
        (
            self.phys.x.round() as i32,
            self.phys.y.round() as i32,
            self.win_w,
            self.win_h,
        )
    }

    pub(super) fn toggle_visibility_state(&mut self) {
        if self.user_visible {
            self.set_visible(false);
        } else {
            self.bring_to_front();
        }
    }

    pub(super) fn shuffle_swarm_and_save(&mut self) {
        let main_pid = self.settings.pet_id.clone();
        if self.companions.shuffle_swarm_models(
            &self.catalog,
            &main_pid,
            &mut self.settings,
        ) {
            let val = serde_json::to_value(&self.settings.swarm_pet_models)
                .unwrap_or(Value::Array(vec![]));
            self.patch_setting("swarmPetModels", val);
        }
    }
}
