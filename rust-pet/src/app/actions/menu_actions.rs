use serde_json::Value;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, ShowWindow, SW_SHOWNOACTIVATE, WM_CLOSE};

use crate::app::{list_all_cached_models, AppState};
use crate::core::settings::patch_settings_atomic;
use crate::engine::catalog::load_catalog;
use crate::platform::sys::{
    is_windows_startup_pointing_here, open_or_focus_gemini_app, set_windows_startup,
    wake_or_focus_antigravity,
};
use crate::ui::studio::StudioAction;
use crate::ui::tray_menu::TrayAction;

impl AppState {
    pub(crate) fn drain_tray_actions(&mut self) {
        let mut any = false;
        while let Ok(act) = self.tray_rx.try_recv() {
            any = true;
            if self.handle_tray_action(act) {
                return;
            }
        }
        if any && self.tray_menu.is_open() {
            let snap = self.build_tray_snapshot();
            self.tray_menu.refresh_if_open(snap);
        }
        self.sync_studio_shared();
    }

    fn handle_tray_action(&mut self, act: TrayAction) -> bool {
        match act {
            TrayAction::ToggleVisible => self.toggle_visibility_state(),
            TrayAction::OpenStudio => self.open_native_studio(),
            TrayAction::QuickChat => self.open_quick_chat(None),
            TrayAction::ToggleFocusTimer => self.toggle_focus_timer(25),
            TrayAction::OpenIde => {
                let _ = wake_or_focus_antigravity();
            }
            TrayAction::OpenGemini => {
                std::thread::spawn(|| {
                    let _ = open_or_focus_gemini_app();
                });
            }
            TrayAction::ToggleCurrentFavorite => self.toggle_current_favorite(),
            TrayAction::RandomModel => self.switch_random_model(),
            TrayAction::SelectPet(pid, lbl) => self.switch_pet_by_id(&pid, &lbl, true),
            TrayAction::AddRandomCompanion => self.add_companion_pet(None),
            TrayAction::GatherCompanions => {
                self.companions
                    .gather_near(self.phys.x, self.phys.y, &self.scr, &self.personas);
            }
            TrayAction::ShuffleSwarmModels => self.shuffle_swarm_and_save(),
            TrayAction::ClearCompanions => self.clear_companion_pets(),
            TrayAction::RemoveCompanion(pid) => self.remove_companion_pet(&pid),
            TrayAction::ToggleRoam => {
                self.settings.free_roam = !self.settings.free_roam;
                self.patch_setting("freeRoam", Value::from(self.settings.free_roam));
            }
            TrayAction::TogglePhysics => {
                self.settings.window_physics = !self.settings.window_physics;
                self.patch_setting("windowPhysics", Value::from(self.settings.window_physics));
            }
            TrayAction::ToggleBubble => {
                self.settings.show_bubble = !self.settings.show_bubble;
                self.patch_setting("showBubble", Value::from(self.settings.show_bubble));
            }
            TrayAction::ToggleGhost => {
                self.settings.ghost_mode = !self.settings.ghost_mode;
                self.patch_setting("ghostMode", Value::from(self.settings.ghost_mode));
            }
            TrayAction::ToggleTopmost => {
                self.settings.always_on_top = !self.settings.always_on_top;
                self.apply_topmost();
                self.patch_setting("alwaysOnTop", Value::from(self.settings.always_on_top));
            }
            TrayAction::ToggleFullscreenHide => {
                self.settings.auto_hide_fullscreen = !self.settings.auto_hide_fullscreen;
                if !self.settings.auto_hide_fullscreen && self.hidden_by_fullscreen {
                    self.hidden_by_fullscreen = false;
                    if self.user_visible {
                        unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
                        self.apply_topmost();
                    }
                }
                self.patch_setting("autoHideFullscreen", Value::from(self.settings.auto_hide_fullscreen));
            }
            TrayAction::ToggleStartup => set_windows_startup(!is_windows_startup_pointing_here()),
            TrayAction::SetSize(sz) => self.apply_size(sz, true),
            TrayAction::SetHudStyle(st) => {
                self.settings.desktop_hud_style = st.clone();
                self.apply_size(self.pet_size, false);
                self.patch_setting("desktopHudStyle", Value::from(st));
            }
            TrayAction::Quit => {
                self.flush_pet_count();
                self.tray_menu.close();
                unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
                return true;
            }
        }
        false
    }

    pub(crate) fn drain_studio_ui_actions(&mut self) {
        let mut any = false;
        while let Ok(act) = self.studio_ui_rx.try_recv() {
            any = true;
            match act {
                StudioAction::SelectPet(pid, name) => self.switch_pet_by_id(&pid, &name, true),
                StudioAction::ToggleFavorite(pid) => self.toggle_favorite(pid),
                StudioAction::AddCompanion(opt) => self.add_companion_pet(opt),
                StudioAction::GatherCompanions => {
                    self.companions
                        .gather_near(self.phys.x, self.phys.y, &self.scr, &self.personas);
                }
                StudioAction::ShuffleSwarmModels => self.shuffle_swarm_and_save(),
                StudioAction::RemoveCompanion(pid) => self.remove_companion_pet(&pid),
                StudioAction::ClearCompanions => self.clear_companion_pets(),
                StudioAction::ToggleVisible => self.toggle_visibility_state(),
                StudioAction::OpenQuickChat => self.open_quick_chat(None),
                StudioAction::ApplySettingsPatch(patch) => {
                    patch_settings_atomic(&self.rt_dir, patch);
                    self.apply_hot_settings();
                }
                StudioAction::SetSize(sz) => self.apply_size(sz, true),
                StudioAction::SetLanguage(lc) => {
                    self.settings.language = lc.clone();
                    self.patch_setting("language", Value::from(lc.clone()));
                    let cat = std::sync::Arc::new(load_catalog(&self.rig_data, &self.app_root, &lc));
                    self.catalog_entries = cat.by_id.values().cloned().collect();
                    self.catalog = cat;
                    self.companions.sync_desired(
                        &self.settings,
                        &self.metrics,
                        &self.catalog_entries,
                        &self.settings.language,
                    );
                    self.quick_chat
                        .sync_snapshot(&self.metrics, &self.settings, &self.settings.language);
                }
                StudioAction::SetWindowsStartup(en) => set_windows_startup(en),
                StudioAction::CatalogReloaded => {
                    self.all_models = list_all_cached_models(&self.cache_root);
                    let cat = std::sync::Arc::new(load_catalog(
                        &self.rig_data,
                        &self.app_root,
                        &self.settings.language,
                    ));
                    self.catalog_entries = cat.by_id.values().cloned().collect();
                    self.catalog = cat;
                }
            }
        }
        if any {
            self.sync_studio_shared();
            if self.tray_menu.is_open() {
                let snap = self.build_tray_snapshot();
                self.tray_menu.refresh_if_open(snap);
            }
        }
    }
}
