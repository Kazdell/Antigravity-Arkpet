//! Shell, overlay, theme, workspace-delete confirmation, and companion command handlers
//! split from `dispatch.rs` to keep modules well below the 800-LOC ceiling.

use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::super::widgets::overlay_state::ActiveOverlay;
use super::super::{HitCmd, ShellCmd, StudioAction, StudioWindow};

const WS_DELETE_CONFIRM_SECS: u64 = 3;

impl StudioWindow {
    pub(super) fn handle_shell_cmd(&mut self, cmd: ShellCmd) {
        match cmd {
            ShellCmd::TogglePresetPopover => {
                let anchor = self.overlay.preset_btn_rect;
                Self::overlay_toggle(&mut self.overlay.active, ActiveOverlay::PresetPopover { anchor });
                self.sync_child_edits();
                self.invalidate();
            }
            ShellCmd::ApplyWorkspacePreset(idx) => {
                self.overlay.active = ActiveOverlay::None;
                self.sync_child_edits();
                let mut patch = Map::new();
                let label = match idx {
                    0 => {
                        self.settings.ghost_mode = true;
                        self.settings.desktop_hud_style = "off".to_string();
                        self.settings.ram_alert_enabled = false;
                        patch.insert("ghostMode".into(), Value::from(true));
                        patch.insert("desktopHudStyle".into(), Value::from("off"));
                        patch.insert("ramAlertEnabled".into(), Value::from(false));
                        self.tr("Yên tĩnh", "Quiet Focus", "安静专注")
                    }
                    1 => {
                        self.settings.ghost_mode = false;
                        self.settings.ram_alert_enabled = true;
                        if self.settings.desktop_hud_style == "off" {
                            self.settings.desktop_hud_style = "compact".to_string();
                            patch.insert("desktopHudStyle".into(), Value::from("compact"));
                        }
                        if !self.pet_visible {
                            let _ = self.action_tx.send(StudioAction::ToggleVisible);
                        }
                        patch.insert("ghostMode".into(), Value::from(false));
                        patch.insert("ramAlertEnabled".into(), Value::from(true));
                        "AI Hub"
                    }
                    2 => {
                        self.settings.ghost_mode = true;
                        self.settings.desktop_size = 112;
                        self.settings.ram_alert_enabled = true;
                        self.settings.ram_alert_used_pct = 85;
                        patch.insert("ghostMode".into(), Value::from(true));
                        patch.insert("ramAlertEnabled".into(), Value::from(true));
                        patch.insert("ramAlertUsedPct".into(), Value::from(85));
                        let _ = self.action_tx.send(StudioAction::SetSize(112));
                        self.tr("Game nhẹ", "Game Light", "轻量游戏")
                    }
                    _ => return,
                };
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.set_banner(format!("Preset: {label}"), true);
            }
            ShellCmd::RescuePet => {
                if !self.pet_visible {
                    let _ = self.action_tx.send(StudioAction::ToggleVisible);
                }
                if self.settings.ghost_mode {
                    self.settings.ghost_mode = false;
                    self.patch_setting("ghostMode", Value::from(false));
                }
                let _ = self.action_tx.send(StudioAction::GatherCompanions);
                self.set_banner(
                    self.tr(
                        "Đã gọi Pet về màn hình & tắt xuyên chuột.",
                        "Pet rescued & click-through disabled.",
                        "已召回宠物并关闭穿透。",
                    ),
                    true,
                );
            }
            ShellCmd::QuickToggleMochaLatte => {
                use crate::core::settings::{CatppuccinFlavor, ThemeMode};
                let going_light = self.effective_theme().is_dark();
                let (mode, flavor) = if going_light {
                    (ThemeMode::Light, CatppuccinFlavor::Latte)
                } else {
                    (ThemeMode::Dark, CatppuccinFlavor::Mocha)
                };
                self.settings.ui_theme_mode = Some(mode);
                self.settings.ui_theme = flavor;
                if going_light {
                    self.settings.ui_light_theme = Some(flavor);
                    if let Ok(v) = serde_json::to_value(flavor) {
                        self.patch_setting("uiLightTheme", v);
                    }
                } else {
                    self.settings.ui_dark_theme = Some(flavor);
                    if let Ok(v) = serde_json::to_value(flavor) {
                        self.patch_setting("uiDarkTheme", v);
                    }
                }
                if let Ok(v) = serde_json::to_value(mode) {
                    self.patch_setting("uiThemeMode", v);
                }
                if let Ok(v) = serde_json::to_value(flavor) {
                    self.patch_setting("uiTheme", v);
                }
                self.refresh_theme_resources();
                self.invalidate();
            }
        }
    }

    pub(super) fn handle_companion_and_shell_cmd(&mut self, cmd: HitCmd) -> Option<HitCmd> {
        match cmd {
            HitCmd::DismissOverlay => {
                self.dismiss_all_overlays();
                self.invalidate();
                None
            }
            HitCmd::DismissToast(idx) => {
                if idx < self.overlay.toasts.len() {
                    self.overlay.toasts.remove(idx);
                    self.invalidate();
                }
                None
            }
            HitCmd::RequestDeleteWorkspace(id) => {
                let now = Instant::now();
                let confirmed = self
                    .overlay
                    .pending_delete_ws
                    .as_ref()
                    .is_some_and(|(pid, until)| pid == &id && now < *until);
                if confirmed {
                    self.overlay.pending_delete_ws = None;
                    self.dispatch_workspace_cmd(HitCmd::DeleteWorkspace(id));
                } else {
                    self.overlay.pending_delete_ws =
                        Some((id, now + Duration::from_secs(WS_DELETE_CONFIRM_SECS)));
                    self.invalidate();
                }
                None
            }
            HitCmd::AddRandCompanion => {
                let _ = self.action_tx.send(StudioAction::AddCompanion(None));
                self.invalidate();
                None
            }
            HitCmd::ClearCompanions => {
                let _ = self.action_tx.send(StudioAction::ClearCompanions);
                self.invalidate();
                None
            }
            HitCmd::GatherCompanions => {
                let _ = self.action_tx.send(StudioAction::GatherCompanions);
                self.set_banner(
                    self.tr(
                        "Đã triệu hồi các Pet về gần Main Pet!",
                        "Gathered companions near Main Pet!",
                        "已将副宠召集到主宠身边！",
                    ),
                    true,
                );
                None
            }
            HitCmd::ShuffleSwarmModels => {
                let _ = self.action_tx.send(StudioAction::ShuffleSwarmModels);
                self.set_banner(
                    self.tr(
                        "Đã đổi ngẫu nhiên nhân vật Swarm!",
                        "Shuffled Swarm companion skins!",
                        "已随机更换 Swarm 角色！",
                    ),
                    true,
                );
                None
            }
            HitCmd::SetSwarmMax(n) => {
                self.settings.swarm_max_companions = n;
                self.patch_setting("swarmMaxCompanions", Value::from(n));
                self.invalidate();
                None
            }
            HitCmd::SetSocialFrequency(freq) => {
                self.settings.social_frequency = freq.to_string();
                self.patch_setting("socialFrequency", Value::from(freq));
                self.invalidate();
                None
            }
            HitCmd::RemoveCompanion(pid) => {
                let _ = self.action_tx.send(StudioAction::RemoveCompanion(pid));
                self.invalidate();
                None
            }
            HitCmd::ToggleSwarmCompanions => {
                self.settings.swarm_companions = !self.settings.swarm_companions;
                self.patch_setting("swarmCompanions", Value::from(self.settings.swarm_companions));
                self.invalidate();
                None
            }
            HitCmd::ToggleSwarmFocus => {
                let next = !(self.settings.swarm_stand_still_when_working
                    && self.settings.swarm_lock_interact_when_working);
                self.settings.swarm_stand_still_when_working = next;
                self.settings.swarm_lock_interact_when_working = next;
                self.settings.swarm_show_badges = true;
                self.settings.swarm_sync_main_phase = next;
                let mut patch = Map::new();
                patch.insert("swarmStandStillWhenWorking".into(), Value::from(next));
                patch.insert("swarmLockInteractWhenWorking".into(), Value::from(next));
                patch.insert("swarmShowBadges".into(), Value::from(true));
                patch.insert("swarmSyncMainPhase".into(), Value::from(next));
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.invalidate();
                None
            }
            HitCmd::ToggleSidebar => {
                if self.win_w <= self.os_dpi_scale.dp(1000) && !self.settings.sidebar_collapsed {
                    self.sidebar_auto_collapsed = !self.sidebar_auto_collapsed;
                } else {
                    let next = !self.settings.sidebar_collapsed;
                    self.settings.sidebar_collapsed = next;
                    self.sidebar_auto_collapsed = false;
                    self.patch_setting("sidebarCollapsed", Value::from(next));
                }
                self.anim_set_sidebar_expanded(!self.is_sidebar_collapsed());
                self.ensure_anim_timer();
                self.sync_child_edits();
                self.invalidate();
                None
            }
            HitCmd::ToggleDevMode => {
                let next = !self.settings.is_dev_mode();
                self.settings.dev_mode = Some(next);
                self.patch_setting("devMode", Value::from(next));
                self.anim_set_dev_reveal(next);
                self.ensure_anim_timer();
                let fallback = Self::dev_mode_fallback_tab(next, self.tab);
                if fallback != self.tab {
                    self.tab = fallback;
                    self.sync_child_edits();
                }
                self.invalidate();
                None
            }
            HitCmd::ToggleThemeDropdown => {
                let anchor = self.overlay.theme_btn_rect;
                Self::overlay_toggle(&mut self.overlay.active, ActiveOverlay::ThemeDropdown { anchor });
                self.sync_child_edits();
                self.invalidate();
                None
            }
            HitCmd::SetThemeMode(mode) => {
                self.settings.ui_theme_mode = Some(mode);
                if let Ok(v) = serde_json::to_value(mode) {
                    self.patch_setting("uiThemeMode", v);
                }
                let resolved = self.settings.resolved_theme(self.os_dark_mode);
                self.settings.ui_theme = resolved;
                if let Ok(v) = serde_json::to_value(resolved) {
                    self.patch_setting("uiTheme", v);
                }
                self.refresh_theme_resources();
                self.invalidate();
                None
            }
            HitCmd::SetThemeFlavor(flavor) => {
                self.settings.ui_theme = flavor;
                if let Ok(v) = serde_json::to_value(flavor) {
                    self.patch_setting("uiTheme", v);
                }
                if flavor.is_dark() {
                    self.settings.ui_dark_theme = Some(flavor);
                    if let Ok(v) = serde_json::to_value(flavor) {
                        self.patch_setting("uiDarkTheme", v);
                    }
                } else {
                    self.settings.ui_light_theme = Some(flavor);
                    if let Ok(v) = serde_json::to_value(flavor) {
                        self.patch_setting("uiLightTheme", v);
                    }
                }
                self.refresh_theme_resources();
                self.invalidate();
                None
            }
            HitCmd::SetThemeAccent(accent) => {
                self.settings.ui_accent = accent;
                if let Ok(v) = serde_json::to_value(accent) {
                    self.patch_setting("uiAccent", v);
                }
                self.refresh_theme_resources();
                self.invalidate();
                None
            }
            HitCmd::ToggleCmdPalette => {
                self.overlay.cmd_palette_query.clear();
                self.overlay.cmd_palette_sel = 0;
                Self::overlay_toggle(&mut self.overlay.active, ActiveOverlay::CmdPalette);
                self.sync_child_edits();
                self.invalidate();
                None
            }
            HitCmd::AdjustPetOpacity(delta) => {
                let v = (self.settings.pet_opacity as i32 + delta).clamp(35, 100) as u8;
                self.settings.pet_opacity = v;
                self.patch_setting("petOpacity", Value::from(v));
                self.invalidate();
                None
            }
            HitCmd::AdjustTaskbarYOffset(delta) => {
                let v = (self.settings.taskbar_y_offset + delta).clamp(-24, 24);
                self.settings.taskbar_y_offset = v;
                self.patch_setting("taskbarYOffset", Value::from(v));
                self.invalidate();
                None
            }
            HitCmd::AdjustCompanionScale(delta) => {
                let v = (self.settings.companion_scale as i32 + delta).clamp(75, 100) as u8;
                self.settings.companion_scale = v;
                self.patch_setting("companionScale", Value::from(v));
                self.invalidate();
                None
            }
            HitCmd::SetHudStyle(st) => {
                self.settings.desktop_hud_style = st.to_string();
                self.patch_setting("desktopHudStyle", Value::from(st));
                self.invalidate();
                None
            }
            HitCmd::ToggleMcpGuide => {
                self.mcp_sessions_ui.detail_subtab = 0;
                self.invalidate();
                None
            }
            HitCmd::Shell(sc) => {
                self.handle_shell_cmd(sc);
                None
            }
            other => Some(other),
        }
    }
}
