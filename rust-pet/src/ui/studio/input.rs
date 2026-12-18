use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, KillTimer, SetWindowPos, SetWindowTextW, ShowWindow,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_SHOW,
};

use crate::platform::gfx::{wide_null, DibSurface, RectI};
use crate::platform::sys::{
    is_windows_startup_pointing_here, open_external_url, open_or_focus_gemini_app,
};

use super::{
    HitCmd, ScrollDrag, ScrollTarget, StudioAction, StudioTab, StudioWindow,
    TIMER_PREVIEW,
};

impl StudioWindow {
    pub(super) fn apply_scroll_value(&mut self, target: ScrollTarget, val: i32) {
        match target {
            ScrollTarget::CatalogGrid => self.grid_scroll = val.clamp(0, self.grid_max_scroll.max(0)),
            ScrollTarget::CatalogSkins => self.skin_scroll = val.clamp(0, self.skin_max_scroll.max(0)),
            ScrollTarget::Assistant => self.assist_scroll = val.clamp(0, self.assist_max_scroll.max(0)),
            ScrollTarget::BridgeRelay => self.bridge_scroll = val.clamp(0, self.bridge_max_scroll.max(0)),
            ScrollTarget::McpLogs => self.mcp_log_scroll = val.clamp(0, self.mcp_log_max_scroll.max(0)),
            ScrollTarget::WorkspaceList => {
                self.ws_list_scroll = val.clamp(0, self.ws_list_max_scroll.max(0))
            }
            ScrollTarget::WorkspaceRight => self.ws_scroll = val.clamp(0, self.ws_max_scroll.max(0)),
            ScrollTarget::Quota => self.quota_scroll = val.clamp(0, self.quota_max_scroll.max(0)),
            ScrollTarget::Settings => self.set_scroll = val.clamp(0, self.set_max_scroll.max(0)),
            ScrollTarget::SquadChem => self.chem_scroll = val.clamp(0, self.chem_max_scroll.max(0)),
        }
    }

    pub(super) fn handle_shortcut_key(&mut self, vk: usize) -> bool {
        if self.handle_hotkey_capture_key(vk as u32) {
            return true;
        }
        let ctrl_down = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
        if vk == 0x1B {
            if self.ctx_menu.take().is_some() {
                self.invalidate();
                return true;
            }
            if self.model_popover_open {
                self.model_popover_open = false;
                self.invalidate();
                return true;
            }
            if self.picking_companion_slot.take().is_some() {
                self.invalidate();
                return true;
            }
            if self.tab == StudioTab::Catalog && !self.search_query.is_empty() {
                self.dispatch_cmd(HitCmd::ClearSearch);
                return true;
            }
            self.dispatch_cmd(HitCmd::Close);
            return true;
        }
        if (ctrl_down && (vk == 0x46 || vk == 0x4B)) || (!ctrl_down && vk == 0xBF && self.focused_edit.is_none()) {
            self.tab = StudioTab::Catalog;
            self.sync_child_edits();
            if !self.edit_search.is_null() {
                unsafe {
                    ShowWindow(self.edit_search, SW_SHOW);
                    SetFocus(self.edit_search);
                }
            }
            self.invalidate();
            return true;
        }
        if ctrl_down {
            if let 0x31..=0x37 = vk {
                let target = match vk {
                    0x31 => StudioTab::Catalog,
                    0x32 => StudioTab::Companions,
                    0x33 => StudioTab::Quota,
                    0x34 => StudioTab::Assistant,
                    0x35 => StudioTab::Mcp,
                    0x36 => StudioTab::Workspaces,
                    _ => StudioTab::Settings,
                };
                self.dispatch_cmd(HitCmd::Tab(target));
                return true;
            }
            return false;
        }
        if self.tab != StudioTab::Catalog || self.focused_edit.is_some() {
            return false;
        }
        let len = self.filtered_groups.len();
        match vk {
            0x25..=0x28 if len > 0 => {
                let grid_area = self.layouts().catalog.grid_area;
                let (cols, card_h, _, _) = self.catalog_grid_metrics(grid_area);
                let cur = self.selected_group_idx.min(len - 1);
                let next = match vk {
                    0x25 => cur.saturating_sub(1),
                    0x27 => (cur + 1).min(len - 1),
                    0x26 => cur.saturating_sub(cols),
                    _ => (cur + cols).min(len - 1),
                };
                self.keyboard_card_focus = true;
                let header_h = self.catalog_top_strip_height();
                let view_h = (grid_area.h - header_h).max(40);
                let gap = self.dpi_scale.dp(10);
                let row_top = (next / cols) as i32 * (card_h + gap);
                let row_bot = row_top + card_h;
                if row_top < self.grid_scroll {
                    self.grid_scroll = row_top.max(0);
                } else if row_bot > self.grid_scroll + view_h {
                    self.grid_scroll = (row_bot - view_h).clamp(0, self.grid_max_scroll.max(0));
                }
                self.handle_select_group(next);
                true
            }
            0x0D => {
                if let Some(v0) = self
                    .filtered_groups
                    .get(self.selected_group_idx)
                    .and_then(|g| g.variants.first())
                    .cloned()
                {
                    if let Some(slot) = self.picking_companion_slot {
                        self.dispatch_cmd(HitCmd::AssignCompanionSlot(slot, v0.id));
                    } else {
                        self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
                    }
                    self.flash_card_until = Some((
                        self.selected_group_idx,
                        Instant::now() + Duration::from_millis(420),
                    ));
                    self.invalidate();
                }
                true
            }
            0x20 => {
                const CLIPS: [&str; 6] = ["idle", "move", "interact", "special", "grab", "fall"];
                let pos = CLIPS.iter().position(|c| *c == self.preview_clip).unwrap_or(0);
                self.preview_clip = CLIPS[(pos + 1) % CLIPS.len()];
                self.invalidate();
                true
            }
            _ => false,
        }
    }

    pub(super) fn handle_double_click(&mut self, x: i32, y: i32) {
        let shell = self.layouts().shell;
        if y <= shell.header.y + shell.header.h
            && x > shell.sidebar.x + shell.sidebar.w
            && x < shell.btn_min.x
        {
            self.toggle_maximize();
            return;
        }
        if self.tab != StudioTab::Catalog {
            return;
        }
        let Some(idx) = self.zones.iter().rev().find_map(|z| match z.cmd {
            HitCmd::SelectGroup(i) if z.rect.contains(x, y) => Some(i),
            HitCmd::AssignCompanionSlot(_, _) if z.rect.contains(x, y) => Some(self.selected_group_idx),
            _ => None,
        }) else {
            return;
        };
        if let Some(v0) = self.filtered_groups.get(idx).and_then(|g| g.variants.first()).cloned() {
            if let Some(slot) = self.picking_companion_slot {
                self.dispatch_cmd(HitCmd::AssignCompanionSlot(slot, v0.id));
            } else {
                self.dispatch_cmd(HitCmd::SelectGroup(idx));
                self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
            }
            self.flash_card_until = Some((idx, Instant::now() + Duration::from_millis(420)));
            self.invalidate();
        }
    }

    pub(super) fn handle_right_click(&mut self, x: i32, y: i32) {
        if self.tab != StudioTab::Catalog {
            return;
        }
        let found = self.zones.iter().rev().find_map(|z| match z.cmd {
            HitCmd::SelectGroup(i) if z.rect.contains(x, y) => Some(i),
            _ => None,
        });
        if let Some(idx) = found {
            if let Some(v0) = self.filtered_groups.get(idx).and_then(|g| g.variants.first()) {
                self.ctx_menu = Some((x, y, v0.id.clone(), idx));
                self.invalidate();
                return;
            }
        }
        if self.ctx_menu.take().is_some() {
            self.invalidate();
        }
    }

    pub(super) fn handle_click(&mut self, x: i32, y: i32) {
        for sb in self.scrollbar_tracks.clone() {
            let hit_track = RectI::new(sb.track.x - 4, sb.track.y, sb.track.w + 8, sb.track.h);
            if sb.thumb.contains(x, y) {
                let grab_off_y = y - sb.thumb.y;
                self.scroll_drag = Some(ScrollDrag {
                    target: sb.target,
                    track: sb.track,
                    thumb_h: sb.thumb.h,
                    grab_off_y,
                    max_scroll: sb.max_scroll,
                });
                unsafe { SetCapture(self.hwnd) };
                self.invalidate();
                return;
            }
            if hit_track.contains(x, y) {
                let grab_off_y = sb.thumb.h / 2;
                let avail = (sb.track.h - sb.thumb.h).max(1) as f32;
                let ratio = ((y - grab_off_y - sb.track.y) as f32 / avail).clamp(0.0, 1.0);
                self.apply_scroll_value(sb.target, (ratio * sb.max_scroll as f32).round() as i32);
                self.scroll_drag = Some(ScrollDrag {
                    target: sb.target,
                    track: sb.track,
                    thumb_h: sb.thumb.h,
                    grab_off_y,
                    max_scroll: sb.max_scroll,
                });
                unsafe { SetCapture(self.hwnd) };
                self.invalidate();
                return;
            }
        }
        for z in self.zones.iter().rev().cloned() {
            if z.rect.contains(x, y) {
                let keep_pop_toggle = matches!(z.cmd, HitCmd::ToggleModelPopover);
                if !keep_pop_toggle {
                    self.ctx_menu = None;
                    if !self.model_popover_rect.contains(x, y) {
                        self.model_popover_open = false;
                    }
                }
                self.dispatch_cmd(z.cmd);
                return;
            }
        }
        if self.ctx_menu.take().is_some() || self.model_popover_open {
            self.model_popover_open = false;
            self.invalidate();
            return;
        }
        let shell = self.layouts().shell;
        if y <= shell.header.y + shell.header.h
            && x > shell.sidebar.x + shell.sidebar.w
            && x < shell.btn_min.x
            && !self.maximized
        {
            let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
            unsafe {
                GetCursorPos(&mut cur);
                GetWindowRect(self.hwnd, &mut rc);
                SetCapture(self.hwnd);
            }
            self.dragging = true;
            self.drag_off = POINT { x: cur.x - rc.left, y: cur.y - rc.top };
        }
    }

    fn apply_user_title(&mut self, title: String, ok_msg_save: bool) {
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

    fn patch_setting(&self, key: &str, val: Value) {
        let mut m = Map::new();
        m.insert(key.to_string(), val);
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
    }

    fn toggle_setting(&mut self, k: &str) {
        let val = match k {
            "alwaysOnTop" => { self.settings.always_on_top = !self.settings.always_on_top; self.settings.always_on_top }
            "freeRoam" => { self.settings.free_roam = !self.settings.free_roam; self.settings.free_roam }
            "windowPhysics" => { self.settings.window_physics = !self.settings.window_physics; self.settings.window_physics }
            "multiMonitor" => { self.settings.multi_monitor = !self.settings.multi_monitor; self.settings.multi_monitor }
            "showShadow" => { self.settings.show_shadow = !self.settings.show_shadow; self.settings.show_shadow }
            "autoHideFullscreen" => { self.settings.auto_hide_fullscreen = !self.settings.auto_hide_fullscreen; self.settings.auto_hide_fullscreen }
            "ghostMode" => { self.settings.ghost_mode = !self.settings.ghost_mode; self.settings.ghost_mode }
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
            _ => return,
        };
        self.patch_setting(k, Value::from(val));
    }

    fn focus_edit_kind(&mut self, k: u8) {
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

    pub(super) fn dispatch_cmd(&mut self, cmd: HitCmd) {
        match cmd {
            HitCmd::Close => {
                self.visible = false;
                self.has_full_frame = false;
                unsafe {
                    KillTimer(self.hwnd, TIMER_PREVIEW);
                    ShowWindow(self.hwnd, SW_HIDE);
                }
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
            }
            HitCmd::Minimize => unsafe { ShowWindow(self.hwnd, SW_MINIMIZE); },
            HitCmd::ToggleMaximize => self.toggle_maximize(),
            HitCmd::Tab(t) => {
                self.tab = t;
                self.last_assist_fp = 0;
                self.sync_user_title_edit();
                self.sync_child_edits();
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
            HitCmd::QuickChat => { let _ = self.action_tx.send(StudioAction::OpenQuickChat); }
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
            HitCmd::CatArtMode(am) => { self.cat_art_mode = am; self.invalidate(); }
            HitCmd::TogglePreviewFlip => { self.preview_flip = !self.preview_flip; self.invalidate(); }
            HitCmd::TogglePreviewZoom => { self.preview_zoom = !self.preview_zoom; self.invalidate(); }
            HitCmd::SelectGroup(idx) => {
                self.keyboard_card_focus = false;
                self.ctx_menu = None;
                self.handle_select_group(idx);
            }
            HitCmd::ToggleFav(pid) => {
                self.ctx_menu = None;
                let _ = self.action_tx.send(StudioAction::ToggleFavorite(pid));
            }
            HitCmd::SelectVariant(vid) => {
                self.selected_variant_id = vid;
                self.ensure_preview_loaded();
                self.invalidate();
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
                            label: "PRTS-Dive // OVERLAY TEST".into(),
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
                            "Đang hiển thị PRTS Overlay trên màn hình (tự ẩn sau 2.8s)!",
                            "Showing PRTS Overlay on screen (auto-hides in 2.8s)!",
                            "已在屏幕上显示 PRTS 叠加层（2.8 秒后自动隐藏）！",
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
            HitCmd::ToggleMcpCompact => self.handle_toggle_mcp_compact(),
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
            | HitCmd::ToggleUrlKey
            | HitCmd::CopyGeminiMcpUrl
            | HitCmd::RotateUrlToken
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
            HitCmd::SetHudStyle(st) => {
                self.settings.desktop_hud_style = st.to_string();
                self.patch_setting("desktopHudStyle", Value::from(st));
            }
            HitCmd::SetSize(sz) => {
                self.settings.desktop_size = sz;
                let _ = self.action_tx.send(StudioAction::SetSize(sz));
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
            other => {
                self.dispatch_extended_cmd(other);
            }
        }
    }

    fn hover_sig(&self, x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
        for sb in &self.scrollbar_tracks {
            let hit_track = RectI::new(sb.track.x - 4, sb.track.y, sb.track.w + 8, sb.track.h);
            if sb.thumb.contains(x, y) || hit_track.contains(x, y) {
                return Some((sb.track.x, sb.track.y, sb.track.w, sb.track.h));
            }
        }
        self.zones
            .iter()
            .rev()
            .find(|z| z.rect.contains(x, y))
            .map(|z| (z.rect.x, z.rect.y, z.rect.w, z.rect.h))
    }

    pub(super) unsafe fn handle_mouse_move(&mut self, hwnd: HWND, lparam: LPARAM) {
        let (mx, my) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        if let Some(sd) = self.scroll_drag {
            let avail = (sd.track.h - sd.thumb_h).max(1) as f32;
            let ratio = ((my - sd.grab_off_y - sd.track.y) as f32 / avail).clamp(0.0, 1.0);
            self.apply_scroll_value(sd.target, (ratio * sd.max_scroll as f32).round() as i32);
            if sd.target == ScrollTarget::Settings {
                self.sync_child_edits();
            }
            self.hover_pt = (mx, my);
            self.invalidate();
            return;
        }
        if self.dragging {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                cur.x - self.drag_off.x,
                cur.y - self.drag_off.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        } else {
            self.hover_pt = (mx, my);
            let sig = self.hover_sig(mx, my);
            if sig != self.last_hover_sig {
                self.last_hover_sig = sig;
                self.invalidate();
            }
        }
    }

    pub(super) unsafe fn handle_mouse_wheel(&mut self, hwnd: HWND, wparam: WPARAM) {
        let step = if ((wparam >> 16) as i16) > 0 { -56 } else { 56 };
        let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        GetCursorPos(&mut cur);
        GetWindowRect(hwnd, &mut rc);
        let layouts = self.layouts();
        let cat_l = layouts.catalog;
        match self.tab {
            StudioTab::Catalog if cur.x - rc.left >= cat_l.inspector.x => {
                self.skin_scroll = (self.skin_scroll + step).clamp(0, self.skin_max_scroll.max(0));
            }
            StudioTab::Catalog => {
                self.grid_scroll = (self.grid_scroll + step).clamp(0, self.grid_max_scroll.max(0));
            }
            StudioTab::Assistant => {
                let ast_l = layouts.assistant;
                let mx = cur.x - rc.left;
                if mx >= ast_l.col_right.x {
                    self.bridge_scroll = (self.bridge_scroll + step).clamp(0, self.bridge_max_scroll.max(0));
                } else {
                    self.assist_scroll = (self.assist_scroll + step).clamp(0, self.assist_max_scroll.max(0));
                }
            }
            StudioTab::Mcp => {
                self.mcp_log_scroll = (self.mcp_log_scroll + step).clamp(0, self.mcp_log_max_scroll.max(0));
            }
            StudioTab::Workspaces => {
                let ws_l = layouts.workspaces;
                let mx = cur.x - rc.left;
                if mx >= ws_l.left_col.x && mx <= ws_l.left_col.x + ws_l.left_col.w {
                    self.ws_list_scroll = (self.ws_list_scroll + step).clamp(0, self.ws_list_max_scroll);
                } else {
                    self.ws_scroll = (self.ws_scroll + step).clamp(0, self.ws_max_scroll);
                }
            }
            StudioTab::Quota => {
                self.quota_scroll = (self.quota_scroll + step).clamp(0, self.quota_max_scroll.max(0));
            }
            StudioTab::Settings => {
                self.set_scroll = (self.set_scroll + step).clamp(0, self.set_max_scroll.max(0));
                self.sync_child_edits();
            }
            StudioTab::Companions => {
                let chem_card = self.squad_chem_card_rect();
                if chem_card.contains(cur.x - rc.left, cur.y - rc.top) {
                    self.chem_scroll =
                        (self.chem_scroll + step / 2).clamp(0, self.chem_max_scroll.max(0));
                }
            }
        }
        self.invalidate();
    }

    pub(super) fn handle_search_changed(&mut self) {
        let q = self.read_edit(self.edit_search);
        if q == self.search_query {
            return;
        }
        self.search_query = q;
        self.rebuild_filtered_groups();
        self.ensure_preview_loaded();
        self.invalidate();
    }

    pub(super) fn handle_edit_enter(&mut self, wparam: WPARAM) {
        match wparam {
            1 => self.dispatch_cmd(HitCmd::GeminiHandoff),
            2 => self.dispatch_cmd(HitCmd::AddNote),
            3 => self.dispatch_cmd(HitCmd::CreateWorkspace),
            4 => self.dispatch_cmd(HitCmd::SaveUserTitle),
            _ => {
                if let Some(v0) = self.filtered_groups.first().and_then(|g| g.variants.first()).cloned() {
                    self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
                }
            }
        }
    }
}
