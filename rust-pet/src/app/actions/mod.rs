mod chat_actions;
mod ipc_actions;
mod menu_actions;

use serde_json::{Map, Value};
use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE};

use crate::app::{AppState, HOTKEY_ID_QUICK_CHAT};
use crate::core::settings::{
    load_settings, patch_settings_atomic, PetSettings, SnapshotMetrics,
};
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

    pub(crate) fn patch_setting(&self, key: &str, value: Value) {
        let mut m = Map::new();
        m.insert(key.into(), value);
        patch_settings_atomic(&self.rt_dir, m);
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

    pub(crate) fn apply_snapshot_result(&mut self, metrics: SnapshotMetrics, merged_st: PetSettings) {
        let prev_pet = self.metrics.pet_id.clone();
        let prev_top = self.settings.always_on_top;
        let prev_hud = self.settings.desktop_hud_style.clone();
        let prev_sz = self.pet_size;
        self.metrics = metrics;
        self.settings = merged_st;
        if self.settings.desktop_size != prev_sz || self.settings.desktop_hud_style != prev_hud {
            self.apply_size(self.settings.desktop_size, false);
        }
        if prev_top != self.settings.always_on_top {
            self.apply_topmost();
        }
        if !self.metrics.pet_id.is_empty()
            && self.metrics.pet_id != prev_pet
            && self.metrics.pet_id != self.settings.pet_id
        {
            let pid = self.metrics.pet_id.clone();
            let dname = self.metrics.pet_display_name.clone();
            self.switch_pet_by_id(&pid, &dname, false);
        }
        self.push_mcp_pet_status();
        self.broadcast_state_sync();
    }

    pub(crate) fn apply_hot_settings(&mut self) {
        let prev_top = self.settings.always_on_top;
        let prev_sz = self.pet_size;
        let prev_hud = self.settings.desktop_hud_style.clone();
        let prev_hk = self.registered_hotkey.clone();
        self.settings = load_settings(&self.rt_dir);
        if self.settings.desktop_size != prev_sz || self.settings.desktop_hud_style != prev_hud {
            self.apply_size(self.settings.desktop_size, false);
        }
        if self.settings.always_on_top != prev_top {
            self.apply_topmost();
        }
        if self.settings.global_hotkey != prev_hk {
            unregister_global_hotkey(self.hwnd, HOTKEY_ID_QUICK_CHAT);
            register_global_hotkey(self.hwnd, HOTKEY_ID_QUICK_CHAT, &self.settings.global_hotkey);
            self.registered_hotkey = self.settings.global_hotkey.clone();
        }
        self.broadcast_state_sync();
    }

    fn save_companions(&mut self) {
        let val = serde_json::to_value(&self.settings.companion_pets).unwrap_or(Value::Array(vec![]));
        self.patch_setting("companionPets", val);
        self.companions.sync_desired(
            &self.settings,
            &self.metrics,
            &self.catalog_entries,
            &self.settings.language,
        );
    }

    pub(crate) fn add_companion_pet(&mut self, opt_pid: Option<String>) {
        let max_c = self.settings.swarm_max_companions.clamp(1, 5) as usize;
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
            &self.catalog_entries,
            &main_pid,
            &mut self.settings,
        ) {
            let val = serde_json::to_value(&self.settings.swarm_pet_models)
                .unwrap_or(Value::Array(vec![]));
            self.patch_setting("swarmPetModels", val);
        }
    }
}
