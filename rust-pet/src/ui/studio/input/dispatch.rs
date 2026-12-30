
use serde_json::{Map, Value};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SetWindowTextW, ShowWindow, SW_HIDE, SW_MINIMIZE, SW_SHOW,
};

use crate::platform::gfx::{wide_null, DibSurface};
use crate::platform::sys::{
    is_windows_startup_pointing_here, open_external_url, open_or_focus_gemini_app,
};

use super::super::{
    HitCmd, StudioAction, StudioTab, StudioWindow,
};

impl StudioWindow {
    pub(in crate::ui::studio) fn apply_user_title(&mut self, title: String, ok_msg_save: bool) {
        self.settings.user_title = title.clone();
        if !self.edit_user_title.is_null() {
            unsafe { SetWindowTextW(self.edit_user_title, wide_null(&title).as_ptr()) };
        }
        self.patch_setting("userTitle", Value::from(title.clone()));
        let msg = if ok_msg_save {
            format!("{}: {}", self.tr("Đã lưu xưng hô", "Title saved", "称呼已保存"), title)
        } else {
            format!("{}: {}", self.tr("Đã đặt lại xưng hô", "Title reset", "称呼已重置"), title)
        };
        self.set_banner(msg, true);
    }

    pub(in crate::ui::studio) fn patch_setting(&self, key: &str, val: Value) {
        let mut m = Map::new();
        m.insert(key.to_string(), val);
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
    }

    pub(in crate::ui::studio) fn toggle_setting(&mut self, k: &str) {
        let val = match k {
            "alwaysOnTop" => { self.settings.always_on_top = !self.settings.always_on_top; self.settings.always_on_top }
            "freeRoam" => { self.settings.free_roam = !self.settings.free_roam; self.settings.free_roam }
            "windowPhysics" => { self.settings.window_physics = !self.settings.window_physics; self.settings.window_physics }
            "multiMonitor" => { self.settings.multi_monitor = !self.settings.multi_monitor; self.settings.multi_monitor }
            "showShadow" => { self.settings.show_shadow = !self.settings.show_shadow; self.settings.show_shadow }
            "autoHideFullscreen" => { self.settings.auto_hide_fullscreen = !self.settings.auto_hide_fullscreen; self.settings.auto_hide_fullscreen }
            "ghostMode" => { self.settings.ghost_mode = !self.settings.ghost_mode; self.settings.ghost_mode }
            "translucentOnHover" => { self.settings.translucent_on_hover = !self.settings.translucent_on_hover; self.settings.translucent_on_hover }
            "snapToTaskbar" => { self.settings.snap_to_taskbar = !self.settings.snap_to_taskbar; self.settings.snap_to_taskbar }
            "hideMetricsOffline" => { self.settings.hide_metrics_offline = !self.settings.hide_metrics_offline; self.settings.hide_metrics_offline }
            "soundAlert" => { self.settings.sound_alert = !self.settings.sound_alert; self.settings.sound_alert }
            "wakeAntigravityOnChat" => { self.settings.wake_antigravity_on_chat = !self.settings.wake_antigravity_on_chat; self.settings.wake_antigravity_on_chat }
            "showBubble" => { self.settings.show_bubble = !self.settings.show_bubble; self.settings.show_bubble }
            "showDesktopQuotaRing" => { self.settings.show_desktop_quota_ring = !self.settings.show_desktop_quota_ring; self.settings.show_desktop_quota_ring }
            "showDesktopCtxRing" => { self.settings.show_desktop_ctx_ring = !self.settings.show_desktop_ctx_ring; self.settings.show_desktop_ctx_ring }
            "showDesktopCacheRing" => { self.settings.show_desktop_cache_ring = !self.settings.show_desktop_cache_ring; self.settings.show_desktop_cache_ring }
            "staticIdle" => { self.settings.static_idle = !self.settings.static_idle; self.settings.static_idle }
            "swarmStandStillWhenWorking" => { self.settings.swarm_stand_still_when_working = !self.settings.swarm_stand_still_when_working; self.settings.swarm_stand_still_when_working }
            "swarmLockInteractWhenWorking" => { self.settings.swarm_lock_interact_when_working = !self.settings.swarm_lock_interact_when_working; self.settings.swarm_lock_interact_when_working }
            "swarmShowBadges" => { self.settings.swarm_show_badges = !self.settings.swarm_show_badges; self.settings.swarm_show_badges }
            "swarmSyncMainPhase" => { self.settings.swarm_sync_main_phase = !self.settings.swarm_sync_main_phase; self.settings.swarm_sync_main_phase }
            "desktopControlEnabled" => { self.settings.desktop_control_enabled = !self.settings.desktop_control_enabled; self.settings.desktop_control_enabled }
            "captureExcludePet" => { self.settings.capture_exclude_pet = !self.settings.capture_exclude_pet; self.settings.capture_exclude_pet }
            "geminiAutoPaste" => { self.settings.gemini_auto_paste = !self.settings.gemini_auto_paste; self.settings.gemini_auto_paste }
            "geminiAutoSubmit" => { self.settings.gemini_auto_submit = !self.settings.gemini_auto_submit; self.settings.gemini_auto_submit }
            "appProfilesEnabled" => { self.settings.app_profiles_enabled = !self.settings.app_profiles_enabled; self.settings.app_profiles_enabled }
            "musicReactEnabled" => { self.settings.music_react_enabled = !self.settings.music_react_enabled; self.settings.music_react_enabled }
            "voiceEnabled" => { self.settings.voice_enabled = !self.settings.voice_enabled; self.settings.voice_enabled }
            "aiBanterEnabled" => { self.settings.ai_banter_enabled = !self.settings.ai_banter_enabled; self.settings.ai_banter_enabled }
            "audioBeatModeCycle" => {
                let next = if self.settings.audio_beat_mode.eq_ignore_ascii_case("wasapi") { "gsmtc" } else { "wasapi" };
                self.settings.audio_beat_mode = next.to_string();
                self.patch_setting("audioBeatMode", Value::from(next));
                self.invalidate();
                return;
            }
            "banterIntervalCycle" => {
                let next: u16 = match self.settings.banter_interval_mins {
                    0..=9 => 10,
                    10..=14 => 15,
                    15..=29 => 30,
                    _ => 5,
                };
                self.settings.banter_interval_mins = next;
                self.patch_setting("banterIntervalMins", Value::from(next));
                self.invalidate();
                return;
            }
            _ => return,
        };
        self.patch_setting(k, Value::from(val));
    }

    pub(in crate::ui::studio) fn focus_edit_kind(&mut self, k: u8) {
        let eh = match k {
            1 => self.edit_gemini,
            2 => self.edit_note,
            3 => self.edit_ws_name,
            4 => self.edit_user_title,
            _ => self.edit_search,
        };
        if !eh.is_null() {
            unsafe {
                ShowWindow(eh, SW_SHOW);
                SetFocus(eh);
            }
            self.invalidate();
        }
    }

    pub(in crate::ui::studio) fn dispatch_cmd(&mut self, cmd: HitCmd) {
        match cmd {
            HitCmd::Close => {
                self.visible = false;
                self.has_full_frame = false;
                self.sync_preview_timer();
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
                self.anim.reset_on_close(self.hwnd);
                self.tmask.clear_cache();
                self.preview_player = None;
                self.preview_key.clear();
                self.preview_rgba.clear();
                self.preview_rgba.shrink_to_fit();
                self.preview_zoom_buf.clear();
                self.preview_zoom_buf.shrink_to_fit();
                self.canvas.clear();
                self.canvas.shrink_to_fit();
                self.surf = DibSurface::empty();
                self.thumb_cache.clear();
                self.thumb_cache.shrink_to_fit();
                self.filtered_groups.clear();
                self.filtered_groups.shrink_to_fit();
                self.sys_tab.clear_transient_on_close();
            }
            HitCmd::Minimize => unsafe { ShowWindow(self.hwnd, SW_MINIMIZE); },
            HitCmd::ToggleMaximize => self.toggle_maximize(),
            HitCmd::Tab(t) => {
                if self.sys_tab.editing_field.is_some() {
                    self.commit_sys_numeric_edit();
                }
                let prev_y = self.sidebar_tab_y(self.tab);
                self.anim.set_tab_target(prev_y);
                self.tab = t;
                self.anim.clear_scroll();
                let next_y = self.sidebar_tab_y(t);
                self.anim.set_tab_target(next_y);
                self.ensure_anim_timer();
                self.conv_popover_open = false;
                self.model_popover_open = false;
                self.last_assist_fp = 0;
                self.sys_tab.confirm_kill_exe = None;
                if t == StudioTab::System {
                    self.sys_tab.sync_from_worker();
                    self.sys_tab.request_refresh(true);
                }
                self.sync_user_title_edit();
                self.sync_child_edits();
                self.sync_preview_timer();
                self.invalidate();
            }
            HitCmd::SaveUserTitle => {
                let title = crate::core::settings::normalize_user_title(&self.read_edit(self.edit_user_title));
                self.apply_user_title(title, true);
            }
            HitCmd::ResetUserTitle => {
                self.apply_user_title(crate::core::constants::DEFAULT_USER_TITLE.to_string(), false);
            }
            HitCmd::ToggleVisible => { let _ = self.action_tx.send(StudioAction::ToggleVisible); }
            HitCmd::Lang(lc) => {
                self.settings.language = lc.clone();
                let _ = self.action_tx.send(StudioAction::SetLanguage(lc));
                self.invalidate();
            }
            HitCmd::FocusEdit(k) => self.focus_edit_kind(k),
            HitCmd::CatFilter(cf) => {
                self.cat_filter = cf;
                self.rebuild_filtered_groups();
                self.ensure_preview_loaded();
                self.invalidate();
            }
            HitCmd::Rarity(r) => {
                self.rarity_filter = r;
                self.rebuild_filtered_groups();
                self.ensure_preview_loaded();
                self.invalidate();
            }
            HitCmd::CatViewMode(vm) => {
                self.cat_view_mode = vm;
                self.grid_scroll = 0;
                self.sync_child_edits();
                self.invalidate();
            }
            HitCmd::SelectGroup(idx) => {
                self.keyboard_card_focus = false;
                self.ctx_menu = None;
                self.handle_select_group(idx);
            }
            HitCmd::ToggleFav(pid) => {
                self.ctx_menu = None;
                let _ = self.action_tx.send(StudioAction::ToggleFavorite(pid));
            }
            HitCmd::PreviewClip(ck) => { self.preview_clip = ck; self.invalidate(); }
            HitCmd::ApplyAsMain(pid, name) => {
                self.ctx_menu = None;
                self.select_pet_in_studio(&pid);
                let _ = self.action_tx.send(StudioAction::SelectPet(pid, name.clone()));
                let msg = match self.lang_code() {
                    "en" => format!("Selected {name} as Main Pet!"),
                    "zh" => format!("已将 {name} 设为主桌面宠物！"),
                    _ => format!("Đã chọn {name} làm Pet chính!"),
                };
                self.set_banner(msg, true);
            }
            HitCmd::AddAsCompanion(pid) => {
                self.ctx_menu = None;
                let _ = self.action_tx.send(StudioAction::AddCompanion(Some(pid)));
                self.set_banner(
                    self.tr("Đã thêm Pet phụ lên màn hình!", "Added companion pet to desktop!", "已添加副宠到桌面！"),
                    true,
                );
            }
            HitCmd::ImportSpine => self.handle_import_spine(),
            HitCmd::GeminiHandoff => self.handle_gemini_handoff(),
            HitCmd::PauseDesktopControl => {
                if let Some(ctl) = &self.desktop_ctl {
                    let _ = ctl.pause();
                }
                self.invalidate();
            }
            HitCmd::ResumeDesktopControl => {
                if let Some(ctl) = &self.desktop_ctl {
                    match ctl.status().state {
                        crate::core::desktop_control::SessionState::Paused => { let _ = ctl.resume(); }
                        crate::core::desktop_control::SessionState::Stopped => { let _ = ctl.reset(); }
                        _ => {}
                    }
                }
                self.invalidate();
            }
            HitCmd::StopDesktopControl => { let _ = self.action_tx.send(StudioAction::StopDesktopControl); self.invalidate(); }
            HitCmd::ClearDoneBridgeTasks => {
                let n = self.assistant.close_done_bridge_tasks();
                self.bridge_scroll = 0;
                let msg = match self.lang_code() {
                    "en" => format!("Cleared {n} completed Bridge Tasks."),
                    "zh" => format!("已清理 {n} 条已完成的 Bridge 任务。"),
                    _ => format!("Đã dọn {n} Bridge Task hoàn tất."),
                };
                self.set_banner(msg, true);
            }
            HitCmd::TestPrtsOverlay => {
                if let Some(ctl) = &self.desktop_ctl {
                    let bounds = crate::platform::desktop_ctl::dpi::enum_monitors()
                        .ok()
                        .and_then(|ms| ms.iter().find(|m| m.primary).or_else(|| ms.first()).map(|m| m.bounds))
                        .unwrap_or_else(|| crate::platform::desktop_ctl::CaptureRect::new(0, 0, 1920, 1080));
                    let shapes = [
                        crate::core::desktop_control::OverlayShape::Box {
                            x: 0.32,
                            y: 0.28,
                            w: 0.36,
                            h: 0.36,
                            label: "DESKTOP CONTROL · OVERLAY TEST".into(),
                        },
                        crate::core::desktop_control::OverlayShape::Circle {
                            x: 0.50,
                            y: 0.46,
                            radius_px: 26.0,
                            label: "TARGET RETICLE".into(),
                        },
                        crate::core::desktop_control::OverlayShape::Arrow {
                            from_x: 0.22,
                            from_y: 0.58,
                            to_x: 0.47,
                            to_y: 0.47,
                        },
                    ];
                    ctl.show_preview_overlay(bounds, &shapes, 2800);
                    self.set_banner(
                        self.tr(
                            "Đang hiển thị Desktop Overlay trên màn hình (tự ẩn sau 2.8s)!",
                            "Showing Desktop Overlay on screen (auto-hides in 2.8s)!",
                            "已在屏幕上显示桌面叠加层（2.8 秒后自动隐藏）！",
                        ),
                        true,
                    );
                }
            }
            HitCmd::OpenGemini => { std::thread::spawn(|| { let _ = open_or_focus_gemini_app(); }); }
            HitCmd::AddNote => self.handle_add_note(),
            HitCmd::AddReminder => self.handle_add_reminder(),
            HitCmd::QuickReminder(spec) => {
                if self.assistant.add_reminder_from_spec(spec).is_ok() {
                    self.set_banner(self.tr("Đã đặt nhắc nhở!", "Reminder set!", "已设置提醒！"), true);
                    self.invalidate();
                }
            }
            HitCmd::PinNote(id) => { let _ = self.assistant.toggle_pin_note(&id); self.invalidate(); }
            HitCmd::DelNote(id) => { let _ = self.assistant.delete_note(&id); self.invalidate(); }
            HitCmd::DoneRem(id) => { let _ = self.assistant.complete_reminder(&id, true); self.invalidate(); }
            HitCmd::DelRem(id) => { let _ = self.assistant.delete_reminder(&id); self.invalidate(); }
            HitCmd::CopyBridgeTask(id) => self.handle_copy_bridge_task(&id),
            HitCmd::CloseBridgeTask(id) => {
                let _ = self.assistant.close_bridge_task(&id);
                self.set_banner(self.tr("Đã đóng Bridge Task.", "Closed Bridge Task.", "已关闭 Bridge 任务。"), true);
            }
            HitCmd::ToggleMcp => self.handle_toggle_mcp(),
            HitCmd::ToggleDiagExpand => {
                self.diag_expanded = !self.diag_expanded;
                self.invalidate();
            }
            HitCmd::CopyDiag(msg) => {
                if crate::platform::sys::write_clipboard_text(&msg) {
                    self.set_banner(
                        self.tr("Đã copy thông báo lỗi DIAG!", "Copied DIAG error message!", "已复制 DIAG 错误信息！"),
                        true,
                    );
                }
            }
            HitCmd::CopyMcpToken => self.handle_copy_mcp_token(),
            HitCmd::CopyMcpUrl => self.handle_copy_mcp_url(),
            HitCmd::CopyMcpConfig => self.handle_copy_mcp_config(),
            HitCmd::RotateMcpToken => self.handle_rotate_mcp_token(),
            HitCmd::RevokeMcpOauth => self.handle_revoke_mcp_oauth(),
            HitCmd::SelectTunnelProvider(prov) => self.handle_select_tunnel_provider(prov),
            HitCmd::ToggleTunnel => self.handle_toggle_tunnel(),
            HitCmd::ToggleWarmAlwaysOn => {
                let next = if self.assistant.warm_window_mins() == 0 { 30 } else { 0 };
                self.mcp.set_warm_window_mins(next);
                self.invalidate();
            }
            HitCmd::ForceReconnectMcp => self.handle_force_reconnect_mcp(),
            HitCmd::CopyMcpDiagnostics => self.handle_copy_mcp_diagnostics(),
            HitCmd::TestMcp => self.handle_test_mcp(),
            HitCmd::SetMcpLogSubTab(show_sessions) => self.handle_set_mcp_log_subtab(show_sessions),
            HitCmd::RefreshMcpSessions => self.handle_refresh_mcp_sessions(),
            HitCmd::PruneDeadMcpSessions => self.handle_prune_dead_mcp_sessions(),
            HitCmd::RevokeMcpSession(handle) => self.handle_revoke_mcp_session(handle),
            HitCmd::OpenExternalUrl(url) => { std::thread::spawn(move || { let _ = open_external_url(&url); }); }
            c @ (HitCmd::CreateWorkspace
            | HitCmd::SelectWorkspace(_)
            | HitCmd::ActivateWorkspace(_)
            | HitCmd::DisableWorkspace
            | HitCmd::DeleteWorkspace(_)
            | HitCmd::AddWorkspaceRoot(_)
            | HitCmd::RemoveWorkspaceRoot(_, _)
            | HitCmd::OpenWorkspaceFolder(_)
            | HitCmd::ToggleWorkspaceWrite(_, _)
            | HitCmd::ToggleWorkspaceShell(_, _)
            | HitCmd::RemoveSavedAllowRule(_, _)
            | HitCmd::ClearSavedAllowRules(_)
            | HitCmd::CopyWorkspaceStarterPrompt) => self.dispatch_workspace_cmd(c),
            HitCmd::AddRandCompanion => { let _ = self.action_tx.send(StudioAction::AddCompanion(None)); }
            HitCmd::ClearCompanions => { let _ = self.action_tx.send(StudioAction::ClearCompanions); }
            HitCmd::GatherCompanions => {
                let _ = self.action_tx.send(StudioAction::GatherCompanions);
                self.set_banner(
                    self.tr("Đã triệu hồi các Pet về gần Main Pet!", "Gathered companions near Main Pet!", "已将副宠召集到主宠身边！"),
                    true,
                );
            }
            HitCmd::ShuffleSwarmModels => {
                let _ = self.action_tx.send(StudioAction::ShuffleSwarmModels);
                self.set_banner(
                    self.tr("Đã đổi ngẫu nhiên nhân vật Swarm!", "Shuffled Swarm companion skins!", "已随机更换 Swarm 角色！"),
                    true,
                );
            }
            HitCmd::SetSwarmMax(n) => {
                self.settings.swarm_max_companions = n;
                self.patch_setting("swarmMaxCompanions", Value::from(n));
            }
            HitCmd::SetSocialFrequency(freq) => {
                self.settings.social_frequency = freq.to_string();
                self.patch_setting("socialFrequency", Value::from(freq));
            }
            HitCmd::RemoveCompanion(pid) => { let _ = self.action_tx.send(StudioAction::RemoveCompanion(pid)); }
            HitCmd::ToggleSwarmCompanions => {
                self.settings.swarm_companions = !self.settings.swarm_companions;
                self.patch_setting("swarmCompanions", Value::from(self.settings.swarm_companions));
            }
            HitCmd::ToggleSetting(k) => self.toggle_setting(k),
            HitCmd::ApplySettingsPreset(preset) => {
                let patch = crate::ui::studio::tab_settings::apply_settings_preset(&mut self.settings, preset);
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.set_banner(self.tr("Đã áp dụng Preset cài đặt!", "Settings preset applied!", "已应用设置预设！"), true);
                self.invalidate();
            }
            HitCmd::SetSettingsFilter(flt) => {
                self.settings_filter = flt;
                self.set_scroll = 0;
                if !self.edit_user_title.is_null() {
                    unsafe {
                        if windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus()
                            == self.edit_user_title
                        {
                            SetFocus(self.hwnd);
                        }
                        ShowWindow(self.edit_user_title, SW_HIDE);
                    }
                }
                self.sync_child_edits();
                self.invalidate();
            }
            HitCmd::SetFpsMode(m) => {
                let mut patch = Map::new();
                if m == "static" {
                    self.settings.static_idle = true;
                    self.settings.fps_mode = "eco".to_string();
                    patch.insert("staticIdle".into(), Value::from(true));
                    patch.insert("fpsMode".into(), Value::from("eco"));
                } else {
                    let norm = crate::core::settings::normalize_fps_mode(m);
                    self.settings.static_idle = false;
                    self.settings.fps_mode = norm.clone();
                    patch.insert("staticIdle".into(), Value::from(false));
                    patch.insert("fpsMode".into(), Value::from(norm));
                }
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.invalidate();
            }
            HitCmd::SetMouseMode(mode) => {
                let (ghost, hover) = match mode {
                    "ghost" => (true, false),
                    "hover" => (false, true),
                    _ => (false, false),
                };
                self.settings.ghost_mode = ghost;
                self.settings.translucent_on_hover = hover;
                let mut patch = Map::new();
                patch.insert("ghostMode".into(), Value::from(ghost));
                patch.insert("translucentOnHover".into(), Value::from(hover));
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(patch));
                self.invalidate();
            }
            HitCmd::SetPetOpacity(val) => {
                let v = if val == 0 {
                    let ratio = ((self.last_click_x - self.last_hit_rect.x) as f32
                        / self.last_hit_rect.w.max(1) as f32)
                        .clamp(0.0, 1.0);
                    (35.0 + ratio * 65.0).round().clamp(35.0, 100.0) as u8
                } else {
                    val.clamp(35, 100)
                };
                self.settings.pet_opacity = v;
                self.patch_setting("petOpacity", Value::from(v));
                self.invalidate();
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
                self.anim.set_sidebar_expanded(!self.is_sidebar_collapsed());
                self.ensure_anim_timer();
                self.sync_child_edits();
                self.invalidate();
            }
            HitCmd::ToggleDevMode => {
                let next = !self.settings.is_dev_mode();
                self.settings.dev_mode = Some(next);
                self.patch_setting("devMode", Value::from(next));
                self.anim.set_dev_reveal(next);
                self.ensure_anim_timer();
                let fallback = Self::dev_mode_fallback_tab(next, self.tab);
                if fallback != self.tab {
                    self.tab = fallback;
                    self.sync_child_edits();
                }
                self.invalidate();
            }
            HitCmd::ToggleThemeDropdown => {
                self.theme_dropdown_open = !self.theme_dropdown_open;
                if self.theme_dropdown_open {
                    self.cmd_palette_open = false;
                }
                self.invalidate();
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
            }
            HitCmd::StartRenameWorkspace(id) => {
                if let Some(ws) = self.assistant.list_workspaces().into_iter().find(|w| w.id == id) {
                    self.ws_rename_buf = ws.name;
                    self.ws_renaming_id = Some(id);
                    self.invalidate();
                }
            }
            HitCmd::CommitRenameWorkspace => {
                if let Some(id) = self.ws_renaming_id.take() {
                    let name = self.ws_rename_buf.trim().to_string();
                    self.ws_rename_buf.clear();
                    if !name.is_empty() {
                        match self.assistant.rename_workspace(&id, &name) {
                            Ok(_) => self.set_banner(
                                self.tr("Đã đổi tên Project!", "Project renamed!", "项目已重命名！"),
                                true,
                            ),
                            Err(e) => self.set_banner(e, false),
                        }
                    }
                    self.invalidate();
                }
            }
            HitCmd::CancelRenameWorkspace => {
                self.ws_renaming_id = None;
                self.ws_rename_buf.clear();
                self.invalidate();
            }
            HitCmd::AddQuickWorkspaceRule(id, kind) => {
                let mut added = 0usize;
                if let Some(ws) = self.assistant.list_workspaces().into_iter().find(|w| w.id == id) {
                    match kind {
                        "git" => {
                            let exists = ws.saved_allow_rules.iter().any(|r| {
                                r.tool.eq_ignore_ascii_case("ws_git_inspect") && r.target == "*"
                            });
                            if !exists && self.assistant.add_saved_allow_rule(&id, "ws_git_inspect", "*", "").is_ok() {
                                added += 1;
                            }
                        }
                        "read_roots" => {
                            for root in &ws.roots {
                                let tgt = format!("{}\\*", root.trim_end_matches(['\\', '/']));
                                let exists = ws.saved_allow_rules.iter().any(|r| {
                                    r.tool.eq_ignore_ascii_case("ws_read_file") && r.target.eq_ignore_ascii_case(&tgt)
                                });
                                if !exists && self.assistant.add_saved_allow_rule(&id, "ws_read_file", &tgt, "").is_ok() {
                                    added += 1;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                let msg = if added > 0 {
                    match self.lang_code() {
                        "en" => format!("Added {added} quick allow rule(s)."),
                        "zh" => format!("已添加 {added} 条快捷允许规则。"),
                        _ => format!("Đã thêm {added} rule cho phép nhanh."),
                    }
                } else {
                    self.tr("Rule đã tồn tại hoặc chưa có thư mục.", "Rule already exists or no root folders.", "规则已存在或暂无目录。").to_string()
                };
                self.set_banner(msg, added > 0);
            }
            HitCmd::SetThemeAccent(accent) => {
                self.settings.ui_accent = accent;
                if let Ok(v) = serde_json::to_value(accent) {
                    self.patch_setting("uiAccent", v);
                }
                self.refresh_theme_resources();
                self.invalidate();
            }
            HitCmd::ToggleCmdPalette => {
                self.cmd_palette_open = !self.cmd_palette_open;
                self.cmd_palette_query.clear();
                self.cmd_palette_sel = 0;
                if self.cmd_palette_open {
                    self.theme_dropdown_open = false;
                    self.conv_popover_open = false;
                    self.model_popover_open = false;
                }
                self.invalidate();
            }
            HitCmd::ExecCmdPalette(i) => {
                let entries = self.cmd_palette_entries();
                if let Some(entry) = entries.get(i) {
                    let action = entry.action.clone();
                    self.cmd_palette_open = false;
                    self.cmd_palette_query.clear();
                    self.cmd_palette_sel = 0;
                    self.dispatch_cmd(action);
                }
            }
            HitCmd::JumpToSystemTab => self.dispatch_cmd(HitCmd::Tab(StudioTab::System)),
            HitCmd::EquipOutfit(id) => {
                self.selected_variant_id = id;
                self.hover_outfit_idx = None;
                self.ensure_preview_loaded();
                self.invalidate();
            }
            HitCmd::Noop => {}
            HitCmd::AdjustPetOpacity(delta) => {
                let v = (self.settings.pet_opacity as i32 + delta).clamp(35, 100) as u8;
                self.settings.pet_opacity = v;
                self.patch_setting("petOpacity", Value::from(v));
                self.invalidate();
            }
            HitCmd::AdjustTaskbarYOffset(delta) => {
                let v = (self.settings.taskbar_y_offset + delta).clamp(-24, 24);
                self.settings.taskbar_y_offset = v;
                self.patch_setting("taskbarYOffset", Value::from(v));
                self.invalidate();
            }
            HitCmd::AdjustCompanionScale(delta) => {
                let v = (self.settings.companion_scale as i32 + delta).clamp(75, 100) as u8;
                self.settings.companion_scale = v;
                self.patch_setting("companionScale", Value::from(v));
                self.invalidate();
            }
            HitCmd::SetHudStyle(st) => {
                self.settings.desktop_hud_style = st.to_string();
                self.patch_setting("desktopHudStyle", Value::from(st));
                self.invalidate();
            }
            HitCmd::SetSize(sz) => {
                let resolved = if sz <= 0 {
                    let ratio = ((self.last_click_x - self.last_hit_rect.x) as f32
                        / self.last_hit_rect.w.max(1) as f32)
                        .clamp(0.0, 1.0);
                    (((96.0 + ratio * 144.0) / 8.0).round() as i32 * 8).clamp(96, 240)
                } else {
                    sz.clamp(96, 240)
                };
                self.settings.desktop_size = resolved;
                let _ = self.action_tx.send(StudioAction::SetSize(resolved));
                self.invalidate();
            }
            HitCmd::SetApprovalMode(m) => {
                self.settings.pet_approval_mode = m.to_string();
                self.patch_setting("petApprovalMode", Value::from(m));
            }
            HitCmd::ToggleStartup => {
                let _ = self.action_tx.send(StudioAction::SetWindowsStartup(!is_windows_startup_pointing_here()));
            }
            HitCmd::SetPetChatProvider(provider) => self.handle_set_pet_chat_provider(provider),
            HitCmd::CheckPetChatModels => self.trigger_check_pet_chat_models(),
            HitCmd::PastePetChatKey => self.handle_paste_pet_chat_key(),
            HitCmd::ClearPetChatKey => self.handle_clear_pet_chat_key(),
            HitCmd::TogglePetChatNotes => self.handle_toggle_pet_chat_notes(),
            HitCmd::System(cmd) => self.handle_sys_cmd(cmd),
            other => {
                self.dispatch_extended_cmd(other);
            }
        }
    }

}
