use std::time::{Duration, Instant};

use serde_json::Value;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, WM_CLOSE,
};

use crate::app::{list_all_cached_models, AppState};
use crate::core::settings::patch_settings_atomic;
use crate::engine::catalog::load_catalog;
use crate::platform::sys::{
    open_or_focus_gemini_app, wake_or_focus_antigravity,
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
            TrayAction::ForceReconnectMcp => {
                let _ = self.mcp.force_reconnect_async();
            }
            TrayAction::ToggleCurrentFavorite => self.toggle_current_favorite(),
            TrayAction::RandomModel => self.switch_random_model(),
            TrayAction::SelectPet(pid, lbl) => self.switch_pet_by_id(&pid, &lbl, true),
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
            TrayAction::SetSize(sz) => self.apply_size(sz, true),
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
            TrayAction::FlushRam(mode) => {
                if !self.ram_flush_busy {
                    self.ram_flush_busy = true;
                    self.ram_flush_rx =
                        Some(crate::platform::sys::memory::request_elevated_flush_async(mode));
                }
            }
            TrayAction::ToggleRamAlert => {
                self.settings.ram_alert_enabled = !self.settings.ram_alert_enabled;
                self.patch_setting("ramAlertEnabled", Value::from(self.settings.ram_alert_enabled));
            }
            TrayAction::ToggleRamAlertMode => {
                let next = if self.settings.ram_alert_mode.eq_ignore_ascii_case("fixed") {
                    "percent"
                } else {
                    "fixed"
                };
                self.settings.ram_alert_mode = next.to_string();
                self.patch_setting("ramAlertMode", Value::from(next));
            }
            TrayAction::DropAdmin => {
                if self.perform_privilege_hotswitch(false) {
                    return true;
                }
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
                    self.settings.windows_startup = en;
                    self.patch_setting("windowsStartup", Value::from(en));
                    if let Err(e) = crate::platform::sys::apply_windows_startup_setting(
                        en,
                        self.settings.dev_admin_enabled,
                        &self.rt_dir,
                    ) {
                        crate::core::record_diagnostic("elevation", &e);
                    }
                }
                StudioAction::ToggleDevAdmin(en) => {
                    let _ = self.perform_privilege_hotswitch(en);
                }
                StudioAction::ForceReconnectMcp => {
                    // Already triggered non-blocking from StudioWindow::handle_force_reconnect_mcp;
                    // refresh shared status snapshot on next tick.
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

    /// Wave 16D (SP-2 rev 1.3): Lossless Elevate <-> De-elevate hot-switch.
    /// Spawns child first (child blocks on `--wait-pid <old_pid>` before acquiring mutex),
    /// tearing down MCP/IPC/mutex ONLY after spawn succeeds so UAC cancel is 100% lossless.
    pub(crate) fn perform_privilege_hotswitch(&mut self, elevate: bool) -> bool {
        use crate::platform::sys::elevation::{is_elevated, relaunch_deelevated, relaunch_elevated};
        if elevate == is_elevated() {
            return false;
        }
        self.assistant.flush_mcp_sessions();
        self.flush_pet_count();
        let res = if elevate {
            relaunch_elevated(&[])
        } else {
            relaunch_deelevated(&[])
        };
        match res {
            Ok(()) => {
                self.settings.dev_admin_enabled = elevate;
                self.patch_setting("devAdminEnabled", Value::from(elevate));
                if let Err(e) = crate::platform::sys::apply_windows_startup_setting(
                    self.settings.windows_startup,
                    elevate,
                    &self.rt_dir,
                ) {
                    crate::core::record_diagnostic("elevation", &e);
                }
                self.mcp.shutdown_listener_preserve_tunnel();
                let _ = self.ipc.take();
                let _ = self.instance_guard.take();
                self.tray_menu.close();
                unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
                true
            }
            Err(e) => {
                crate::core::record_diagnostic("elevation", &format!("hot-switch(elevate={elevate}) failed: {e}"));
                false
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
                HoverDockCmd::ToggleGhost => {
                    self.settings.ghost_mode = !self.settings.ghost_mode;
                    self.patch_setting("ghostMode", Value::from(self.settings.ghost_mode));
                    self.sync_studio_shared();
                }
                HoverDockCmd::ToggleFocusMode => {
                    self.settings.auto_hide_fullscreen = !self.settings.auto_hide_fullscreen;
                    self.patch_setting("autoHideFullscreen", Value::from(self.settings.auto_hide_fullscreen));
                    crate::platform::sys::invalidate_fullscreen_cache();
                    self.hover_dock.set_focus_mode_active(self.settings.auto_hide_fullscreen);
                    self.sync_fullscreen_visibility();
                    self.sync_studio_shared();
                }
                HoverDockCmd::RescuePet => {
                    let scr = crate::engine::physics::query_screen_metrics(0, 0, true);
                    let cx = (scr.work_left + scr.work_right - self.win_w) / 2;
                    let cy = (scr.work_top + scr.work_bottom - self.win_h) / 2;
                    self.phys.x = cx as f32;
                    self.phys.y = cy as f32;
                    self.phys.vx = 0.0;
                    self.phys.vy = 0.0;
                    self.settings.ghost_mode = false;
                    self.patch_setting("ghostMode", Value::from(false));
                    self.sync_studio_shared();
                }
                HoverDockCmd::OpenStudio => self.open_native_studio(),
            }
        }
    }
}
