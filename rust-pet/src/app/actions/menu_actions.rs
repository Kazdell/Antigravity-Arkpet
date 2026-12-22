use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, WM_CLOSE,
};

use crate::app::{list_all_cached_models, AppState};
use crate::core::settings::patch_settings_atomic;
use crate::engine::catalog::load_catalog;
use crate::platform::sys::{
    is_windows_startup_pointing_here, open_or_focus_gemini_app, set_windows_startup,
    wake_or_focus_antigravity,
};
use crate::ui::hover_dock::HoverDockCmd;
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
            TrayAction::SetPetAction(act_opt) => {
                match act_opt {
                    Some(ref clip) if self.pinned_action.as_deref() == Some(clip.as_str()) => {
                        self.pinned_action = None;
                        self.phys.clear_oneshot();
                    }
                    Some(clip) => {
                        self.phys.clear_oneshot();
                        if clip != "move" {
                            self.phys.pause_walk();
                        }
                        self.pinned_action = Some(clip);
                    }
                    None => {
                        self.pinned_action = None;
                        self.phys.clear_oneshot();
                    }
                }
            }
            TrayAction::AddRandomCompanion => self.add_companion_pet(None),
            TrayAction::GatherCompanions => self.gather_companions_and_encounter(),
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
            TrayAction::ToggleCaptureExclude => {
                self.settings.capture_exclude_pet = !self.settings.capture_exclude_pet;
                self.sync_desktop_control_settings();
                self.patch_setting("captureExcludePet", Value::from(self.settings.capture_exclude_pet));
            }
            TrayAction::ToggleStartup => {
                let next = !is_windows_startup_pointing_here();
                set_windows_startup(next);
                self.settings.windows_startup = next;
                self.patch_setting("windowsStartup", Value::from(next));
            }
            TrayAction::SetSize(sz) => self.apply_size(sz, true),
            TrayAction::SetHudStyle(st) => {
                self.settings.desktop_hud_style = st.clone();
                self.apply_size(self.pet_size, false);
                self.patch_setting("desktopHudStyle", Value::from(st));
            }
            TrayAction::SetMeetingDnd(mins) => self.apply_meeting_dnd(mins),
            TrayAction::PauseDesktopControl => {
                let _ = self.desktop_ctl.pause();
            }
            TrayAction::ResumeDesktopControl => {
                let _ = self.desktop_ctl.resume();
            }
            TrayAction::StopDesktopControl => {
                let _ = self.desktop_ctl.stop();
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
                StudioAction::GatherCompanions => self.gather_companions_and_encounter(),
                StudioAction::TestChemPair(a, b) => {
                    self.gather_companions_near_main();
                    self.trigger_pair_encounter(&a, &b);
                }
                StudioAction::TestChemCircle(ids) => {
                    self.gather_companions_near_main();
                    self.trigger_circle_encounter(ids);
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
                StudioAction::StopDesktopControl => self.stop_desktop_control(),
                StudioAction::SetPinnedConversation(id) => self.set_pinned_conversation(id),
                StudioAction::SetSize(sz) => self.apply_size(sz, true),
                StudioAction::SetLanguage(lc) => {
                    self.settings.language = lc.clone();
                    self.patch_setting("language", Value::from(lc.clone()));
                    self.sync_telemetry_prefs();
                    let cat = std::sync::Arc::new(load_catalog(&self.rig_data, &self.app_root, &lc));
                    self.catalog = cat;
                    self.companions.sync_desired(
                        &self.settings,
                        &self.metrics,
                        &self.catalog,
                        &self.settings.language,
                    );
                    self.quick_chat
                        .sync_snapshot(&self.metrics, &self.settings, &self.settings.language);
                }
                StudioAction::SetWindowsStartup(en) => {
                    set_windows_startup(en);
                    self.settings.windows_startup = en;
                    self.patch_setting("windowsStartup", Value::from(en));
                }
                StudioAction::CatalogReloaded => {
                    self.all_models = list_all_cached_models(&self.cache_root);
                    let cat = std::sync::Arc::new(load_catalog(
                        &self.rig_data,
                        &self.app_root,
                        &self.settings.language,
                    ));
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

    fn gather_companions_near_main(&mut self) {
        let main_cx = self.phys.x + (self.win_w as f32) * 0.5;
        self.companions.gather_near(
            main_cx,
            self.phys.standing_bar,
            &self.scr,
            &self.catalog,
            &self.personas,
        );
        self.social_main_dir = None;
        self.social_main_bubble = None;
    }

    fn gather_companions_and_encounter(&mut self) {
        self.gather_companions_near_main();
        self.trigger_squad_encounter();
    }

    pub(crate) fn apply_meeting_dnd(&mut self, mins: i32) {
        if mins < 0 {
            self.meeting_dnd_until = None;
            if self.user_visible && !self.hidden_by_fullscreen {
                unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
                self.apply_topmost();
            }
            self.step_companions(0.0);
            self.sync_timer_cadence();
            self.sync_studio_shared();
            return;
        }
        self.meeting_dnd_until = if mins == 0 {
            Some(None)
        } else {
            Some(Some(Instant::now() + Duration::from_secs((mins as u64) * 60)))
        };
        self.hover_dock.hide();
        self.hover_dwell_start = None;
        self.hover_leave_start = None;
        unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        self.step_companions(0.0);
        let anchor = self.pet_anchor();
        self.approval_card.poll_and_render(
            false,
            &self.settings.pet_approval_mode,
            false,
            false,
            &self.settings.language,
            anchor,
        );
        self.sync_timer_cadence();
        self.sync_studio_shared();
    }

    pub(crate) fn drain_hover_dock_cmds(&mut self) {
        let cmds = self.hover_dock.drain_cmds();
        for cmd in cmds {
            match cmd {
                HoverDockCmd::QuickChat => self.open_quick_chat(None),
                HoverDockCmd::NextFavorite => self.cycle_next_favorite_pet(),
                HoverDockCmd::ToggleGhost => {
                    self.settings.ghost_mode = !self.settings.ghost_mode;
                    self.patch_setting("ghostMode", Value::from(self.settings.ghost_mode));
                    self.sync_studio_shared();
                }
                HoverDockCmd::OpenStudio => self.open_native_studio(),
            }
        }
    }

    fn cycle_next_favorite_pet(&mut self) {
        if self.settings.favorite_pets.is_empty() {
            self.switch_random_model();
            return;
        }
        let favs = &self.settings.favorite_pets;
        let cur_idx = favs.iter().position(|id| id == &self.settings.pet_id);
        let next_idx = match cur_idx {
            Some(i) => (i + 1) % favs.len(),
            None => 0,
        };
        let next_id = favs[next_idx].clone();
        let display = self.resolve_pet_display(&next_id);
        self.switch_pet_by_id(&next_id, &display, true);
    }
}
