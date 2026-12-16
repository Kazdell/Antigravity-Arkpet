use crate::platform::gfx::{fill_rr, fill_rr_border, stroke_top_rim, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{
    ACCENT_SOFT_BG, ACCENT_SOFT_FG, ACCENT_TOP, BG_CARD, BG_CARD_SEL, BG_INSET, BORDER_INSET,
    ERR_BG, ERR_FG, HAIRLINE, HOVER_ROW_BG, INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_FG,
    OK_SOFT_BG,
};

use super::layout::WorkspacesLayout;
use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    fn draw_workspaces_left_col(
        &mut self,
        l: &WorkspacesLayout,
        workspaces: &[crate::core::assistant::WorkspaceProject],
        selected_id: &str,
        active_id: &str,
    ) {
        self.draw_text(self.font_h2, self.tr("Projects (Workspaces)", "Projects (Workspaces)", "项目（工作区）"), l.left_col.x + 12, l.left_col.y + 12, INK_PRIMARY);
        let st_pill = RectI::new(l.left_col.x + l.left_col.w - 78, l.left_col.y + 10, 66, 20);
        if !active_id.is_empty() {
            self.draw_pill_btn(&st_pill, self.tr("Tắt WS", "Disable", "停用"), BtnTone::SoftSuccess, None);
            self.zone(st_pill, HitCmd::DisableWorkspace);
        } else {
            self.with_pm(|pm| fill_rr(pm, (st_pill.x as f32, st_pill.y as f32, st_pill.w as f32, st_pill.h as f32), 6.0, BG_INSET));
            self.draw_text_clipped(self.font_badge, self.tr("ĐÃ TẮT", "OFF", "已停用"), st_pill.x + 13, st_pill.y + 4, INK_MUTED, l.left_col);
        }

        if !self.edit_has_text(3) {
            self.draw_text_clipped(
                self.font_small,
                self.tr("Tên Project (tùy chọn)...", "Project Name (optional)...", "项目名称（可选）..."),
                l.name_box.x + 10,
                l.name_box.y + 7,
                INK_MUTED,
                l.name_box,
            );
        }
        self.zone(l.name_box, HitCmd::FocusEdit(3));
        self.draw_pill_btn(&l.create_btn, self.tr("+ Tạo Project", "+ New Project", "+ 新建项目"), BtnTone::PrimaryCta, Some(IconKind::FolderPlus));
        self.zone(l.create_btn, HitCmd::CreateWorkspace);

        if workspaces.is_empty() {
            self.ws_list_max_scroll = 0;
            self.ws_list_scroll = 0;
            self.draw_text_clipped(self.font_small, self.tr("Chưa có Project nào.", "No Projects yet.", "暂无项目。"), l.list_area.x + 4, l.list_area.y + 8, INK_MUTED, l.list_area);
            return;
        }
        let total_list_h = (workspaces.len() as i32 * 44 - 4).max(0);
        self.ws_list_max_scroll = (total_list_h - l.list_area.h).max(0);
        self.ws_list_scroll = self.ws_list_scroll.clamp(0, self.ws_list_max_scroll);
        let mut py = l.list_area.y - self.ws_list_scroll;
        for ws in workspaces {
            let row = RectI::new(l.list_area.x, py, l.list_area.w, 40);
            if row.y >= l.list_area.y && row.y + row.h <= l.list_area.y + l.list_area.h {
                let is_active = ws.id == active_id;
                let is_sel = ws.id == selected_id;
                let hov = row.contains(self.hover_pt.0, self.hover_pt.1);
                self.with_pm(|pm| {
                    let bg = if is_sel { BG_CARD_SEL } else if hov { HOVER_ROW_BG } else { BG_INSET };
                    let br = if is_sel { ACCENT_TOP } else { BORDER_INSET };
                    fill_rr_border(pm, (row.x as f32, row.y as f32, row.w as f32, row.h as f32), 8.0, bg, br);
                    if is_active {
                        fill_rr(pm, (row.x as f32 + 3.0, row.y as f32 + 7.0, 3.0, 26.0), 1.5, OK_FG);
                    }
                });
                let pill_w = if is_active { 32 } else { 0 };
                let nm = self.truncate(self.font_body, &ws.name, row.w - 46 - pill_w);
                self.draw_text_clipped(self.font_body, &nm, row.x + 12, row.y + 5, if is_sel || is_active { INK_PRIMARY } else { INK_SECONDARY }, row);
                if is_active {
                    let on_r = RectI::new(row.x + row.w - 62, row.y + 7, 28, 16);
                    self.with_pm(|pm| fill_rr(pm, (on_r.x as f32, on_r.y as f32, on_r.w as f32, on_r.h as f32), 5.0, OK_SOFT_BG));
                    self.draw_text_clipped(self.font_badge, "ON", on_r.x + 6, on_r.y + 2, OK_FG, row);
                }
                let sub = format!("{} folders · {} rules", ws.roots.len(), ws.saved_allow_rules.len());
                self.draw_text_clipped(self.font_badge, &sub, row.x + 12, row.y + 22, if is_active { OK_FG } else { INK_MUTED }, row);

                let del_r = RectI::new(row.x + row.w - 28, row.y + 8, 24, 24);
                self.draw_icon_btn(&del_r, IconKind::Trash, INK_MUTED);
                self.zone(del_r, HitCmd::DeleteWorkspace(ws.id.clone()));
                self.zone(row, HitCmd::SelectWorkspace(ws.id.clone()));
            }
            py += 44;
        }
        self.draw_scrollbar(ScrollTarget::WorkspaceList, l.list_area, self.ws_list_scroll, self.ws_list_max_scroll, l.list_area.h);
    }

    fn draw_workspace_section_box(&mut self, r: RectI, clip: RectI, title: &str) {
        let vy = r.y.max(clip.y);
        let vb = (r.y + r.h).min(clip.y + clip.h);
        if vb - vy > 10 {
            self.with_pm(|pm| {
                fill_rr_border(pm, (r.x as f32, vy as f32, r.w as f32, (vb - vy) as f32), 8.0, BG_INSET, BORDER_INSET);
            });
        }
        if r.y >= clip.y && r.y + 22 <= clip.y + clip.h {
            self.draw_text_clipped(self.font_badge, title, r.x + 12, r.y + 8, ACCENT_SOFT_FG, clip);
        }
    }

    fn draw_workspace_folders_and_rules(
        &mut self,
        ws: &crate::core::assistant::WorkspaceProject,
        clip: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
    ) {
        if *y >= clip.y && *y + 26 <= clip.y + clip.h {
            let root_hdr = match self.lang_code() {
                "en" => format!("Root Folders ({})", ws.roots.len()),
                "zh" => format!("根目录 ({})", ws.roots.len()),
                _ => format!("Thư mục gốc ({})", ws.roots.len()),
            };
            self.draw_text_clipped(self.font_h2, &root_hdr, x0, *y + 4, INK_PRIMARY, clip);
            let b_add = RectI::new(x0 + cw - 122, *y, 122, 24);
            self.draw_pill_btn(&b_add, self.tr("+ Thêm Folder", "+ Add Folder", "+ 添加目录"), BtnTone::SoftActive, Some(IconKind::FolderPlus));
            self.zone(b_add, HitCmd::AddWorkspaceRoot(ws.id.clone()));
        }
        *y += 30;

        if ws.roots.is_empty() {
            if *y >= clip.y && *y + 22 <= clip.y + clip.h {
                self.draw_text_clipped(self.font_small, self.tr("Chưa có thư mục nào.", "No folders added yet.", "暂无目录。"), x0 + 8, *y + 2, INK_MUTED, clip);
            }
            *y += 24;
        } else {
            for root in &ws.roots {
                if *y >= clip.y && *y + 28 <= clip.y + clip.h {
                    let row_r = RectI::new(x0, *y, cw, 26);
                    self.with_pm(|pm| fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), 6.0, BG_INSET, BORDER_INSET));
                    let open_r = RectI::new(x0 + cw - 74, *y + 2, 42, 22);
                    let del_r = RectI::new(x0 + cw - 28, *y + 2, 24, 22);
                    let tr = self.truncate(self.font_small, root, cw - 92);
                    self.draw_text_clipped(self.font_small, &tr, x0 + 10, *y + 5, INK_SECONDARY, clip);
                    self.draw_pill_btn(&open_r, self.tr("Mở", "Open", "打开"), BtnTone::Secondary, None);
                    self.zone(open_r, HitCmd::OpenWorkspaceFolder(root.to_string()));
                    self.draw_icon_btn(&del_r, IconKind::Trash, INK_MUTED);
                    self.zone(del_r, HitCmd::RemoveWorkspaceRoot(ws.id.clone(), root.to_string()));
                }
                *y += 30;
            }
        }
        *y += 8;

        if *y >= clip.y && *y + 24 <= clip.y + clip.h {
            let rule_hdr = match self.lang_code() {
                "zh" => format!("永久允许规则 ({})", ws.saved_allow_rules.len()),
                _ => format!("Saved Allow Rules ({})", ws.saved_allow_rules.len()),
            };
            self.draw_text_clipped(self.font_h2, &rule_hdr, x0, *y + 2, INK_PRIMARY, clip);
            if !ws.saved_allow_rules.is_empty() {
                let b_clr = RectI::new(x0 + cw - 78, *y, 78, 22);
                self.draw_pill_btn(&b_clr, self.tr("Xóa hết", "Clear All", "清空"), BtnTone::Secondary, None);
                self.zone(b_clr, HitCmd::ClearSavedAllowRules(ws.id.clone()));
            }
        }
        *y += 26;

        if ws.saved_allow_rules.is_empty() {
            if *y >= clip.y && *y + 20 <= clip.y + clip.h {
                self.draw_text_clipped(
                    self.font_small,
                    self.tr(
                        "Chưa có rule nào (bấm Lưu Allow (S) trên thẻ duyệt MCP).",
                        "No saved rules yet (click Save Allow (S) on MCP approval card).",
                        "暂无规则（可在 MCP 确认卡上点击“永久允许 (S)”）。",
                    ),
                    x0 + 8,
                    *y,
                    INK_MUTED,
                    clip,
                );
            }
            *y += 22;
            return;
        }
        for rule in &ws.saved_allow_rules {
            if *y >= clip.y && *y + 26 <= clip.y + clip.h {
                let row_r = RectI::new(x0, *y, cw, 24);
                self.with_pm(|pm| fill_rr(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), 6.0, BG_INSET));
                let line = format!("{} · {}", rule.tool, rule.target);
                let tr = self.truncate(self.font_small, &line, cw - 40);
                self.draw_text_clipped(self.font_small, &tr, x0 + 10, *y + 4, INK_SECONDARY, clip);
                let del_r = RectI::new(x0 + cw - 28, *y + 1, 24, 22);
                self.draw_icon_btn(&del_r, IconKind::Trash, INK_MUTED);
                self.zone(del_r, HitCmd::RemoveSavedAllowRule(ws.id.clone(), rule.id.clone()));
            }
            *y += 28;
        }
    }

    fn draw_workspace_tool_log(&mut self, footer: RectI) {
        self.with_pm(|pm| {
            fill_rr_border(pm, (footer.x as f32, footer.y as f32, footer.w as f32, footer.h as f32), 8.0, BG_INSET, BORDER_INSET);
        });
        let fx = footer.x + 10;
        let fw = (footer.w - 20).max(80);
        self.draw_text_clipped(self.font_badge, "WORKSPACES TOOL LOG", fx, footer.y + 7, ACCENT_SOFT_FG, footer);
        let tool_logs = self.mcp.tool_logs();
        if !tool_logs.is_empty() {
            let mut ly = footer.y + 24;
            for entry in tool_logs.iter().rev().take(4) {
                let line = format!("[{}] {} · {} -> {}", entry.ts, entry.tool, entry.target, entry.verdict);
                let tr = self.truncate(self.font_small, &line, fw);
                self.draw_text_clipped(self.font_small, &tr, fx, ly, INK_SECONDARY, footer);
                ly += 17;
            }
            return;
        }
        let logs = self.mcp.access_logs();
        if logs.is_empty() {
            self.draw_text_clipped(self.font_small, self.tr("Chưa có lượt gọi tool MCP nào.", "No MCP tool calls logged yet.", "暂无 MCP 工具调用记录。"), fx, footer.y + 26, INK_MUTED, footer);
            return;
        }
        let mut ly = footer.y + 24;
        for line in logs.iter().rev().take(4) {
            let tr = self.truncate(self.font_small, line, fw);
            self.draw_text_clipped(self.font_small, &tr, fx, ly, INK_SECONDARY, footer);
            ly += 17;
        }
    }

    fn workspace_mcp_status(&self) -> (&'static str, [u8; 4], [u8; 4]) {
        if !self.mcp.is_running() {
            return ("MCP: OFF", BG_INSET, INK_MUTED);
        }
        let mcp_st = self.mcp.status_json();
        let tun_state = mcp_st.get("tunnel").and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        match tun_state {
            "running" => ("MCP: ON · Tunnel: ON", OK_SOFT_BG, OK_FG),
            "starting" => ("MCP: ON · Tunnel: Starting", ACCENT_SOFT_BG, ACCENT_SOFT_FG),
            _ => ("MCP: ON · Local", ACCENT_SOFT_BG, ACCENT_SOFT_FG),
        }
    }

    fn draw_workspaces_right_col(
        &mut self,
        rc: RectI,
        selected_ws: Option<&crate::core::assistant::WorkspaceProject>,
        active_id: &str,
    ) {
        let x0 = rc.x + 16;
        let cw = (rc.w - 32).max(200);
        let footer_h = 92;
        let footer = RectI::new(x0, rc.y + rc.h - footer_h - 12, cw, footer_h);
        let clip = RectI::new(x0, rc.y + 12, cw, (rc.h - footer_h - 30).max(120));

        let Some(ws) = selected_ws else {
            self.ws_max_scroll = 0;
            self.ws_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr(
                    "Chọn hoặc tạo một Project ở cột trái để cấu hình quyền MCP & thư mục.",
                    "Select or create a Project on the left to configure MCP permissions & folders.",
                    "请在左侧选择或新建项目，以配置 MCP 权限与目录。",
                ),
                x0,
                clip.y + 8,
                INK_MUTED,
                clip,
            );
            self.draw_workspace_tool_log(footer);
            return;
        };

        let is_active = ws.id == active_id;
        let (status_lbl, status_bg, status_fg) = self.workspace_mcp_status();
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll.max(0));
        let mut y = clip.y - self.ws_scroll;
        let start_y = y;

        if y >= clip.y && y + 28 <= clip.y + clip.h {
            let toggle_btn_w = if is_active { 142 } else { 132 };
            let nm = self.truncate(self.font_h1, &ws.name, cw - toggle_btn_w - 10);
            self.draw_text_clipped(self.font_h1, &nm, x0, y + 2, INK_PRIMARY, clip);
            let act_r = RectI::new(x0 + cw - toggle_btn_w, y, toggle_btn_w, 26);
            if is_active {
                self.draw_pill_btn(&act_r, self.tr("Đang bật · Tắt", "Active · Disable", "已启用 · 停用"), BtnTone::SoftSuccess, Some(IconKind::Check));
                self.zone(act_r, HitCmd::DisableWorkspace);
            } else {
                self.draw_pill_btn(&act_r, self.tr("Kích hoạt", "Activate", "启用"), BtnTone::PrimaryCta, None);
                self.zone(act_r, HitCmd::ActivateWorkspace(ws.id.clone()));
            }
        }
        y += 32;

        if y >= clip.y && y + 26 <= clip.y + clip.h {
            let (sw, _) = self.measure(self.font_badge, status_lbl);
            let badge_w = (sw + 18).min(cw - 140);
            let st_r = RectI::new(x0, y + 2, badge_w, 20);
            self.with_pm(|pm| fill_rr(pm, (st_r.x as f32, st_r.y as f32, st_r.w as f32, st_r.h as f32), 6.0, status_bg));
            self.draw_text_clipped(self.font_badge, status_lbl, st_r.x + 9, st_r.y + 4, status_fg, clip);
            if active_id.is_empty() {
                let off_lbl = self.tr("Workspace: TẮT", "Workspace: OFF", "工作区: 已停用");
                let off_r = RectI::new(st_r.x + st_r.w + 8, y + 2, 118, 20);
                self.with_pm(|pm| fill_rr(pm, (off_r.x as f32, off_r.y as f32, off_r.w as f32, off_r.h as f32), 6.0, ERR_BG));
                self.draw_text_clipped(self.font_badge, off_lbl, off_r.x + 10, off_r.y + 4, ERR_FG, clip);
            }
            let b_prompt = RectI::new(x0 + cw - 126, y, 126, 24);
            self.draw_pill_btn(&b_prompt, self.tr("Copy Prompt", "Copy Prompt", "复制提示词"), BtnTone::AccentOutline, Some(IconKind::Copy));
            self.zone(b_prompt, HitCmd::CopyWorkspaceStarterPrompt);
        }
        y += 32;

        let perm_card = RectI::new(x0, y, cw, 122);
        self.draw_workspace_section_box(perm_card, clip, self.tr("QUYỀN TRUY CẬP & GEMINI WEB", "ACCESS PERMISSIONS & GEMINI WEB", "访问权限与 GEMINI WEB"));
        let py0 = y + 26;
        self.draw_clean_toggle_row(RectI::new(x0 + 6, py0, cw - 12, 30), clip, self.tr("Ghi tự do trong Project", "Auto-allow File Writes in Project", "允许自动写入项目文件"), ws.allow_workspace_write, HitCmd::ToggleWorkspaceWrite(ws.id.clone(), ws.allow_workspace_write));
        self.draw_clean_toggle_row(RectI::new(x0 + 6, py0 + 30, cw - 12, 30), clip, self.tr("Shell tự do trong Project", "Auto-allow Shell in Project", "允许自动运行终端命令"), ws.allow_workspace_shell, HitCmd::ToggleWorkspaceShell(ws.id.clone(), ws.allow_workspace_shell));
        let url_key_on = self.assistant.is_url_key_enabled();
        self.draw_clean_toggle_row(RectI::new(x0 + 6, py0 + 60, cw - 12, 30), clip, self.tr("URL Key (?key=) Gemini Web", "Gemini Web URL Key (?key=)", "Gemini Web URL 密钥 (?key=)"), url_key_on, HitCmd::ToggleUrlKey);
        y += 130;

        if y >= clip.y && y + 28 <= clip.y + clip.h {
            let rot_w = 112;
            let b_w = (cw - rot_w - 8).max(140);
            let b_copy = RectI::new(x0, y, b_w, 28);
            let b_rot = RectI::new(x0 + b_w + 8, y, rot_w, 28);
            let copy_lbl = if url_key_on {
                self.tr("Copy Gemini ?key= URL", "Copy Gemini ?key= URL", "复制 Gemini ?key= 网址")
            } else {
                self.tr("Copy MCP URL", "Copy MCP URL", "复制 MCP 网址")
            };
            self.draw_pill_btn(&b_copy, copy_lbl, BtnTone::AccentOutline, Some(IconKind::Copy));
            self.draw_pill_btn(&b_rot, self.tr("Đổi ?key=", "Rotate ?key=", "重置 ?key="), BtnTone::Secondary, None);
            self.zone(b_copy, HitCmd::CopyGeminiMcpUrl);
            self.zone(b_rot, HitCmd::RotateUrlToken);
        }
        y += 38;

        self.draw_workspace_folders_and_rules(ws, clip, x0, cw, &mut y);
        self.ws_max_scroll = ((y - start_y) - clip.h).max(0);
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll);
        self.draw_scrollbar(ScrollTarget::WorkspaceRight, RectI::new(clip.x, clip.y, rc.x + rc.w - clip.x - 4, clip.h), self.ws_scroll, self.ws_max_scroll, clip.h);
        self.draw_workspace_tool_log(footer);
    }

    pub(super) fn draw_tab_workspaces(&mut self, _content: RectI) {
        let l = self.layouts().workspaces;
        self.with_pm(|pm| {
            for card in [l.left_col, l.right_col] {
                fill_rr(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, BG_CARD);
                stroke_top_rim(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, HAIRLINE);
            }
            fill_rr_border(pm, (l.name_box.x as f32, l.name_box.y as f32, l.name_box.w as f32, l.name_box.h as f32), 7.0, BG_INSET, BORDER_INSET);
        });

        let workspaces = self.assistant.list_workspaces();
        let active_id = self.assistant.active_workspace_id();
        let selected_ws = if !self.selected_ws_id.is_empty() {
            workspaces.iter().find(|w| w.id == self.selected_ws_id).cloned()
        } else {
            None
        }
        .or_else(|| workspaces.iter().find(|w| w.id == active_id).cloned())
        .or_else(|| workspaces.first().cloned());
        let selected_id = selected_ws.as_ref().map(|w| w.id.as_str()).unwrap_or("");
        self.draw_workspaces_left_col(&l, &workspaces, selected_id, &active_id);
        self.draw_workspaces_right_col(l.right_col, selected_ws.as_ref(), &active_id);
    }
}
