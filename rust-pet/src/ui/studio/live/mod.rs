use std::collections::{hash_map::DefaultHasher, HashSet};
use std::hash::{Hash, Hasher};
use std::time::Instant;

use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowTextLengthW, GetWindowTextW, SetWindowPos, SetWindowTextW, ShowWindow,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW,
};

use crate::bridges::pet_chat::{load_pet_chat_config, save_pet_chat_config, PetChatProvider};
use crate::core::affinity::bond_badge_label;
use crate::core::persona::{render_quote_template_with_user, PersonaArchetype, ReactionParticle};
use crate::core::settings::{clamp_desktop_size, PetSettings, SnapshotMetrics};
use crate::platform::gfx::{wide_null, RectI};
use crate::platform::sys::{open_folder_in_explorer, pick_folder_dialog, write_clipboard_text};

use super::{HitCmd, StudioAction, StudioTab, StudioWindow};

mod edit;

#[derive(Debug, Clone)]
pub(super) struct HitZone {
    pub rect: RectI,
    pub cmd: HitCmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScrollTarget {
    CatalogGrid,
    CatalogSkins,
    Assistant,
    BridgeRelay,
    McpLogs,
    WorkspaceList,
    WorkspaceRight,
    Quota,
    Settings,
    SquadChem,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollbarHit {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb: RectI,
    pub max_scroll: i32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollDrag {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb_h: i32,
    pub grab_off_y: i32,
    pub max_scroll: i32,
}

impl StudioWindow {
    pub(super) fn sync_child_edits(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let layouts = self.layouts();
        let cat_l = layouts.catalog;
        let ast_l = layouts.assistant;
        let ws_l = layouts.workspaces;
        let (_, ut_edit_r, _, _, ut_in_view) = self.settings_user_title_rects();
        unsafe {
            let focused = GetFocus();
            for (eh, r, on_tab) in [
                (self.edit_user_title, ut_edit_r, self.tab == StudioTab::Settings && ut_in_view),
                (self.edit_search, cat_l.search_edit, self.tab == StudioTab::Catalog),
                (self.edit_gemini, ast_l.gemini_edit, self.tab == StudioTab::Assistant),
                (self.edit_note, ast_l.note_edit, self.tab == StudioTab::Assistant),
                (self.edit_ws_name, ws_l.name_edit, self.tab == StudioTab::Workspaces),
            ] {
                if !eh.is_null() {
                    SetWindowPos(eh, std::ptr::null_mut(), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_NOZORDER);
                    let show = on_tab && (focused == eh || GetWindowTextLengthW(eh) > 0);
                    ShowWindow(eh, if show { SW_SHOW } else { SW_HIDE });
                }
            }
        }
    }

    pub(super) fn edit_has_text(&self, kind: u8) -> bool {
        let eh = match kind {
            1 => self.edit_gemini,
            2 => self.edit_note,
            3 => self.edit_ws_name,
            4 => self.edit_user_title,
            _ => self.edit_search,
        };
        !eh.is_null() && unsafe { GetFocus() == eh || GetWindowTextLengthW(eh) > 0 }
    }

    /// Single layout formula for the "Pet Calls You" row: (box, edit, save, reset, in_clip_view).
    pub(super) fn settings_user_title_rects(&mut self) -> (RectI, RectI, RectI, RectI, bool) {
        let sc = self.dpi_scale;
        let content = self.layouts().shell.content;
        let clip = RectI::new(content.x + sc.dp(18), content.y + sc.dp(10), content.w - sc.dp(36), content.h - sc.dp(20));
        let inner_w = clip.w - sc.dp(18);
        let left_w = (inner_w - sc.dp(12)) / 2;
        let h = super::tab_settings_presets::compute_settings_card_heights(sc, false, false, false);
        let btn_h = sc.dp(28).max(28);
        let cy = clip.y - self.set_scroll + h.top_bar_h + h.hdr_h + (h.row_h - btn_h) / 2;
        let right = clip.x + left_w - sc.dp(12);
        let reset_r = RectI::new(right - sc.dp(74), cy, sc.dp(74), btn_h);
        let save_r = RectI::new(reset_r.x - sc.dp(6) - sc.dp(50), cy, sc.dp(50), btn_h);
        let box_r = RectI::new(save_r.x - sc.dp(6) - sc.dp(110), cy, sc.dp(110), btn_h);
        let edit_r = RectI::new(box_r.x + sc.dp(8), box_r.y + sc.dp(5), (box_r.w - sc.dp(16)).max(8), (box_r.h - sc.dp(10)).max(8));
        let in_view = self.settings_filter == super::SettingsFilter::Basic && cy >= clip.y + 2 && cy + btn_h <= clip.y + clip.h - 2;
        (box_r, edit_r, save_r, reset_r, in_view)
    }

    /// Mirror `settings.user_title` into the edit unless the user is typing in it.
    pub(super) fn sync_user_title_edit(&mut self) {
        let eh = self.edit_user_title;
        if eh.is_null() || unsafe { GetFocus() == eh } {
            return;
        }
        if self.read_edit(eh) != self.settings.user_title {
            unsafe { SetWindowTextW(eh, wide_null(&self.settings.user_title).as_ptr()) };
        }
    }

    pub(super) fn read_edit(&self, eh: HWND) -> String {
        if eh.is_null() {
            return String::new();
        }
        unsafe {
            let n = GetWindowTextLengthW(eh);
            if n <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (n as usize) + 2];
            let got = GetWindowTextW(eh, buf.as_mut_ptr(), buf.len() as i32);
            if got <= 0 {
                String::new()
            } else {
                String::from_utf16_lossy(&buf[..got as usize]).trim().to_string()
            }
        }
    }

    pub(super) fn clear_edit(&self, eh: HWND) {
        if !eh.is_null() {
            unsafe { SetWindowTextW(eh, wide_null("").as_ptr()) };
        }
    }

    pub(super) fn compute_live_fingerprint(
        settings: &PetSettings,
        metrics: &SnapshotMetrics,
        online: bool,
        visible: bool,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        online.hash(&mut h);
        visible.hash(&mut h);
        settings.pet_id.hash(&mut h);
        settings.language.hash(&mut h);
        settings.desktop_size.hash(&mut h);
        settings.desktop_hud_style.hash(&mut h);
        settings.pet_approval_mode.hash(&mut h);
        settings.global_hotkey.hash(&mut h);
        settings.recent_pets.hash(&mut h);
        settings.favorite_pets.len().hash(&mut h);
        settings.companion_pets.hash(&mut h);
        settings.swarm_companions.hash(&mut h);
        settings.swarm_max_companions.hash(&mut h);
        settings.social_frequency.hash(&mut h);
        settings.pet_count.hash(&mut h);
        [
            settings.show_desktop_quota_ring,
            settings.show_desktop_ctx_ring,
            settings.show_desktop_cache_ring,
            settings.hide_metrics_offline,
            settings.show_bubble,
            settings.show_shadow,
            settings.free_roam,
            settings.window_physics,
            settings.multi_monitor,
            settings.snap_to_taskbar,
            settings.always_on_top,
            settings.auto_hide_fullscreen,
            settings.ghost_mode,
            settings.static_idle,
            settings.wake_antigravity_on_chat,
            settings.sound_alert,
            settings.swarm_stand_still_when_working,
            settings.swarm_lock_interact_when_working,
            settings.swarm_show_badges,
            settings.swarm_sync_main_phase,
            settings.desktop_control_enabled,
            settings.capture_exclude_pet,
            settings.gemini_auto_paste,
            settings.gemini_auto_submit,
        ]
        .hash(&mut h);
        metrics.quota_pct.map(f32::to_bits).hash(&mut h);
        metrics.ctx_pct.map(f32::to_bits).hash(&mut h);
        metrics.cache_pct.map(f32::to_bits).hash(&mut h);
        metrics.cache_warmth_left_sec.hash(&mut h);
        metrics.context_used.hash(&mut h);
        metrics.context_limit.hash(&mut h);
        metrics.context_step_count.hash(&mut h);
        metrics.speed_tps.to_bits().hash(&mut h);
        metrics.usage_session.turns.hash(&mut h);
        metrics.usage_today.turns.hash(&mut h);
        metrics.active_swarms.hash(&mut h);
        for ag in &metrics.active_agents {
            if ag.is_subagent {
                ag.id.hash(&mut h);
                ag.title.hash(&mut h);
                ag.status.hash(&mut h);
            }
        }
        metrics.recent_conversations.len().hash(&mut h);
        metrics.active_conv_title.hash(&mut h);
        metrics.active_conv_id.hash(&mut h);
        metrics.is_conv_pinned.hash(&mut h);
        settings.pinned_conversation_id.hash(&mut h);
        for c in metrics.recent_conversations.iter().take(8) {
            c.id.hash(&mut h);
            c.title.hash(&mut h);
        }
        h.finish()
    }

    pub(super) fn compute_assist_ui_fp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.mcp.is_running().hash(&mut h);
        self.mcp.status_seq().hash(&mut h);
        crate::core::diagnostic_seq().hash(&mut h);
        self.assistant.oauth_connected_count().hash(&mut h);
        self.assistant.is_compact_mcp_tools().hash(&mut h);
        let ws = self.assistant.active_workspace();
        ws.as_ref().map(|w| w.id.as_str()).unwrap_or("").hash(&mut h);
        ws.as_ref().map(|w| (w.allow_workspace_write, w.allow_workspace_shell)).hash(&mut h);
        let banner_alive = self
            .banner_msg
            .as_ref()
            .is_some_and(|(_, _, until)| Instant::now() < *until);
        banner_alive.hash(&mut h);
        self.desktop_ctl
            .as_ref()
            .map(|c| {
                let s = c.status();
                (s.state as u8, s.remote_enabled, s.actions_done)
            })
            .hash(&mut h);
        h.finish()
    }

    pub(super) fn dispatch_workspace_cmd(&mut self, cmd: HitCmd) {
        match cmd {
            HitCmd::CreateWorkspace => self.handle_create_workspace(),
            HitCmd::SelectWorkspace(id) => {
                self.selected_ws_id = id.clone();
                if !self.assistant.active_workspace_id().is_empty() {
                    let _ = self.assistant.set_active_workspace(&id);
                }
                self.ws_scroll = 0;
                self.invalidate();
            }
            HitCmd::ActivateWorkspace(id) => {
                if self.assistant.set_active_workspace(&id) {
                    self.selected_ws_id = id;
                    self.ws_scroll = 0;
                    self.set_banner(self.tr("Đã kích hoạt Project Workspace cho MCP!", "Activated Project Workspace for MCP!", "已启用 MCP 项目工作区！"), true);
                }
            }
            HitCmd::DisableWorkspace => {
                if self.selected_ws_id.is_empty() {
                    self.selected_ws_id = self.assistant.active_workspace_id();
                }
                if self.assistant.disable_active_workspace() {
                    self.set_banner(self.tr("Đã tắt MCP Workspace (chưa project nào active).", "Disabled MCP Workspace (no active project).", "已停用 MCP 工作区（当前无启用项目）。"), true);
                }
            }
            HitCmd::DeleteWorkspace(id) => {
                if self.assistant.delete_workspace(&id) {
                    if self.selected_ws_id == id {
                        self.selected_ws_id = self.assistant.active_workspace_id();
                    }
                    self.ws_scroll = 0;
                    self.set_banner(self.tr("Đã xóa Project.", "Deleted Project.", "已删除项目。"), true);
                }
            }
            HitCmd::AddWorkspaceRoot(id) => self.handle_add_workspace_root(&id),
            HitCmd::RemoveWorkspaceRoot(id, folder) => {
                if self.assistant.remove_workspace_root(&id, &folder) {
                    self.set_banner(self.tr("Đã gỡ thư mục khỏi Project.", "Removed folder from Project.", "已从项目中移除文件夹。"), true);
                }
            }
            HitCmd::OpenWorkspaceFolder(folder) => {
                if !open_folder_in_explorer(&folder) {
                    self.set_banner(self.tr("Không thể mở thư mục (đường dẫn không tồn tại).", "Could not open folder (path does not exist).", "无法打开文件夹（路径不存在）。"), false);
                }
            }
            HitCmd::ToggleWorkspaceWrite(id, cur) => {
                if self.assistant.update_workspace_flags(&id, Some(!cur), None) { self.invalidate(); }
            }
            HitCmd::ToggleWorkspaceShell(id, cur) => {
                if self.assistant.update_workspace_flags(&id, None, Some(!cur)) { self.invalidate(); }
            }
            HitCmd::RemoveSavedAllowRule(id, rule_id) => {
                if self.assistant.remove_saved_allow_rule(&id, &rule_id) {
                    self.set_banner(self.tr("Đã xóa Saved Allow rule.", "Removed Saved Allow rule.", "已删除永久允许规则。"), true);
                }
            }
            HitCmd::ClearSavedAllowRules(id) => {
                if self.assistant.clear_saved_allow_rules(&id) {
                    self.set_banner(self.tr("Đã xóa toàn bộ Saved Allow rules.", "Cleared all Saved Allow rules.", "已清空所有永久允许规则。"), true);
                }
            }
            HitCmd::ToggleUrlKey => {
                let next = !self.assistant.is_url_key_enabled();
                self.mcp.set_url_key_enabled(next);
                let msg = if next {
                    self.tr("Đã bật URL Key (?key=) cho Gemini Web.", "Enabled URL Key (?key=) for Gemini Web.", "已为 Gemini Web 启用 URL Key (?key=)。")
                } else {
                    self.tr("Đã tắt URL Key (?key=).", "Disabled URL Key (?key=).", "已关闭 URL Key (?key=)。")
                };
                self.set_banner(msg, true);
            }
            HitCmd::CopyGeminiMcpUrl => self.handle_copy_gemini_mcp_url(),
            HitCmd::RotateUrlToken => {
                if !self.mcp.rotate_url_token().is_empty() {
                    self.set_banner(self.tr("Đã đổi ?key= URL Token mới!", "Rotated ?key= URL Token!", "已更换新的 ?key= URL Token！"), true);
                }
            }
            HitCmd::CopyWorkspaceStarterPrompt => self.handle_copy_workspace_starter_prompt(),
            HitCmd::CancelMcpJob(job_id) => self.handle_cancel_mcp_job(&job_id),
            _ => {}
        }
    }

    pub(super) fn active_swarm_workers(&self) -> Vec<(String, String, String)> {
        merge_active_swarm_workers(&self.metrics)
    }

    pub(super) fn handle_hotkey_capture_key(&mut self, vk: u32) -> bool {
        if !self.hotkey_capture_active {
            return false;
        }
        if vk == 0x1B {
            self.hotkey_capture_active = false;
            self.invalidate();
            return true;
        }
        // Ignore bare modifier key presses while waiting for the main key.
        if matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
            return true;
        }
        let Some(key_name) = vk_to_hotkey_name(vk) else {
            return true;
        };
        let (ctrl, alt, shift, win) = unsafe {
            (
                (GetKeyState(0x11) as u16 & 0x8000) != 0,
                (GetKeyState(0x12) as u16 & 0x8000) != 0,
                (GetKeyState(0x10) as u16 & 0x8000) != 0,
                (GetKeyState(0x5B) as u16 & 0x8000) != 0
                    || (GetKeyState(0x5C) as u16 & 0x8000) != 0,
            )
        };
        if !ctrl && !alt && !shift && !win {
            self.set_banner(
                self.tr(
                    "Cần ít nhất 1 phím bổ trợ (Ctrl, Alt, Shift hoặc Win).",
                    "Requires at least 1 modifier key (Ctrl, Alt, Shift, or Win).",
                    "至少需要 1 个修饰键（Ctrl、Alt、Shift 或 Win）。",
                ),
                false,
            );
            return true;
        }
        let combo = format_hotkey_combo(ctrl, alt, shift, win, &key_name);
        self.hotkey_capture_active = false;
        self.settings.global_hotkey = combo.clone();
        let mut m = Map::new();
        m.insert("globalHotkey".to_string(), Value::from(combo.clone()));
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
        let msg = match self.lang_code() {
            "en" => format!("Quick Chat Hotkey updated: {combo}"),
            "zh" => format!("Quick Chat 快捷键已更新：{combo}"),
            _ => format!("Đã đặt phím tắt Quick Chat: {combo}"),
        };
        self.set_banner(msg, true);
        true
    }

    pub(super) fn dispatch_extended_cmd(&mut self, cmd: HitCmd) -> bool {
        match cmd {
            HitCmd::ClearSearch => {
                self.clear_edit(self.edit_search);
                self.search_query.clear();
                self.rebuild_filtered_groups();
                self.ensure_preview_loaded();
                self.invalidate();
                true
            }
            HitCmd::PersonaFilter(arch) => {
                self.persona_filter = arch;
                self.rebuild_filtered_groups();
                self.ensure_preview_loaded();
                self.invalidate();
                true
            }
            HitCmd::PickCompanionForSlot(slot_idx) => {
                self.picking_companion_slot = Some(slot_idx);
                self.tab = StudioTab::Catalog;
                self.sync_child_edits();
                self.invalidate();
                true
            }
            HitCmd::AssignCompanionSlot(slot_idx, pid) => {
                let max_c = self.settings.swarm_max_companions.clamp(1, 5) as usize;
                let mut list = self.settings.companion_pets.clone();
                list.retain(|x| x != &pid);
                if slot_idx < list.len() {
                    list.insert(slot_idx, pid);
                } else {
                    list.push(pid);
                }
                list.truncate(max_c);
                self.settings.companion_pets = list.clone();
                let mut m = Map::new();
                m.insert("companionPets".to_string(), Value::from(list));
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
                self.picking_companion_slot = None;
                self.tab = StudioTab::Companions;
                self.sync_child_edits();
                self.set_banner(
                    self.tr(
                        "Đã gán Pet phụ vào đội hình!",
                        "Assigned companion pet to slot!",
                        "已将副宠分配到槽位！",
                    ),
                    true,
                );
                true
            }
            HitCmd::TestInspectorReaction => {
                self.trigger_inspector_reaction();
                true
            }
            HitCmd::ToggleModelPopover => {
                self.model_popover_open = !self.model_popover_open;
                self.invalidate();
                true
            }
            HitCmd::ToggleConvPopover => {
                self.conv_popover_open = !self.conv_popover_open;
                self.invalidate();
                true
            }
            HitCmd::SelectPinnedConv(id) => {
                self.conv_popover_open = false;
                self.settings.pinned_conversation_id = id.clone();
                let pinned = !id.is_empty();
                let _ = self.action_tx.send(StudioAction::SetPinnedConversation(id));
                self.set_banner(
                    if pinned {
                        self.tr("Đã ghim phiên theo dõi.", "Session pinned.", "已固定会话。")
                    } else {
                        self.tr("Đã chuyển về Tự động theo dõi phiên active.", "Auto-following the active session.", "已切换为自动跟随活动会话。")
                    },
                    true,
                );
                true
            }
            HitCmd::SelectPetChatModel(model) => {
                let rt_dir = self.assistant.rt_dir();
                let mut cfg = load_pet_chat_config(&rt_dir);
                match cfg.provider {
                    PetChatProvider::GeminiApi => cfg.gemini_model = model.clone(),
                    PetChatProvider::Ollama => cfg.ollama_model = model.clone(),
                }
                self.model_popover_open = false;
                if save_pet_chat_config(&rt_dir, &cfg) {
                    let msg = match self.lang_code() {
                        "en" => format!("Pet Chat Model: {model}"),
                        "zh" => format!("Pet Chat 模型: {model}"),
                        _ => format!("Model Pet Chat: {model}"),
                    };
                    self.set_banner(msg, true);
                } else {
                    self.set_banner(
                        self.tr(
                            "Không thể lưu cấu hình Pet Chat.",
                            "Failed to save Pet Chat settings.",
                            "无法保存 Pet Chat 配置。",
                        ),
                        false,
                    );
                }
                true
            }
            HitCmd::StartHotkeyCapture => {
                self.hotkey_capture_active = true;
                self.model_popover_open = false;
                self.invalidate();
                true
            }
            HitCmd::SetGlobalHotkey(combo) => {
                self.hotkey_capture_active = false;
                self.settings.global_hotkey = combo.to_string();
                let mut m = Map::new();
                m.insert("globalHotkey".to_string(), Value::from(combo));
                let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
                let msg = match self.lang_code() {
                    "en" => format!("Quick Chat Hotkey updated: {combo}"),
                    "zh" => format!("Quick Chat 快捷键已更新：{combo}"),
                    _ => format!("Đã đặt phím tắt Quick Chat: {combo}"),
                };
                self.set_banner(msg, true);
                self.invalidate();
                true
            }
            HitCmd::AdjustSizeDelta(delta) => {
                let next = clamp_desktop_size(self.settings.desktop_size + delta);
                self.settings.desktop_size = next;
                let _ = self.action_tx.send(StudioAction::SetSize(next));
                self.invalidate();
                true
            }
            HitCmd::PlayChemEncounter => {
                let _ = self.action_tx.send(StudioAction::GatherCompanions);
                let lang = self.lang_code();
                let bonds = self
                    .affinity
                    .squad_chemistry(&self.settings.pet_id, &self.settings.companion_pets);
                let msg = if bonds.is_empty() {
                    self.tr(
                        "Đã triệu hồi các Pet lại gần! (Chưa có cặp Chemistry nào được kích hoạt)",
                        "Gathered pets! (No active Chemistry bonds yet)",
                        "已召集宠物！（当前暂无激活的化学反应羁绊）",
                    )
                    .to_string()
                } else {
                    let first = &bonds[0];
                    let badge = bond_badge_label(&first.category, &first.tone, lang);
                    match lang {
                        "en" => format!(
                            "Chemistry Encounter: {} active bond(s) · {badge}",
                            bonds.len()
                        ),
                        "zh" => format!(
                            "化学反应碰面：已激活 {} 组羁绊 · {badge}",
                            bonds.len()
                        ),
                        _ => format!(
                            "Chạm mặt Chemistry: {} liên kết đang bật · {badge}",
                            bonds.len()
                        ),
                    }
                };
                self.set_banner(msg, true);
                true
            }
            HitCmd::PlayChemPair(left_id, right_id) => {
                let lang = self.lang_code();
                let (ln, _, _) = self.resolve_pet_display_and_persona(&left_id);
                let (rn, _, _) = self.resolve_pet_display_and_persona(&right_id);
                let badge = self
                    .affinity
                    .find_pair(&left_id, &right_id)
                    .map(|p| bond_badge_label(&p.category, &p.tone, lang))
                    .unwrap_or_default();
                let _ = self
                    .action_tx
                    .send(StudioAction::TestChemPair(left_id, right_id));
                let msg = match lang {
                    "en" => format!("Testing pair: {ln} ⚡ {rn} ({badge})"),
                    "zh" => format!("正在测试羁绊：{ln} ⚡ {rn}（{badge}）"),
                    _ => format!("Đang test cặp: {ln} ⚡ {rn} ({badge})"),
                };
                self.set_banner(msg, true);
                true
            }
            HitCmd::PlayChemCircle(ids) => {
                let lang = self.lang_code();
                let (n0, _, _) = self.resolve_pet_display_and_persona(&ids[0]);
                let (n1, _, _) = self.resolve_pet_display_and_persona(&ids[1]);
                let (n2, _, _) = self.resolve_pet_display_and_persona(&ids[2]);
                let _ = self.action_tx.send(StudioAction::TestChemCircle(ids));
                let msg = match lang {
                    "en" => format!("Testing 3-Pet Circle: {n0} · {n1} · {n2}"),
                    "zh" => format!("正在测试三人互动圈：{n0} · {n1} · {n2}"),
                    _ => format!("Đang test vòng 3 Pet: {n0} · {n1} · {n2}"),
                };
                self.set_banner(msg, true);
                true
            }
            _ => false,
        }
    }

    fn trigger_inspector_reaction(&mut self) {
        let Some((vid, name, series, rarity)) = self.catalog.as_ref().and_then(|c| {
            c.by_id
                .get(&self.selected_variant_id)
                .map(|v| (v.id.clone(), v.name.clone(), v.series.clone(), v.rarity))
        }) else {
            return;
        };
        let lang = self.lang_code();
        let spec = self.personas.resolve(&vid, &name, &series, rarity);
        let quote = if let Some(hq) = self
            .personas
            .hero_quotes(&vid, "tap", lang)
            .or_else(|| self.personas.hero_quotes(&vid, "greet", lang))
            .and_then(|list| list.first())
        {
            render_quote_template_with_user(hq, &name, spec.register, lang, 1, None, Some(&self.settings.user_title))
        } else {
            let user_word = spec.register.effective_user_word(lang, &self.settings.user_title);
            default_inspector_reaction_quote(spec.archetype, &name, lang, user_word)
        };
        self.inspector_reaction_msg =
            Some((quote, Instant::now() + std::time::Duration::from_secs(3)));
        let base_x = 120.0;
        let base_y = 72.0;
        self.inspector_particles = vec![
            ReactionParticle::new(base_x - 28.0, base_y, 1.0, spec.particle),
            ReactionParticle::new(base_x + 26.0, base_y - 10.0, 0.95, spec.particle),
            ReactionParticle::new(base_x + 4.0, base_y - 24.0, 0.9, spec.particle),
        ];
        self.invalidate();
    }
}

mod mcp_actions;

#[cfg(test)]
mod tests;


pub(super) fn merge_active_swarm_workers(metrics: &SnapshotMetrics) -> Vec<(String, String, String)> {
    let mut out = Vec::with_capacity(metrics.active_swarms.len() + metrics.active_agents.len());
    let mut seen = HashSet::new();
    for (id, lbl, st) in &metrics.active_swarms {
        if seen.insert(id.clone()) {
            out.push((id.clone(), lbl.clone(), st.clone()));
        }
    }
    for ag in &metrics.active_agents {
        if ag.is_subagent
            && matches!(
                ag.status.as_str(),
                "thinking" | "coding" | "running" | "waiting" | "working"
            )
            && seen.insert(ag.id.clone())
        {
            let lbl = if ag.title.trim().is_empty() {
                ag.id.clone()
            } else {
                ag.title.clone()
            };
            out.push((ag.id.clone(), lbl, ag.status.clone()));
        }
    }
    out
}

pub(super) fn vk_to_hotkey_name(vk: u32) -> Option<String> {
    let s = match vk {
        0x20 => "Space".to_string(),
        0x0D => "Enter".to_string(),
        0x09 => "Tab".to_string(),
        0x08 => "Backspace".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x24 => "Home".to_string(),
        0x23 => "End".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x25 => "Left".to_string(),
        0x26 => "Up".to_string(),
        0x27 => "Right".to_string(),
        0x28 => "Down".to_string(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0xBA => ";".to_string(),
        0xBB => "=".to_string(),
        0xBC => ",".to_string(),
        0xBD => "-".to_string(),
        0xBE => ".".to_string(),
        0xBF => "/".to_string(),
        0xC0 => "`".to_string(),
        _ => return None,
    };
    Some(s)
}

pub(super) fn format_hotkey_combo(
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    key_name: &str,
) -> String {
    let mut parts = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Win");
    }
    parts.push(key_name);
    parts.join("+")
}

fn default_inspector_reaction_quote(arch: PersonaArchetype, name: &str, lang: &str, user_word: &str) -> String {
    match lang {
        "en" => match arch {
            PersonaArchetype::GentleWarm => format!("{name}: Take a breath, I'm right here with you."),
            PersonaArchetype::CheerfulEnergetic => format!("{name}: Ready for action! Let's go!"),
            PersonaArchetype::CoolStoic => format!("{name}: Understood. Stay focused."),
            PersonaArchetype::VeteranMature => format!("{name}: Steady pace wins the day."),
            PersonaArchetype::FieryHotheaded => format!("{name}: Don't hold back—let's push through!"),
            PersonaArchetype::ScholarTactician => format!("{name}: Parameters look solid. Proceeding."),
            PersonaArchetype::ShyReserved => format!("{name}: U-um... I'll do my best!"),
            PersonaArchetype::BossImposing => format!("{name}: Witness my resolve."),
            PersonaArchetype::MechanicalUnit => format!("{name}: Systems nominal. Awaiting orders."),
        },
        "zh" => match arch {
            PersonaArchetype::GentleWarm => format!("{name}：别太累了，我会一直陪着你的。"),
            PersonaArchetype::CheerfulEnergetic => format!("{name}：元气满满！随时准备出发！"),
            PersonaArchetype::CoolStoic => format!("{name}：明白，保持专注。"),
            PersonaArchetype::VeteranMature => format!("{name}：稳扎稳打，方能致胜。"),
            PersonaArchetype::FieryHotheaded => format!("{name}：别犹豫，直接上吧！"),
            PersonaArchetype::ScholarTactician => format!("{name}：参数正常，按计划推进。"),
            PersonaArchetype::ShyReserved => format!("{name}：那、那个……我会努力的！"),
            PersonaArchetype::BossImposing => format!("{name}：见识一下我的威严吧。"),
            PersonaArchetype::MechanicalUnit => format!("{name}：系统运行正常，等待指令。"),
        },
        _ => match arch {
            PersonaArchetype::GentleWarm => format!("{name}: Đừng quá sức nhé, tôi luôn ở đây cùng {user_word}."),
            PersonaArchetype::CheerfulEnergetic => format!("{name}: Sẵn sàng hết mình rồi đây!"),
            PersonaArchetype::CoolStoic => format!("{name}: Đã rõ. Giữ vững tập trung."),
            PersonaArchetype::VeteranMature => format!("{name}: Cứ bình tĩnh từng bước một."),
            PersonaArchetype::FieryHotheaded => format!("{name}: Đừng chần chừ nữa, tiến lên thôi!"),
            PersonaArchetype::ScholarTactician => format!("{name}: Thông số ổn định. Tiếp tục triển khai."),
            PersonaArchetype::ShyReserved => format!("{name}: Ư-ừm... mình sẽ cố gắng hết sức!"),
            PersonaArchetype::BossImposing => format!("{name}: Hãy chứng kiến khí thế của ta."),
            PersonaArchetype::MechanicalUnit => format!("{name}: Hệ thống ổn định. Đang chờ lệnh."),
        },
    }
}

