use crate::platform::gfx::{fill_rr, fill_rr_border, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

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
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        self.draw_text(self.font_h2, self.tr("Projects (Workspaces)", "Projects (Workspaces)", "项目（工作区）"), l.left_col.x + sc.dp(12), l.left_col.y + sc.dp(12), p.ink_primary);
        let dis_lbl = self.tr("Tắt WS", "Disable", "停用");
        let st_w = (self.measure(self.font_badge, dis_lbl).0 + sc.dp(20)).max(sc.dp(74));
        let st_pill = RectI::new(l.left_col.x + l.left_col.w - st_w - sc.dp(10), l.left_col.y + sc.dp(10), st_w, sc.dp(24));
        if !active_id.is_empty() {
            self.draw_pill_btn(&st_pill, dis_lbl, BtnTone::StopAction, None);
            self.zone(st_pill, HitCmd::DisableWorkspace);
        } else {
            self.with_pm(|pm| fill_rr_border(pm, (st_pill.x as f32, st_pill.y as f32, st_pill.w as f32, st_pill.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
            self.draw_text_clipped(self.font_badge, self.tr("ĐÃ TẮT", "OFF", "已停用"), st_pill.x + sc.dp(13), st_pill.y + sc.dp(5), p.ink_muted, l.left_col);
        }

        if !self.edit_has_text(3) {
            self.draw_text_clipped(
                self.font_small,
                self.tr("Tên Project (tùy chọn)...", "Project Name (optional)...", "项目名称（可选）..."),
                l.name_box.x + sc.dp(10),
                l.name_box.y + sc.dp(7),
                p.ink_muted,
                l.name_box,
            );
        }
        self.zone(l.name_box, HitCmd::FocusEdit(3));
        let create_tone = if !selected_id.is_empty() && selected_id != active_id { BtnTone::AccentOutline } else { BtnTone::PrimaryCta };
        self.draw_pill_btn(&l.create_btn, self.tr("+ Tạo Project", "+ New Project", "+ 新建项目"), create_tone, Some(IconKind::FolderPlus));
        self.zone(l.create_btn, HitCmd::CreateWorkspace);

        if workspaces.is_empty() {
            self.ws_list_max_scroll = 0;
            self.ws_list_scroll = 0;
            self.draw_text_clipped(self.font_small, self.tr("Chưa có Project nào.", "No Projects yet.", "暂无项目。"), l.list_area.x + 4, l.list_area.y + 8, p.ink_muted, l.list_area);
            return;
        }
        let row_h = sc.dp(46);
        let row_step = sc.dp(50);
        let total_list_h = (workspaces.len() as i32 * row_step - sc.dp(4)).max(0);
        self.ws_list_max_scroll = (total_list_h - l.list_area.h).max(0);
        self.ws_list_scroll = self.ws_list_scroll.clamp(0, self.ws_list_max_scroll);
        let mut py = l.list_area.y - self.ws_list_scroll;
        for ws in workspaces {
            let row = RectI::new(l.list_area.x, py, l.list_area.w, row_h);
            if row.y >= l.list_area.y && row.y + row.h <= l.list_area.y + l.list_area.h {
                let is_active = ws.id == active_id;
                let is_sel = ws.id == selected_id;
                let hov = row.contains(self.hover_pt.0, self.hover_pt.1);
                self.with_pm(|pm| {
                    let bg = if is_sel { p.bg_surface0 } else if hov { p.hover_row_bg } else { p.bg_base };
                    let br = if is_sel { p.accent } else { p.border_subtle };
                    fill_rr_border(pm, (row.x as f32, row.y as f32, row.w as f32, row.h as f32), sc.dpf(RAD_CTRL), bg, br);
                    if is_active {
                        fill_rr(pm, (row.x as f32 + 2.0, row.y as f32 + sc.dpf(8.0), sc.dpf(2.5), row.h as f32 - sc.dpf(16.0)), 1.0, p.status_ok);
                    }
                });
                let pill_w = if is_active { sc.dp(34) } else { 0 };
                let nm = self.truncate(self.font_body, &ws.name, row.w - sc.dp(50) - pill_w);
                self.draw_text_clipped(self.font_body, &nm, row.x + sc.dp(12), row.y + sc.dp(6), if is_sel || is_active { p.ink_primary } else { p.ink_secondary }, row);
                if is_active {
                    let on_r = RectI::new(row.x + row.w - sc.dp(64), row.y + sc.dp(8), sc.dp(30), sc.dp(18));
                    self.with_pm(|pm| fill_rr(pm, (on_r.x as f32, on_r.y as f32, on_r.w as f32, on_r.h as f32), sc.dpf(RAD_CTRL), p.ok_soft_bg));
                    self.draw_text_clipped(self.font_badge, "ON", on_r.x + sc.dp(7), on_r.y + sc.dp(2), p.status_ok, row);
                }
                let sub = format!("{} folders · {} rules", ws.roots.len(), ws.saved_allow_rules.len());
                self.draw_text_clipped(self.font_badge, &sub, row.x + sc.dp(12), row.y + sc.dp(25), if is_active { p.status_ok } else { p.ink_muted }, row);

                let del_r = RectI::new(row.x + row.w - sc.dp(30), row.y + sc.dp(10), sc.dp(24), sc.dp(24));
                self.draw_icon_btn(&del_r, IconKind::Trash, p.ink_muted);
                self.zone(del_r, HitCmd::DeleteWorkspace(ws.id.clone()));
                self.zone(row, HitCmd::SelectWorkspace(ws.id.clone()));
            }
            py += row_step;
        }
        self.draw_scrollbar(ScrollTarget::WorkspaceList, l.list_area, self.ws_list_scroll, self.ws_list_max_scroll, l.list_area.h);
    }

    fn draw_workspace_section_box(&mut self, r: RectI, clip: RectI, title: &str, p: ThemePalette) {
        let sc = self.dpi_scale;
        let top_y = r.y;
        let bot_y = r.y + r.h;
        self.with_pm(|pm| {
            if top_y >= clip.y && top_y <= clip.y + clip.h {
                crate::platform::gfx::draw_divider_1px(pm, (r.x as f32, top_y as f32), ((r.x + r.w) as f32, top_y as f32), p.border_subtle);
            }
            if bot_y >= clip.y && bot_y <= clip.y + clip.h {
                crate::platform::gfx::draw_divider_1px(pm, (r.x as f32, bot_y as f32), ((r.x + r.w) as f32, bot_y as f32), p.border_subtle);
            }
        });
        if r.y >= clip.y && r.y + sc.dp(22) <= clip.y + clip.h {
            self.draw_text_clipped(self.font_badge, title, r.x + sc.dp(2), r.y + sc.dp(8), p.ink_muted, clip);
        }
    }

    fn draw_workspace_folders_and_rules(
        &mut self,
        ws: &crate::core::assistant::WorkspaceProject,
        clip: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        if *y >= clip.y && *y + sc.dp(26) <= clip.y + clip.h {
            let root_hdr = match self.lang_code() {
                "en" => format!("Root Folders ({})", ws.roots.len()),
                "zh" => format!("根目录 ({})", ws.roots.len()),
                _ => format!("Thư mục gốc ({})", ws.roots.len()),
            };
            self.draw_text_clipped(self.font_h2, &root_hdr, x0, *y + sc.dp(4), p.ink_primary, clip);
            let add_lbl = self.tr("Thêm Folder", "Add Folder", "添加目录");
            let add_w = (self.measure(self.font_small, add_lbl).0 + sc.dp(36)).max(sc.dp(132));
            let b_add = RectI::new(x0 + cw - add_w, *y, add_w, sc.dp(26));
            self.draw_pill_btn(&b_add, add_lbl, BtnTone::SoftActive, Some(IconKind::FolderPlus));
            self.zone(b_add, HitCmd::AddWorkspaceRoot(ws.id.clone()));
        }
        *y += sc.dp(34);

        if ws.roots.is_empty() {
            if *y >= clip.y && *y + sc.dp(22) <= clip.y + clip.h {
                self.draw_text_clipped(self.font_small, self.tr("Chưa có thư mục nào.", "No folders added yet.", "暂无目录。"), x0 + sc.dp(8), *y + sc.dp(2), p.ink_muted, clip);
            }
            *y += sc.dp(26);
        } else {
            let open_lbl = self.tr("Mở", "Open", "打开");
            let open_w = (self.measure(self.font_small, open_lbl).0 + sc.dp(18)).max(sc.dp(44));
            let del_w = sc.dp(26);
            let btn_h = sc.dp(22);
            let row_h = sc.dp(28);
            for root in &ws.roots {
                if *y >= clip.y && *y + row_h <= clip.y + clip.h {
                    let row_r = RectI::new(x0, *y, cw, row_h);
                    self.with_pm(|pm| fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
                    let del_r = RectI::new(x0 + cw - del_w - sc.dp(4), *y + sc.dp(3), del_w, btn_h);
                    let open_r = RectI::new(del_r.x - open_w - sc.dp(4), *y + sc.dp(3), open_w, btn_h);
                    let tr = self.truncate(self.font_small, root, (cw - open_w - del_w - sc.dp(24)).max(sc.dp(80)));
                    self.draw_text_clipped(self.font_small, &tr, x0 + sc.dp(10), *y + sc.dp(6), p.ink_secondary, clip);
                    self.draw_pill_btn(&open_r, open_lbl, BtnTone::Secondary, None);
                    self.zone(open_r, HitCmd::OpenWorkspaceFolder(root.to_string()));
                    self.draw_icon_btn(&del_r, IconKind::Trash, p.ink_muted);
                    self.zone(del_r, HitCmd::RemoveWorkspaceRoot(ws.id.clone(), root.to_string()));
                }
                *y += sc.dp(32);
            }
        }
        *y += sc.dp(10);

        if *y >= clip.y && *y + sc.dp(24) <= clip.y + clip.h {
            let rule_hdr = match self.lang_code() {
                "zh" => format!("永久允许规则 ({})", ws.saved_allow_rules.len()),
                _ => format!("Saved Allow Rules ({})", ws.saved_allow_rules.len()),
            };
            self.draw_text_clipped(self.font_h2, &rule_hdr, x0, *y + sc.dp(2), p.ink_primary, clip);
            let mut rx = x0 + cw;
            if !ws.saved_allow_rules.is_empty() {
                let clr_lbl = self.tr("Xóa hết", "Clear All", "清空");
                let clr_w = (self.measure(self.font_small, clr_lbl).0 + sc.dp(16)).max(sc.dp(68));
                let b_clr = RectI::new(rx - clr_w, *y, clr_w, sc.dp(22));
                self.draw_pill_btn(&b_clr, clr_lbl, BtnTone::Secondary, None);
                self.zone(b_clr, HitCmd::ClearSavedAllowRules(ws.id.clone()));
                rx = b_clr.x - sc.dp(6);
            }
            let r_lbl = self.tr("+ Đọc Roots", "+ Read Roots", "+ 读取根目录");
            let r_w = (self.measure(self.font_badge, r_lbl).0 + sc.dp(16)).max(sc.dp(82));
            let b_rd = RectI::new(rx - r_w, *y, r_w, sc.dp(22));
            self.draw_pill_btn(&b_rd, r_lbl, BtnTone::SoftActive, None);
            self.zone(b_rd, HitCmd::AddQuickWorkspaceRule(ws.id.clone(), "read_roots"));
            rx = b_rd.x - sc.dp(6);
            let g_lbl = "+ Git Inspect";
            let g_w = (self.measure(self.font_badge, g_lbl).0 + sc.dp(16)).max(sc.dp(86));
            let b_git = RectI::new(rx - g_w, *y, g_w, sc.dp(22));
            self.draw_pill_btn(&b_git, g_lbl, BtnTone::SoftActive, None);
            self.zone(b_git, HitCmd::AddQuickWorkspaceRule(ws.id.clone(), "git"));
        }
        *y += sc.dp(28);

        if ws.saved_allow_rules.is_empty() {
            if *y >= clip.y && *y + sc.dp(20) <= clip.y + clip.h {
                self.draw_text_clipped(
                    self.font_small,
                    self.tr(
                        "Chưa có rule nào (bấm Lưu Allow (S) trên thẻ duyệt MCP).",
                        "No saved rules yet (click Save Allow (S) on MCP approval card).",
                        "暂无规则（可在 MCP 确认卡上点击“永久允许 (S)”）。",
                    ),
                    x0 + sc.dp(8),
                    *y,
                    p.ink_muted,
                    clip,
                );
            }
            *y += sc.dp(24);
            return;
        }
        for rule in &ws.saved_allow_rules {
            if *y >= clip.y && *y + sc.dp(26) <= clip.y + clip.h {
                let row_r = RectI::new(x0, *y, cw, sc.dp(26));
                self.with_pm(|pm| fill_rr(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base));
                let line = format!("{} · {}", rule.tool, rule.target);
                let tr = self.truncate(self.font_small, &line, (cw - sc.dp(44)).max(sc.dp(80)));
                self.draw_text_clipped(self.font_small, &tr, x0 + sc.dp(10), *y + sc.dp(5), p.ink_secondary, clip);
                let del_r = RectI::new(x0 + cw - sc.dp(30), *y + sc.dp(2), sc.dp(26), sc.dp(22));
                self.draw_icon_btn(&del_r, IconKind::Trash, p.ink_muted);
                self.zone(del_r, HitCmd::RemoveSavedAllowRule(ws.id.clone(), rule.id.clone()));
            }
            *y += sc.dp(30);
        }
    }

    fn draw_workspace_tool_log(&mut self, footer: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            crate::platform::gfx::draw_divider_1px(
                pm,
                (footer.x as f32, footer.y as f32),
                ((footer.x + footer.w) as f32, footer.y as f32),
                p.border_subtle,
            );
        });
        let fx = footer.x;
        let fw = footer.w.max(sc.dp(80));
        self.draw_text_clipped(self.font_badge, "WORKSPACES TOOL LOG", fx, footer.y + sc.dp(8), p.ink_muted, footer);
        let tool_logs = self.mcp.tool_logs();
        let line_step = sc.dp(17);
        if !tool_logs.is_empty() {
            let mut ly = footer.y + sc.dp(25);
            for entry in tool_logs.iter().rev().take(4) {
                let line = format!("[{}] {} · {} -> {}", entry.ts, entry.tool, entry.target, entry.verdict);
                let tr = self.truncate(self.font_small, &line, fw);
                self.draw_text_clipped(self.font_small, &tr, fx, ly, p.ink_secondary, footer);
                ly += line_step;
            }
            return;
        }
        let logs = self.mcp.access_logs();
        if logs.is_empty() {
            self.draw_text_clipped(self.font_small, self.tr("Chưa có lượt gọi tool MCP nào.", "No MCP tool calls logged yet.", "暂无 MCP 工具调用记录。"), fx, footer.y + sc.dp(26), p.ink_muted, footer);
            return;
        }
        let mut ly = footer.y + sc.dp(25);
        for line in logs.iter().rev().take(4) {
            let tr = self.truncate(self.font_small, line, fw);
            self.draw_text_clipped(self.font_small, &tr, fx, ly, p.ink_secondary, footer);
            ly += line_step;
        }
    }

    fn workspace_mcp_status(&self, p: ThemePalette) -> (&'static str, [u8; 4], [u8; 4]) {
        if !self.mcp.is_running() {
            return ("MCP: OFF", p.bg_base, p.ink_muted);
        }
        let mcp_st = self.mcp.status_json();
        let tun_state = mcp_st.get("tunnel").and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        match tun_state {
            "running" => ("MCP: ON · Tunnel: ON", p.ok_soft_bg, p.status_ok),
            "reconnecting" => ("MCP: ON · Tunnel: Reconnecting", p.warn_soft_bg, p.status_warn),
            "starting" => ("MCP: ON · Tunnel: Starting", p.accent_soft_bg, p.accent_soft_fg),
            _ => ("MCP: ON · Local", p.accent_soft_bg, p.accent_soft_fg),
        }
    }

    fn draw_workspaces_right_col(
        &mut self,
        rc: RectI,
        selected_ws: Option<&crate::core::assistant::WorkspaceProject>,
        active_id: &str,
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        let pad_x = sc.dp(16);
        let x0 = rc.x + pad_x;
        let cw = (rc.w - pad_x * 2).max(sc.dp(200));
        let footer_h = sc.dp(96);
        let footer = RectI::new(x0, rc.y + rc.h - footer_h - sc.dp(12), cw, footer_h);
        let clip = RectI::new(x0, rc.y + sc.dp(12), cw, (rc.h - footer_h - sc.dp(30)).max(sc.dp(120)));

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
                clip.y + sc.dp(8),
                p.ink_muted,
                clip,
            );
            self.draw_workspace_tool_log(footer, p);
            return;
        };
        let is_active = ws.id == active_id;
        let (status_lbl, status_bg, status_fg) = self.workspace_mcp_status(p);
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll.max(0));
        let mut y = clip.y - self.ws_scroll;
        let start_y = y;

        if y >= clip.y && y + sc.dp(28) <= clip.y + clip.h {
            let dis_proj_lbl = self.tr("Tắt Project", "Disable Project", "停用项目");
            let act_lbl = self.tr("Kích hoạt", "Activate", "启用");
            let st_active_lbl = self.tr("Đang bật", "Active", "已启用");
            let toggle_btn_w = if is_active {
                (self.measure(self.font_small, dis_proj_lbl).0 + sc.dp(22)).max(sc.dp(106))
            } else {
                (self.measure(self.font_small, act_lbl).0 + sc.dp(24)).max(sc.dp(108))
            };
            let badge_w = if is_active {
                (self.measure(self.font_badge, st_active_lbl).0 + sc.dp(28)).max(sc.dp(88))
            } else {
                0
            };
            let act_r = RectI::new(x0 + cw - toggle_btn_w, y, toggle_btn_w, sc.dp(28));
            let is_renaming = self.ws_renaming_id.as_deref() == Some(ws.id.as_str());
            if is_renaming {
                let save_w = sc.dp(52);
                let cancel_w = sc.dp(52);
                let box_w = (act_r.x - badge_w - x0 - save_w - cancel_w - sc.dp(26)).max(sc.dp(90));
                let inp_r = RectI::new(x0, y, box_w, sc.dp(28));
                self.with_pm(|pm| {
                    fill_rr_border(pm, (inp_r.x as f32, inp_r.y as f32, inp_r.w as f32, inp_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.accent);
                });
                let disp = format!("{}|", self.ws_rename_buf);
                self.draw_text_clipped(self.font_body, &disp, inp_r.x + sc.dp(8), inp_r.y + sc.dp(6), p.ink_primary, inp_r);
                let save_r = RectI::new(inp_r.x + inp_r.w + sc.dp(6), y, save_w, sc.dp(28));
                let cancel_r = RectI::new(save_r.x + save_r.w + sc.dp(4), y, cancel_w, sc.dp(28));
                self.draw_pill_btn(&save_r, self.tr("Lưu", "Save", "保存"), BtnTone::PrimaryCta, None);
                self.draw_pill_btn(&cancel_r, self.tr("Hủy", "Cancel", "取消"), BtnTone::Secondary, None);
                self.zone(save_r, HitCmd::CommitRenameWorkspace);
                self.zone(cancel_r, HitCmd::CancelRenameWorkspace);
            } else {
                let ren_lbl = self.tr("Đổi tên", "Rename", "重命名");
                let ren_w = (self.measure(self.font_badge, ren_lbl).0 + sc.dp(16)).max(sc.dp(56));
                let max_name_w = (cw - toggle_btn_w - badge_w - ren_w - sc.dp(26)).max(80);
                let nm = self.truncate(self.font_h1, &ws.name, max_name_w);
                let (nw, _) = self.measure(self.font_h1, &nm);
                self.draw_text_clipped(self.font_h1, &nm, x0, y + sc.dp(2), p.ink_primary, clip);
                let name_hit = RectI::new(x0, y, nw.max(sc.dp(40)), sc.dp(26));
                self.zone(name_hit, HitCmd::StartRenameWorkspace(ws.id.clone()));
                let ren_r = RectI::new(x0 + nw + sc.dp(8), y + sc.dp(3), ren_w, sc.dp(22));
                self.draw_pill_btn(&ren_r, ren_lbl, BtnTone::Secondary, None);
                self.zone(ren_r, HitCmd::StartRenameWorkspace(ws.id.clone()));
            }
            if is_active {
                let st_r = RectI::new(act_r.x - badge_w - sc.dp(8), y + sc.dp(3), badge_w, sc.dp(22));
                self.with_pm(|pm| {
                    fill_rr_border(pm, (st_r.x as f32, st_r.y as f32, st_r.w as f32, st_r.h as f32), sc.dpf(RAD_CTRL), p.ok_soft_bg, p.status_ok_border);
                    crate::platform::gfx::fill_circle(pm, st_r.x as f32 + sc.dpf(10.0), st_r.y as f32 + st_r.h as f32 * 0.5, sc.dpf(3.0), p.status_ok);
                });
                self.draw_text_clipped(self.font_badge, st_active_lbl, st_r.x + sc.dp(18), st_r.y + sc.dp(4), p.status_ok, clip);
                self.draw_pill_btn(&act_r, dis_proj_lbl, BtnTone::StopAction, None);
                self.zone(act_r, HitCmd::DisableWorkspace);
            } else {
                self.draw_pill_btn(&act_r, act_lbl, BtnTone::PrimaryCta, None);
                self.zone(act_r, HitCmd::ActivateWorkspace(ws.id.clone()));
            }
        }
        y += sc.dp(34);

        if y >= clip.y && y + sc.dp(28) <= clip.y + clip.h {
            let prompt_lbl = self.tr("Copy Prompt", "Copy Prompt", "复制提示词");
            let prompt_w = (self.measure(self.font_small, prompt_lbl).0 + sc.dp(34)).max(sc.dp(132));
            let (sw, _) = self.measure(self.font_badge, status_lbl);
            let badge_w = (sw + sc.dp(18)).min(cw - prompt_w - sc.dp(16));
            let st_r = RectI::new(x0, y + sc.dp(2), badge_w, sc.dp(22));
            self.with_pm(|pm| fill_rr(pm, (st_r.x as f32, st_r.y as f32, st_r.w as f32, st_r.h as f32), sc.dpf(RAD_CTRL), status_bg));
            self.draw_text_clipped(self.font_badge, status_lbl, st_r.x + sc.dp(9), st_r.y + sc.dp(4), status_fg, clip);
            if active_id.is_empty() {
                let off_lbl = self.tr("Workspace: TẮT", "Workspace: OFF", "工作区: 已停用");
                let off_w = (self.measure(self.font_badge, off_lbl).0 + sc.dp(20)).max(sc.dp(116));
                let off_r = RectI::new(st_r.x + st_r.w + sc.dp(8), y + sc.dp(2), off_w, sc.dp(22));
                self.with_pm(|pm| fill_rr(pm, (off_r.x as f32, off_r.y as f32, off_r.w as f32, off_r.h as f32), sc.dpf(RAD_CTRL), p.err_bg));
                self.draw_text_clipped(self.font_badge, off_lbl, off_r.x + sc.dp(10), off_r.y + sc.dp(4), p.err_fg, clip);
            }
            let b_prompt = RectI::new(x0 + cw - prompt_w, y, prompt_w, sc.dp(26));
            self.draw_pill_btn(&b_prompt, prompt_lbl, BtnTone::AccentOutline, Some(IconKind::Copy));
            self.zone(b_prompt, HitCmd::CopyWorkspaceStarterPrompt);
        }
        y += sc.dp(34);

        let perm_row_h = sc.dp(40);
        let perm_h = sc.dp(30) + perm_row_h * 2;
        let perm_card = RectI::new(x0, y, cw, perm_h);
        self.draw_workspace_section_box(perm_card, clip, self.tr("QUYỀN TRUY CẬP", "ACCESS PERMISSIONS", "访问权限"), p);
        let py0 = y + sc.dp(26);
        self.draw_clean_toggle_row(RectI::new(x0 + sc.dp(6), py0, cw - sc.dp(12), sc.dp(24)), clip, self.tr("Ghi tự do trong Project", "Auto-allow File Writes in Project", "允许自动写入项目文件"), ws.allow_workspace_write, HitCmd::ToggleWorkspaceWrite(ws.id.clone(), ws.allow_workspace_write));
        if py0 + sc.dp(22) >= clip.y && py0 + sc.dp(36) <= clip.y + clip.h {
            self.draw_text_clipped(
                self.font_badge,
                self.tr("api.ws.edit / write / patch trong thư mục Project", "api.ws.edit / write / patch inside project roots", "在项目目录内免确认写入/编辑"),
                x0 + sc.dp(10),
                py0 + sc.dp(22),
                p.ink_muted,
                clip,
            );
        }
        self.draw_clean_toggle_row(RectI::new(x0 + sc.dp(6), py0 + perm_row_h, cw - sc.dp(12), sc.dp(24)), clip, self.tr("Shell tự do trong Project", "Auto-allow Shell in Project", "允许自动运行终端命令"), ws.allow_workspace_shell, HitCmd::ToggleWorkspaceShell(ws.id.clone(), ws.allow_workspace_shell));
        if py0 + perm_row_h + sc.dp(22) >= clip.y && py0 + perm_row_h + sc.dp(36) <= clip.y + clip.h {
            self.draw_text_clipped(
                self.font_badge,
                self.tr("api.ws.runCommand & api.jobs.start trong thư mục Project", "api.ws.runCommand & api.jobs.start inside project roots", "在项目目录内免确认运行命令"),
                x0 + sc.dp(10),
                py0 + perm_row_h + sc.dp(22),
                p.ink_muted,
                clip,
            );
        }
        y += perm_h + sc.dp(10);

        let ep_st = self.mcp.status_json();
        let ep_url = ep_st
            .get("tunnel")
            .and_then(|t| t.get("publicUrl"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{}/mcp", s.trim_end_matches('/')))
            .or_else(|| ep_st.get("port").and_then(|v| v.as_u64()).map(|pt| format!("http://127.0.0.1:{pt}/mcp")));
        let box_h = sc.dp(74);
        if y + box_h > clip.y && y < clip.y + clip.h {
            let pbox = RectI::new(x0, y, cw, box_h);
            self.with_pm(|pm| {
                fill_rr_border(pm, (pbox.x as f32, pbox.y as f32, pbox.w as f32, pbox.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
            });
            let b_copy_w = (cw / 2 - sc.dp(12)).max(sc.dp(100));
            let ep_txt = ep_url.as_deref().unwrap_or("http://127.0.0.1:37918/mcp");
            self.draw_text_clipped(self.font_mono, ep_txt, x0 + sc.dp(10), y + sc.dp(8), p.accent_soft_fg, pbox);
            let preview_txt = "Code Mode Only · mcp_search + mcp_execute (ES2023 JS) · api.ws / api.jobs / api.desktop";
            self.draw_text_clipped(self.font_badge, preview_txt, x0 + sc.dp(10), y + sc.dp(26), p.ink_muted, pbox);
            let b_url = RectI::new(x0 + sc.dp(8), y + sc.dp(44), b_copy_w, sc.dp(24));
            let b_prm = RectI::new(b_url.x + b_url.w + sc.dp(8), y + sc.dp(44), cw - b_copy_w - sc.dp(24), sc.dp(24));
            self.draw_pill_btn(&b_url, self.tr("Copy MCP URL", "Copy MCP URL", "复制 MCP 网址"), BtnTone::AccentOutline, Some(IconKind::Copy));
            self.draw_pill_btn(&b_prm, self.tr("Copy Starter Prompt", "Copy Starter Prompt", "复制启动提示词"), BtnTone::SoftActive, Some(IconKind::Copy));
            self.zone(b_url, HitCmd::CopyMcpUrl);
            self.zone(b_prm, HitCmd::CopyWorkspaceStarterPrompt);
        }
        y += box_h + sc.dp(12);

        self.draw_workspace_folders_and_rules(ws, clip, x0, cw, &mut y, p);
        self.ws_max_scroll = ((y - start_y) - clip.h).max(0);
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll);
        self.draw_scrollbar(ScrollTarget::WorkspaceRight, RectI::new(clip.x, clip.y, rc.x + rc.w - clip.x - 4, clip.h), self.ws_scroll, self.ws_max_scroll, clip.h);
        self.draw_workspace_tool_log(footer, p);
    }

    pub(super) fn draw_tab_workspaces(&mut self, _content: RectI) {
        let p = self.palette();
        let l = self.layouts().workspaces;
        let sc = self.dpi_scale;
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
        let surf_bg = p.bg_surface(self.mica_active());
        let right_bar = if !active_id.is_empty() && selected_id == active_id {
            p.accent
        } else {
            p.border_control
        };
        self.with_pm(|pm| {
            let rad = sc.dpf(RAD_CARD);
            for (card, bar) in [(l.left_col, p.border_control), (l.right_col, right_bar)] {
                crate::platform::gfx::draw_prts_panel(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), rad, sc, surf_bg, p.border_subtle, bar);
            }
            fill_rr_border(pm, (l.name_box.x as f32, l.name_box.y as f32, l.name_box.w as f32, l.name_box.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });

        self.draw_workspaces_left_col(&l, &workspaces, selected_id, &active_id, p);
        self.draw_workspaces_right_col(l.right_col, selected_ws.as_ref(), &active_id, p);
    }
}
