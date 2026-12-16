use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use serde_json::Value;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowTextLengthW, GetWindowTextW, SetWindowPos, SetWindowTextW, ShowWindow,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW,
};

use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::platform::gfx::{wide_null, RectI};
use crate::platform::sys::{open_folder_in_explorer, pick_folder_dialog, write_clipboard_text};

use super::{HitCmd, StudioTab, StudioWindow};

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
    WorkspaceList,
    WorkspaceRight,
    Quota,
    Settings,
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
        unsafe {
            let focused = GetFocus();
            for (eh, r, on_tab) in [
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
            _ => self.edit_search,
        };
        !eh.is_null() && unsafe { GetFocus() == eh || GetWindowTextLengthW(eh) > 0 }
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
        settings.favorite_pets.len().hash(&mut h);
        settings.companion_pets.hash(&mut h);
        settings.swarm_companions.hash(&mut h);
        settings.swarm_max_companions.hash(&mut h);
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
        metrics.recent_conversations.len().hash(&mut h);
        metrics.active_conv_title.hash(&mut h);
        h.finish()
    }

    pub(super) fn compute_assist_ui_fp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.mcp.is_running().hash(&mut h);
        self.mcp.status_seq().hash(&mut h);
        crate::core::diagnostic_seq().hash(&mut h);
        self.assistant.oauth_connected_count().hash(&mut h);
        self.assistant.active_workspace_id().hash(&mut h);
        let banner_alive = self
            .banner_msg
            .as_ref()
            .is_some_and(|(_, _, until)| Instant::now() < *until);
        banner_alive.hash(&mut h);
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
            _ => {}
        }
    }

    fn effective_mcp_url(st: &Value) -> (String, bool) {
        let public_mcp = st
            .get("tunnel")
            .and_then(|t| t.get("mcpUrl"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !public_mcp.is_empty() {
            return (public_mcp.to_string(), true);
        }
        let port = st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        (format!("http://127.0.0.1:{port}/mcp"), false)
    }

    pub(super) fn handle_copy_mcp_token(&mut self) {
        let tok = self
            .mcp
            .status_json()
            .get("token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !tok.is_empty() && write_clipboard_text(&tok) {
            self.set_banner(
                self.tr("Đã copy Bearer Token (dùng cho Header hoặc OAuth Passcode)!", "Copied Bearer Token (Header or OAuth Passcode)!", "已复制 Bearer Token（可用于请求头或 OAuth 口令）！"),
                true,
            );
        }
    }

    pub(super) fn handle_copy_mcp_url(&mut self) {
        let st = self.mcp.status_json();
        let (url, is_public) = Self::effective_mcp_url(&st);
        if write_clipboard_text(&url) {
            let lbl = if is_public {
                self.tr("Đã copy Public HTTPS MCP URL!", "Copied Public HTTPS MCP URL!", "已复制公网 HTTPS MCP URL！")
            } else {
                self.tr("Đã copy Local MCP URL (http://127.0.0.1)!", "Copied Local MCP URL (http://127.0.0.1)!", "已复制本地 MCP URL (http://127.0.0.1)！")
            };
            self.set_banner(lbl, true);
        }
    }

    pub(super) fn handle_copy_mcp_config(&mut self) {
        let st = self.mcp.status_json();
        let (url, is_public) = Self::effective_mcp_url(&st);
        let tok = st.get("token").and_then(|v| v.as_str()).unwrap_or("");
        let cfg = serde_json::json!({
            "mcpServers": {
                "desktop-pet": {
                    "url": url,
                    "headers": {
                        "Authorization": format!("Bearer {tok}")
                    }
                }
            }
        });
        let text = serde_json::to_string_pretty(&cfg).unwrap_or_default();
        if !text.is_empty() && write_clipboard_text(&text) {
            let scope = if is_public { "Public HTTPS" } else { "Local" };
            let msg = match self.lang_code() {
                "en" => format!("Copied MCP Config JSON ({scope})!"),
                "zh" => format!("已复制 MCP 配置 JSON（{scope}）！"),
                _ => format!("Đã copy MCP Config JSON ({scope})!"),
            };
            self.set_banner(msg, true);
        }
    }

    pub(super) fn handle_rotate_mcp_token(&mut self) {
        let new_tok = self.mcp.rotate_token();
        if !new_tok.is_empty() {
            let _ = write_clipboard_text(&new_tok);
            self.set_banner(
                self.tr("Đã tạo Bearer Token mới & copy vào Clipboard!", "Generated new Bearer Token & copied to Clipboard!", "已生成新 Bearer Token 并复制到剪贴板！"),
                true,
            );
        } else {
            self.set_banner(
                self.tr("Không thể xoay Bearer Token.", "Failed to rotate Bearer Token.", "无法轮换 Bearer Token。"),
                false,
            );
        }
    }

    pub(super) fn handle_revoke_mcp_oauth(&mut self) {
        let n = self.mcp.revoke_oauth();
        let msg = match self.lang_code() {
            "en" => format!("Revoked {n} authorized OAuth sessions."),
            "zh" => format!("已撤销 {n} 个已授权的 OAuth 会话。"),
            _ => format!("Đã thu hồi {n} phiên OAuth đã cấp quyền."),
        };
        self.set_banner(msg, true);
    }

    pub(super) fn handle_select_tunnel_provider(&mut self, prov: &'static str) {
        self.mcp.set_tunnel_provider(prov);
        let lbl = if prov == "cloudflared" {
            self.tr("Đã chọn Cloudflare Quick Tunnel (không cần tài khoản).", "Selected Cloudflare Quick Tunnel (no account required).", "已选择 Cloudflare Quick Tunnel（无需账号）。")
        } else {
            self.tr("Đã chọn Tailscale Funnel (URL cố định).", "Selected Tailscale Funnel (fixed URL).", "已选择 Tailscale Funnel（固定域名）。")
        };
        self.set_banner(lbl, true);
    }

    pub(super) fn handle_create_workspace(&mut self) {
        let title = self.tr("Chọn thư mục gốc cho Project Workspace", "Select root folder for Project Workspace", "选择项目工作区根目录");
        let Some(folder) = pick_folder_dialog("", title) else {
            return;
        };
        let typed = self.read_edit(self.edit_ws_name);
        let name = if typed.is_empty() {
            std::path::Path::new(&folder)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Project")
                .to_string()
        } else {
            typed
        };
        match self.assistant.create_workspace(&name, Some(&folder)) {
            Ok(ws) => {
                self.clear_edit(self.edit_ws_name);
                self.ws_scroll = 0;
                let msg = match self.lang_code() {
                    "en" => format!("Created Project \"{}\"!", ws.name),
                    "zh" => format!("已创建项目“{}”！", ws.name),
                    _ => format!("Đã tạo Project \"{}\"!", ws.name),
                };
                self.set_banner(msg, true);
            }
            Err(e) => self.set_banner(e, false),
        }
    }

    pub(super) fn handle_add_workspace_root(&mut self, id: &str) {
        let title = self.tr("Chọn thư mục thêm vào Project", "Select folder to add to Project", "选择要添加到项目的文件夹");
        let Some(folder) = pick_folder_dialog("", title) else {
            return;
        };
        match self.assistant.add_workspace_root(id, &folder) {
            Ok(_) => self.set_banner(
                self.tr("Đã thêm thư mục vào Project!", "Added folder to Project!", "已添加文件夹到项目！"),
                true,
            ),
            Err(e) => self.set_banner(e, false),
        }
    }

    pub(super) fn handle_copy_gemini_mcp_url(&mut self) {
        let st = self.mcp.status_json();
        let (base, is_public) = Self::effective_mcp_url(&st);
        let url_tok = st
            .get("urlToken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.assistant.get_url_token());
        let full = if url_tok.is_empty() { base } else { format!("{base}?key={url_tok}") };
        if write_clipboard_text(&full) {
            let lbl = if is_public {
                self.tr("Đã copy Gemini Public URL (?key=)!", "Copied Gemini Public URL (?key=)!", "已复制 Gemini 公网 URL (?key=)！")
            } else {
                self.tr("Đã copy Gemini Local URL (?key=)!", "Copied Gemini Local URL (?key=)!", "已复制 Gemini 本地 URL (?key=)！")
            };
            self.set_banner(lbl, true);
        }
    }

    pub(super) fn handle_copy_workspace_starter_prompt(&mut self) {
        let Some(ws) = self
            .assistant
            .active_workspace()
            .or_else(|| self.assistant.list_workspaces().into_iter().next())
        else {
            self.set_banner(
                self.tr("Chưa có Project nào để tạo Prompt.", "No Project yet to create Prompt.", "暂无项目可生成提示词。"),
                false,
            );
            return;
        };
        let roots_txt = if ws.roots.is_empty() {
            "(no root folders configured yet)".to_string()
        } else {
            ws.roots.join(", ")
        };
        let prompt = format!(
            "Project: {}\nWorkspace roots: {}\n\nUse the Desktop Pet MCP workspace tools (`ws_project_info`, `ws_list_dir`, `ws_read_file`, `ws_search_text`, `ws_edit_file`, `ws_run_command`) to inspect and work on this project.",
            ws.name, roots_txt
        );
        if write_clipboard_text(&prompt) {
            let msg = match self.lang_code() {
                "en" => format!("Copied Starter Prompt for \"{}\"!", ws.name),
                "zh" => format!("已复制项目“{}”的启动提示词！", ws.name),
                _ => format!("Đã copy Starter Prompt cho \"{}\"!", ws.name),
            };
            self.set_banner(msg, true);
        }
    }

    pub(super) fn handle_toggle_mcp(&mut self) {
        if self.mcp.is_running() {
            self.mcp.stop();
            self.assistant.update_mcp_config(&serde_json::json!({"enabled": false}));
            self.set_banner(
                self.tr("Đã tắt MCP Server & dừng Cloudflare Tunnel.", "Stopped MCP Server & Cloudflare Tunnel.", "已停止 MCP 服务器与内网穿透隧道。"),
                true,
            );
        } else {
            self.assistant.update_mcp_config(&serde_json::json!({"enabled": true}));
            if self.mcp.restart_listener() {
                self.set_banner(
                    self.tr("Đã bật MCP Server — sẵn sàng nhận kết nối AI!", "MCP Server started — ready for AI connections!", "MCP 服务器已启动 — 准备就绪！"),
                    true,
                );
            } else {
                self.set_banner(
                    self.tr("Không thể mở cổng MCP Server local.", "Failed to open local MCP Server port.", "无法打开本地 MCP 服务端口。"),
                    false,
                );
            }
        }
    }

    pub(super) fn handle_toggle_tunnel(&mut self) {
        let st = self.mcp.status_json();
        let active = matches!(
            st.get("tunnel").and_then(|t| t.get("state")).and_then(|v| v.as_str()),
            Some("running" | "starting")
        );
        if active {
            let _ = self.mcp.stop_tunnel(None);
            self.set_banner(
                self.tr("Đã dừng Public HTTPS Tunnel.", "Stopped Public HTTPS Tunnel.", "已停止公网 HTTPS 隧道。"),
                true,
            );
        } else {
            if !self.mcp.is_running() {
                self.assistant.update_mcp_config(&serde_json::json!({"enabled": true}));
                if !self.mcp.restart_listener() {
                    self.set_banner(
                        self.tr("Không thể bật MCP Server local để nối Tunnel.", "Cannot start local MCP Server for Tunnel.", "无法启动本地 MCP 服务以连接隧道。"),
                        false,
                    );
                    return;
                }
            }
            let r = self.mcp.start_tunnel(None);
            let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            let msg = if ok {
                self.tr("Đang khởi chạy Public HTTPS Tunnel (vui lòng đợi vài giây)...", "Starting Public HTTPS Tunnel (please wait a few seconds)...", "正在启动公网 HTTPS 隧道（请稍候数秒）...").to_string()
            } else {
                r.get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or(self.tr("Không thể mở tunnel", "Failed to open tunnel", "无法开启隧道"))
                    .to_string()
            };
            self.set_banner(msg, ok);
        }
    }
}
