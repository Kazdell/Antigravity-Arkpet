use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Controls::WC_EDITW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetWindowLongPtrW, GetWindowRect, KillTimer,
    PostMessageW, SendMessageW, SetWindowPos, ShowWindow, ES_AUTOHSCROLL, GWLP_USERDATA,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_SHOW, WM_CHAR, WM_DESTROY,
    WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WNDPROC, WS_CHILD, WS_VISIBLE,
};

use crate::platform::sys::is_windows_startup_pointing_here;
use crate::platform::gfx::{wide_null, DibSurface, RectI};
use crate::platform::sys::{
    call_orig_wnd_proc, install_edit_subclass, open_external_url, open_or_focus_gemini_app,
    restore_and_drop_edit_subclass,
};

use super::{
    HitCmd, ScrollDrag, ScrollTarget, StudioAction, StudioTab, StudioWindow, HEADER_H, SIDEBAR_W,
    TIMER_PREVIEW, WM_APP_EDIT_ENTER, WM_APP_EDIT_ESC, WM_APP_SEARCH_CHG,
};

struct EditHookState {
    orig_proc: WNDPROC,
    parent: HWND,
    kind: u8,
}

unsafe fn handle_edit_key(st: &EditHookState, msg: u32, wparam: WPARAM) -> Option<LRESULT> {
    let is_enter_or_esc = wparam == 0x0D || wparam == 0x1B;
    if msg == WM_KEYDOWN && is_enter_or_esc {
        let (app_msg, wp) = if wparam == 0x0D {
            (WM_APP_EDIT_ENTER, st.kind as WPARAM)
        } else {
            (WM_APP_EDIT_ESC, 0)
        };
        PostMessageW(st.parent, app_msg, wp, 0);
        return Some(0);
    }
    if msg == WM_CHAR && is_enter_or_esc {
        return Some(0);
    }
    if msg == WM_KEYUP && st.kind == 0 {
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
    }
    None
}

unsafe extern "system" fn edit_sub_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditHookState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &*ptr;
    let orig = st.orig_proc;
    if msg == WM_DESTROY {
        return restore_and_drop_edit_subclass(hwnd, msg, wparam, lparam, ptr, orig);
    }
    if let Some(handled) = handle_edit_key(st, msg, wparam) {
        return handled;
    }
    let res = call_orig_wnd_proc(orig, hwnd, msg, wparam, lparam);
    if st.kind == 0 && msg == WM_CHAR {
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
    } else if msg == WM_KILLFOCUS {
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 1, 0);
    }
    res
}

impl StudioWindow {
    pub(super) unsafe fn spawn_edit(&self, r: RectI, kind: u8) -> HWND {
        let empty = wide_null("");
        let eh = CreateWindowExW(
            0,
            WC_EDITW,
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL as u32),
            r.x,
            r.y,
            r.w,
            r.h,
            self.hwnd,
            std::ptr::null_mut(),
            self.hinst,
            std::ptr::null(),
        );
        SendMessageW(eh, 0x0030, self.font_body as WPARAM, 1);
        let parent = self.hwnd;
        install_edit_subclass(eh, Some(edit_sub_proc), move |orig_proc| EditHookState {
            orig_proc,
            parent,
            kind,
        });
        eh
    }

    pub(super) fn apply_scroll_value(&mut self, target: ScrollTarget, val: i32) {
        match target {
            ScrollTarget::CatalogGrid => self.grid_scroll = val.clamp(0, self.grid_max_scroll.max(0)),
            ScrollTarget::CatalogSkins => self.skin_scroll = val.clamp(0, self.skin_max_scroll.max(0)),
            ScrollTarget::Assistant => self.assist_scroll = val.clamp(0, self.assist_max_scroll.max(0)),
            ScrollTarget::WorkspaceList => {
                self.ws_list_scroll = val.clamp(0, self.ws_list_max_scroll.max(0))
            }
            ScrollTarget::WorkspaceRight => self.ws_scroll = val.clamp(0, self.ws_max_scroll.max(0)),
            ScrollTarget::Quota => self.quota_scroll = val.clamp(0, self.quota_max_scroll.max(0)),
            ScrollTarget::Settings => self.set_scroll = val.clamp(0, self.set_max_scroll.max(0)),
        }
    }

    pub(super) fn handle_shortcut_key(&mut self, vk: usize) -> bool {
        let ctrl_down = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
        if vk == 0x1B {
            self.dispatch_cmd(HitCmd::Close);
            return true;
        }
        if !ctrl_down {
            return false;
        }
        match vk {
            0x46 => {
                self.tab = StudioTab::Catalog;
                self.sync_child_edits();
                if !self.edit_search.is_null() {
                    unsafe {
                        ShowWindow(self.edit_search, SW_SHOW);
                        SetFocus(self.edit_search);
                    }
                }
                self.invalidate();
                true
            }
            0x31..=0x36 => {
                let target = match vk {
                    0x31 => StudioTab::Catalog,
                    0x32 => StudioTab::Assistant,
                    0x33 => StudioTab::Workspaces,
                    0x34 => StudioTab::Companions,
                    0x35 => StudioTab::Quota,
                    _ => StudioTab::Settings,
                };
                self.dispatch_cmd(HitCmd::Tab(target));
                true
            }
            _ => false,
        }
    }

    pub(super) fn handle_double_click(&mut self, x: i32, y: i32) {
        if y <= HEADER_H && x > SIDEBAR_W && x < self.win_w - 116 {
            self.toggle_maximize();
            return;
        }
        if self.tab != StudioTab::Catalog {
            return;
        }
        let Some(idx) = self.zones.iter().find_map(|z| match z.cmd {
            HitCmd::SelectGroup(i) if z.rect.contains(x, y) => Some(i),
            _ => None,
        }) else {
            return;
        };
        if let Some(v0) = self.filtered_groups.get(idx).and_then(|g| g.variants.first()).cloned() {
            self.dispatch_cmd(HitCmd::SelectGroup(idx));
            self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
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
        for z in self.zones.clone() {
            if z.rect.contains(x, y) {
                self.dispatch_cmd(z.cmd);
                return;
            }
        }
        if y <= HEADER_H && x > SIDEBAR_W && x < self.win_w - 116 && !self.maximized {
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
            _ => return,
        };
        self.patch_setting(k, Value::from(val));
    }

    fn focus_edit_kind(&mut self, k: u8) {
        let eh = match k {
            1 => self.edit_gemini,
            2 => self.edit_note,
            3 => self.edit_ws_name,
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
                self.sync_child_edits();
                self.invalidate();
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
            HitCmd::SelectGroup(idx) => self.handle_select_group(idx),
            HitCmd::ToggleFav(pid) => { let _ = self.action_tx.send(StudioAction::ToggleFavorite(pid)); }
            HitCmd::SelectVariant(vid) => {
                self.selected_variant_id = vid;
                self.ensure_preview_loaded();
                self.invalidate();
            }
            HitCmd::PreviewClip(ck) => { self.preview_clip = ck; self.invalidate(); }
            HitCmd::ApplyAsMain(pid, name) => {
                let _ = self.action_tx.send(StudioAction::SelectPet(pid, name.clone()));
                let msg = match self.lang_code() {
                    "en" => format!("Selected {name} as Main Pet!"),
                    "zh" => format!("已将 {name} 设为主桌面宠物！"),
                    _ => format!("Đã chọn {name} làm Pet chính!"),
                };
                self.set_banner(msg, true);
            }
            HitCmd::AddAsCompanion(pid) => {
                let _ = self.action_tx.send(StudioAction::AddCompanion(Some(pid)));
                self.set_banner(
                    self.tr("Đã thêm Pet phụ lên màn hình!", "Added companion pet to desktop!", "已添加副宠到桌面！"),
                    true,
                );
            }
            HitCmd::ImportSpine => self.handle_import_spine(),
            HitCmd::GeminiHandoff => self.handle_gemini_handoff(),
            HitCmd::OpenGemini => { std::thread::spawn(|| { let _ = open_or_focus_gemini_app(); }); }
            HitCmd::AddNote => self.handle_add_note(),
            HitCmd::AddReminder => self.handle_add_reminder(),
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
            HitCmd::CyclePetChatModel => self.handle_cycle_pet_chat_model(),
            HitCmd::CheckPetChatModels => self.trigger_check_pet_chat_models(),
            HitCmd::PastePetChatKey => self.handle_paste_pet_chat_key(),
            HitCmd::ClearPetChatKey => self.handle_clear_pet_chat_key(),
            HitCmd::TogglePetChatNotes => self.handle_toggle_pet_chat_notes(),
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
            .find(|z| z.rect.contains(x, y))
            .map(|z| (z.rect.x, z.rect.y, z.rect.w, z.rect.h))
    }

    pub(super) unsafe fn handle_mouse_move(&mut self, hwnd: HWND, lparam: LPARAM) {
        let (mx, my) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        if let Some(sd) = self.scroll_drag {
            let avail = (sd.track.h - sd.thumb_h).max(1) as f32;
            let ratio = ((my - sd.grab_off_y - sd.track.y) as f32 / avail).clamp(0.0, 1.0);
            self.apply_scroll_value(sd.target, (ratio * sd.max_scroll as f32).round() as i32);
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
                self.assist_scroll = (self.assist_scroll + step).clamp(0, self.assist_max_scroll.max(0));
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
            }
            _ => {}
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
            _ => {
                if let Some(v0) = self.filtered_groups.first().and_then(|g| g.variants.first()).cloned() {
                    self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
                }
            }
        }
    }
}
