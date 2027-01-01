use crate::platform::gfx::{draw_divider_1px, fill_circle, fill_rr, fill_rr_border, RectI};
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
        let hdr = format!("{} ({})", self.tr("Projects", "Projects", "项目"), workspaces.len());
        self.draw_text(self.font_h2, &hdr, l.left_col.x + sc.dp(12), l.left_col.y + sc.dp(12), p.ink_primary);
        let dis_lbl = self.tr("Tắt WS", "Disable", "停用");
        let st_w = (self.measure(self.font_badge, dis_lbl).0 + sc.dp(20)).max(sc.dp(68));
        let st_pill = RectI::new(l.left_col.x + l.left_col.w - st_w - sc.dp(10), l.left_col.y + sc.dp(10), st_w, sc.dp(24));
        if !active_id.is_empty() {
            self.draw_pill_btn(&st_pill, dis_lbl, BtnTone::StopAction, None);
            self.zone(st_pill, HitCmd::DisableWorkspace);
        } else {
            self.with_pm(|pm| fill_rr_border(pm, (st_pill.x as f32, st_pill.y as f32, st_pill.w as f32, st_pill.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
            self.draw_text_clipped(self.font_badge, self.tr("ĐÃ TẮT", "OFF", "已停用"), st_pill.x + sc.dp(12), st_pill.y + sc.dp(5), p.ink_muted, l.left_col);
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
        let row_step = sc.dp(52);
        let total_list_h = (workspaces.len() as i32 * row_step - sc.dp(6)).max(0);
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
                    let br = if is_sel { p.border_control } else { p.border_subtle };
                    fill_rr_border(pm, (row.x as f32, row.y as f32, row.w as f32, row.h as f32), sc.dpf(RAD_CTRL), bg, br);
                });
                let now = std::time::Instant::now();
                let is_pending_del = self
                    .overlay
                    .pending_delete_ws
                    .as_ref()
                    .is_some_and(|(pid, until)| pid == &ws.id && now < *until);
                let (del_r, on_r_opt, name_max_w) = compute_ws_row_action_rects(
                    row,
                    is_active,
                    is_pending_del,
                    sc.dp(28),
                    sc.dp(52),
                    sc.dp(30),
                    sc.dp(18),
                    sc.dp(6),
                    sc.dp(10),
                );
                let nm = self.truncate(self.font_body, &ws.name, name_max_w);
                self.draw_text_clipped(self.font_body, &nm, row.x + sc.dp(10), row.y + sc.dp(6), if is_sel || is_active { p.ink_primary } else { p.ink_secondary }, row);
                if let Some(on_r) = on_r_opt {
                    self.with_pm(|pm| fill_rr(pm, (on_r.x as f32, on_r.y as f32, on_r.w as f32, on_r.h as f32), sc.dpf(RAD_CTRL), p.ok_soft_bg));
                    self.draw_text_clipped(self.font_badge, "ON", on_r.x + sc.dp(7), on_r.y + sc.dp(2), p.status_ok, row);
                }
                let sub = format!("{} folders · {} rules", ws.roots.len(), ws.saved_allow_rules.len());
                self.draw_text_clipped(self.font_badge, &sub, row.x + sc.dp(10), row.y + sc.dp(25), p.ink_muted, row);

                // P0 fix: register SelectWorkspace BEFORE del_r so reverse hit-test gives del_r priority.
                self.zone(row, HitCmd::SelectWorkspace(ws.id.clone()));
                if is_pending_del {
                    let confirm_lbl = self.tr("Xóa?", "Del?", "删?");
                    self.draw_pill_btn(&del_r, confirm_lbl, BtnTone::StopAction, None);
                } else {
                    self.draw_icon_btn(&del_r, IconKind::Trash, p.ink_muted);
                }
                self.zone(del_r, HitCmd::RequestDeleteWorkspace(ws.id.clone()));
            }
            py += row_step;
        }
        self.draw_scrollbar(ScrollTarget::WorkspaceList, l.list_area, self.ws_list_scroll, self.ws_list_max_scroll, l.list_area.h);
    }

    fn workspace_mcp_status(&self, p: ThemePalette) -> (&'static str, [u8; 4], [u8; 4]) {
        if !self.mcp.is_running() {
            return ("MCP: OFF", p.bg_surface0, p.ink_muted);
        }
        let mcp_st = self.mcp.status_json();
        let tun_state = mcp_st.get("tunnel").and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        match tun_state {
            "running" if Self::is_public_funnel_down(&mcp_st) => ("Local MCP OK · Funnel DOWN", p.danger_soft_bg, p.status_danger),
            "running" => ("MCP: ON · Tunnel", p.ok_soft_bg, p.status_ok),
            "reconnecting" => ("MCP: ON · Reconnecting", p.warn_soft_bg, p.status_warn),
            "starting" => ("MCP: ON · Starting", p.accent_soft_bg, p.accent_soft_fg),
            _ => ("MCP: ON · Local", p.accent_soft_bg, p.accent_soft_fg),
        }
    }

    fn draw_ws_perm_tile(
        &mut self,
        r: RectI,
        title: &str,
        sub: &str,
        enabled: bool,
        cmd: HitCmd,
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        let bg = if enabled { p.bg_surface0 } else { p.bg_base };
        let br = if enabled { p.border_control } else { p.border_subtle };
        self.with_pm(|pm| {
            fill_rr_border(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), bg, br);
        });
        let tog_r = RectI::new(r.x + sc.dp(8), r.y + sc.dp(6), r.w - sc.dp(16), sc.dp(24));
        self.draw_clean_toggle_row(tog_r, r, title, enabled, cmd);
        let sub_tr = self.truncate(self.font_badge, sub, (r.w - sc.dp(24)).max(60));
        self.draw_text_clipped(self.font_badge, &sub_tr, r.x + sc.dp(12), r.y + sc.dp(32), p.ink_muted, r);
    }

    fn draw_ws_subtab_bar(
        &mut self,
        ws: &crate::core::assistant::WorkspaceProject,
        x0: i32,
        y: i32,
        cw: i32,
        log_count: usize,
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        let h = sc.dp(28);
        let t0 = match self.lang_code() {
            "en" => format!("Roots ({})", ws.roots.len()),
            "zh" => format!("根目录 ({})", ws.roots.len()),
            _ => format!("Thư mục gốc ({})", ws.roots.len()),
        };
        let t1 = match self.lang_code() {
            "en" => format!("Allow Rules ({})", ws.saved_allow_rules.len()),
            "zh" => format!("允许规则 ({})", ws.saved_allow_rules.len()),
            _ => format!("Quyền Allow ({})", ws.saved_allow_rules.len()),
        };
        let t2 = match self.lang_code() {
            "en" => format!("Tool Log ({log_count})"),
            "zh" => format!("工具日志 ({log_count})"),
            _ => format!("Nhật ký Tool ({log_count})"),
        };
        let labels = [t0, t1, t2];
        let mut ws_tabs = [0i32; 3];
        let mut total_w = sc.dp(6);
        for (i, lbl) in labels.iter().enumerate() {
            ws_tabs[i] = (self.measure(self.font_small, lbl).0 + sc.dp(18)).max(sc.dp(74));
            total_w += ws_tabs[i] + sc.dp(2);
        }
        let track = RectI::new(x0, y, total_w, h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (track.x as f32, track.y as f32, track.w as f32, track.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });
        let mut sx = x0 + sc.dp(3);
        for (i, lbl) in labels.iter().enumerate() {
            let br = RectI::new(sx, y + sc.dp(3), ws_tabs[i], h - sc.dp(6));
            let active = self.ws_subtab == i as u8;
            let hov = br.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| {
                    fill_rr(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), sc.dpf(RAD_CTRL - 2.0), if active { p.bg_surface0 } else { p.hover_row_bg });
                });
            }
            let (lw, lh) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(self.font_small, lbl, br.x + (br.w - lw) / 2, br.y + (br.h - lh) / 2, if active { p.ink_primary } else { p.ink_secondary }, br);
            self.zone(br, HitCmd::SetWsSubtab(i as u8));
            sx += ws_tabs[i] + sc.dp(2);
        }

        // Context actions on the right of subtab bar
        let mut rx = x0 + cw;
        let min_x = track.x + track.w + sc.dp(8);
        match self.ws_subtab {
            0 => {
                let add_lbl = self.tr("+ Thêm Folder", "+ Add Folder", "+ 添加目录");
                let add_w = (self.measure(self.font_small, add_lbl).0 + sc.dp(20)).max(sc.dp(108));
                if rx - add_w >= min_x {
                    let b = RectI::new(rx - add_w, y + sc.dp(1), add_w, sc.dp(26));
                    self.draw_pill_btn(&b, add_lbl, BtnTone::SoftActive, None);
                    self.zone(b, HitCmd::AddWorkspaceRoot(ws.id.clone()));
                }
            }
            1 => {
                if !ws.saved_allow_rules.is_empty() {
                    let clr_lbl = self.tr("Xóa hết", "Clear All", "清空");
                    let clr_w = (self.measure(self.font_badge, clr_lbl).0 + sc.dp(16)).max(sc.dp(60));
                    if rx - clr_w >= min_x {
                        let b = RectI::new(rx - clr_w, y + sc.dp(2), clr_w, sc.dp(24));
                        self.draw_pill_btn(&b, clr_lbl, BtnTone::Secondary, None);
                        self.zone(b, HitCmd::ClearSavedAllowRules(ws.id.clone()));
                        rx = b.x - sc.dp(6);
                    }
                }
                let r_lbl = self.tr("+ Đọc Roots", "+ Read Roots", "+ 读取目录");
                let r_w = (self.measure(self.font_badge, r_lbl).0 + sc.dp(16)).max(sc.dp(80));
                if rx - r_w >= min_x {
                    let b = RectI::new(rx - r_w, y + sc.dp(2), r_w, sc.dp(24));
                    self.draw_pill_btn(&b, r_lbl, BtnTone::SoftActive, None);
                    self.zone(b, HitCmd::AddQuickWorkspaceRule(ws.id.clone(), "read_roots"));
                    rx = b.x - sc.dp(6);
                }
                let g_lbl = "+ Git Inspect";
                let g_w = (self.measure(self.font_badge, g_lbl).0 + sc.dp(16)).max(sc.dp(84));
                if rx - g_w >= min_x {
                    let b = RectI::new(rx - g_w, y + sc.dp(2), g_w, sc.dp(24));
                    self.draw_pill_btn(&b, g_lbl, BtnTone::SoftActive, None);
                    self.zone(b, HitCmd::AddQuickWorkspaceRule(ws.id.clone(), "git"));
                }
            }
            _ => {}
        }
    }

    fn draw_ws_roots_list(&mut self, ws: &crate::core::assistant::WorkspaceProject, clip: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        if ws.roots.is_empty() {
            self.ws_max_scroll = 0;
            self.ws_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có thư mục gốc nào — bấm + Thêm Folder để cấp phạm vi cho MCP.", "No root folders yet — click + Add Folder to grant MCP scope.", "暂无根目录 — 点击 + 添加目录配置 MCP 范围。"),
                clip.x + sc.dp(4),
                clip.y + sc.dp(8),
                p.ink_muted,
                clip,
            );
            return;
        }
        let row_h = sc.dp(34);
        let row_step = sc.dp(40);
        let total_h = (ws.roots.len() as i32 * row_step - sc.dp(6)).max(0);
        self.ws_max_scroll = (total_h - clip.h).max(0);
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll);
        let rpad = if self.ws_max_scroll > 0 { sc.dp(12) } else { 0 };
        let open_lbl = self.tr("Mở", "Open", "打开");
        let open_w = (self.measure(self.font_small, open_lbl).0 + sc.dp(18)).max(sc.dp(46));
        let del_w = sc.dp(26);
        let mut y = clip.y - self.ws_scroll;
        for root in &ws.roots {
            if y >= clip.y && y + row_h <= clip.y + clip.h {
                let row_r = RectI::new(clip.x, y, clip.w - rpad, row_h);
                self.with_pm(|pm| fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
                let del_r = RectI::new(row_r.x + row_r.w - del_w - sc.dp(6), y + sc.dp(5), del_w, sc.dp(24));
                let open_r = RectI::new(del_r.x - open_w - sc.dp(6), y + sc.dp(5), open_w, sc.dp(24));
                let tr = self.truncate(self.font_mono, root, (open_r.x - row_r.x - sc.dp(18)).max(sc.dp(80)));
                self.draw_text_clipped(self.font_mono, &tr, row_r.x + sc.dp(10), y + sc.dp(9), p.ink_secondary, clip);
                self.draw_pill_btn_clipped(&open_r, open_lbl, BtnTone::Secondary, None, Some(clip));
                self.zone(open_r, HitCmd::OpenWorkspaceFolder(root.to_string()));
                self.draw_icon_btn(&del_r, IconKind::Trash, p.ink_muted);
                self.zone(del_r, HitCmd::RemoveWorkspaceRoot(ws.id.clone(), root.to_string()));
            }
            y += row_step;
        }
        self.draw_scrollbar(ScrollTarget::WorkspaceRight, clip, self.ws_scroll, self.ws_max_scroll, clip.h);
    }

    fn draw_ws_rules_list(&mut self, ws: &crate::core::assistant::WorkspaceProject, clip: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        if ws.saved_allow_rules.is_empty() {
            self.ws_max_scroll = 0;
            self.ws_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chưa có rule cố định (dùng nút nhanh ở trên hoặc Lưu Allow (S) trên thẻ duyệt MCP).", "No saved rules yet (use quick buttons above or Save Allow (S) on MCP approval card).", "暂无规则（可使用上方快捷按钮或在 MCP 确认卡点击永久允许）。"),
                clip.x + sc.dp(4),
                clip.y + sc.dp(8),
                p.ink_muted,
                clip,
            );
            return;
        }
        let row_h = sc.dp(34);
        let row_step = sc.dp(40);
        let total_h = (ws.saved_allow_rules.len() as i32 * row_step - sc.dp(6)).max(0);
        self.ws_max_scroll = (total_h - clip.h).max(0);
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll);
        let rpad = if self.ws_max_scroll > 0 { sc.dp(12) } else { 0 };
        let mut y = clip.y - self.ws_scroll;
        for rule in &ws.saved_allow_rules {
            if y >= clip.y && y + row_h <= clip.y + clip.h {
                let row_r = RectI::new(clip.x, y, clip.w - rpad, row_h);
                self.with_pm(|pm| fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
                let tw = (self.measure(self.font_mono, &rule.tool).0 + sc.dp(14)).min(row_r.w / 2);
                let tool_r = RectI::new(row_r.x + sc.dp(8), y + sc.dp(7), tw, sc.dp(20));
                self.with_pm(|pm| fill_rr(pm, (tool_r.x as f32, tool_r.y as f32, tool_r.w as f32, tool_r.h as f32), sc.dpf(RAD_CTRL), p.accent_soft_bg));
                let tool_tr = self.truncate(self.font_mono, &rule.tool, tw - sc.dp(10));
                self.draw_text_clipped(self.font_mono, &tool_tr, tool_r.x + sc.dp(6), tool_r.y + sc.dp(2), p.accent_soft_fg, tool_r);

                let del_r = RectI::new(row_r.x + row_r.w - sc.dp(32), y + sc.dp(5), sc.dp(26), sc.dp(24));
                let tgt_x = tool_r.x + tool_r.w + sc.dp(8);
                let tgt_tr = self.truncate(self.font_small, &rule.target, (del_r.x - tgt_x - sc.dp(8)).max(sc.dp(60)));
                self.draw_text_clipped(self.font_small, &tgt_tr, tgt_x, y + sc.dp(9), p.ink_secondary, clip);
                self.draw_icon_btn(&del_r, IconKind::Trash, p.ink_muted);
                self.zone(del_r, HitCmd::RemoveSavedAllowRule(ws.id.clone(), rule.id.clone()));
            }
            y += row_step;
        }
        self.draw_scrollbar(ScrollTarget::WorkspaceRight, clip, self.ws_scroll, self.ws_max_scroll, clip.h);
    }

    fn draw_ws_logs_list(&mut self, clip: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        let tool_logs = self.mcp.tool_logs();
        if !tool_logs.is_empty() {
            let row_h = sc.dp(30);
            let total_h = (tool_logs.len() as i32) * row_h;
            self.ws_max_scroll = (total_h - clip.h).max(0);
            self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll);
            let rpad = if self.ws_max_scroll > 0 { sc.dp(12) } else { 0 };
            let mut y = clip.y - self.ws_scroll;
            for entry in tool_logs.iter().rev() {
                if y >= clip.y && y + row_h <= clip.y + clip.h {
                    let rw = clip.w - rpad;
                    self.with_pm(|pm| {
                        draw_divider_1px(pm, (clip.x as f32, (y + row_h) as f32), ((clip.x + rw) as f32, (y + row_h) as f32), p.border_subtle);
                    });
                    let v_up = entry.verdict.to_ascii_uppercase();
                    let (vbg, vfg) = if v_up.contains("ALLOW") || v_up.contains("OK") {
                        (p.ok_soft_bg, p.status_ok)
                    } else if v_up.contains("DENY") || v_up.contains("BLOCK") || v_up.contains("ERR") {
                        (p.err_bg, p.err_fg)
                    } else {
                        (p.warn_soft_bg, p.status_warn)
                    };
                    let vw = (self.measure(self.font_badge, &v_up).0 + sc.dp(14)).max(sc.dp(50));
                    let vr = RectI::new(clip.x + rw - vw, y + sc.dp(5), vw, sc.dp(20));
                    self.with_pm(|pm| fill_rr(pm, (vr.x as f32, vr.y as f32, vr.w as f32, vr.h as f32), sc.dpf(RAD_CTRL), vbg));
                    self.draw_text_clipped(self.font_badge, &v_up, vr.x + sc.dp(7), vr.y + sc.dp(3), vfg, vr);

                    let line = format!("[{}] {} · {}", entry.ts, entry.tool, entry.target);
                    let tr = self.truncate(self.font_mono, &line, (vr.x - clip.x - sc.dp(10)).max(sc.dp(80)));
                    self.draw_text_clipped(self.font_mono, &tr, clip.x + sc.dp(4), y + sc.dp(7), p.ink_secondary, clip);
                }
                y += row_h;
            }
            self.draw_scrollbar(ScrollTarget::WorkspaceRight, clip, self.ws_scroll, self.ws_max_scroll, clip.h);
            return;
        }
        let logs = self.mcp.access_logs();
        if logs.is_empty() {
            self.ws_max_scroll = 0;
            self.ws_scroll = 0;
            self.draw_text_clipped(self.font_small, self.tr("Chưa có lượt gọi tool MCP nào.", "No MCP tool calls logged yet.", "暂无 MCP 工具调用记录。"), clip.x + sc.dp(4), clip.y + sc.dp(8), p.ink_muted, clip);
            return;
        }
        let row_h = sc.dp(24);
        let total_h = (logs.len() as i32) * row_h;
        self.ws_max_scroll = (total_h - clip.h).max(0);
        self.ws_scroll = self.ws_scroll.clamp(0, self.ws_max_scroll);
        let rpad = if self.ws_max_scroll > 0 { sc.dp(12) } else { 0 };
        let mut y = clip.y - self.ws_scroll;
        for line in logs.iter().rev() {
            if y >= clip.y && y + row_h <= clip.y + clip.h {
                let tr = self.truncate(self.font_mono, line, (clip.w - rpad - sc.dp(8)).max(sc.dp(80)));
                self.draw_text_clipped(self.font_mono, &tr, clip.x + sc.dp(4), y + sc.dp(4), p.ink_secondary, clip);
            }
            y += row_h;
        }
        self.draw_scrollbar(ScrollTarget::WorkspaceRight, clip, self.ws_scroll, self.ws_max_scroll, clip.h);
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

        let Some(ws) = selected_ws else {
            self.ws_max_scroll = 0;
            self.ws_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr("Chọn hoặc tạo một Project ở cột trái để cấu hình quyền MCP & thư mục.", "Select or create a Project on the left to configure MCP permissions & folders.", "请在左侧选择或新建项目，以配置 MCP 权限与目录。"),
                x0,
                rc.y + sc.dp(18),
                p.ink_muted,
                rc,
            );
            return;
        };

        let is_active = ws.id == active_id;
        let mut y = rc.y + sc.dp(14);

        // 1. Hero Header
        let dis_proj_lbl = self.tr("Tắt Project", "Disable Project", "停用项目");
        let act_lbl = self.tr("Kích hoạt", "Activate", "启用");
        let st_active_lbl = self.tr("Đang kích hoạt", "Active", "已启用");
        let toggle_btn_w = if is_active {
            (self.measure(self.font_small, dis_proj_lbl).0 + sc.dp(22)).max(sc.dp(96))
        } else {
            (self.measure(self.font_small, act_lbl).0 + sc.dp(24)).max(sc.dp(96))
        };
        let badge_w = if is_active { (self.measure(self.font_badge, st_active_lbl).0 + sc.dp(26)).max(sc.dp(88)) } else { 0 };
        let act_r = RectI::new(x0 + cw - toggle_btn_w, y, toggle_btn_w, sc.dp(28));
        let is_renaming = self.ws_renaming_id.as_deref() == Some(ws.id.as_str());
        if is_renaming {
            let (save_w, cancel_w) = (sc.dp(52), sc.dp(52));
            let box_w = (act_r.x - badge_w - x0 - save_w - cancel_w - sc.dp(26)).max(sc.dp(90));
            let inp_r = RectI::new(x0, y, box_w, sc.dp(28));
            self.with_pm(|pm| fill_rr_border(pm, (inp_r.x as f32, inp_r.y as f32, inp_r.w as f32, inp_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.accent));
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
            self.draw_text_clipped(self.font_h1, &nm, x0, y + sc.dp(2), p.ink_primary, rc);
            self.zone(RectI::new(x0, y, nw.max(sc.dp(40)), sc.dp(26)), HitCmd::StartRenameWorkspace(ws.id.clone()));
            let ren_r = RectI::new(x0 + nw + sc.dp(8), y + sc.dp(3), ren_w, sc.dp(22));
            self.draw_pill_btn(&ren_r, ren_lbl, BtnTone::Secondary, None);
            self.zone(ren_r, HitCmd::StartRenameWorkspace(ws.id.clone()));
        }
        if is_active {
            let st_r = RectI::new(act_r.x - badge_w - sc.dp(8), y + sc.dp(3), badge_w, sc.dp(22));
            self.with_pm(|pm| {
                fill_rr_border(pm, (st_r.x as f32, st_r.y as f32, st_r.w as f32, st_r.h as f32), sc.dpf(RAD_CTRL), p.ok_soft_bg, p.border_subtle);
                fill_circle(pm, st_r.x as f32 + sc.dpf(10.0), st_r.y as f32 + st_r.h as f32 * 0.5, sc.dpf(3.0), p.status_ok);
            });
            self.draw_text_clipped(self.font_badge, st_active_lbl, st_r.x + sc.dp(18), st_r.y + sc.dp(4), p.status_ok, rc);
            self.draw_pill_btn(&act_r, dis_proj_lbl, BtnTone::StopAction, None);
            self.zone(act_r, HitCmd::DisableWorkspace);
        } else {
            self.draw_pill_btn(&act_r, act_lbl, BtnTone::PrimaryCta, None);
            self.zone(act_r, HitCmd::ActivateWorkspace(ws.id.clone()));
        }
        y += sc.dp(38);

        // 2. Single Quick Connect Strip (eliminates duplicate Copy Prompt button)
        let strip_h = sc.dp(38);
        let strip_r = RectI::new(x0, y, cw, strip_h);
        self.with_pm(|pm| fill_rr_border(pm, (strip_r.x as f32, strip_r.y as f32, strip_r.w as f32, strip_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
        let (status_lbl, status_bg, status_fg) = self.workspace_mcp_status(p);
        let (sw, _) = self.measure(self.font_badge, status_lbl);
        let st_pill = RectI::new(x0 + sc.dp(8), y + sc.dp(8), sw + sc.dp(16), sc.dp(22));
        self.with_pm(|pm| fill_rr(pm, (st_pill.x as f32, st_pill.y as f32, st_pill.w as f32, st_pill.h as f32), sc.dpf(RAD_CTRL), status_bg));
        self.draw_text_clipped(self.font_badge, status_lbl, st_pill.x + sc.dp(8), st_pill.y + sc.dp(4), status_fg, strip_r);

        let prm_lbl = self.tr("Copy Starter Prompt", "Copy Starter Prompt", "复制启动提示词");
        let url_lbl = self.tr("Copy URL", "Copy URL", "复制网址");
        let prm_w = (self.measure(self.font_badge, prm_lbl).0 + sc.dp(18)).max(sc.dp(118));
        let url_w = (self.measure(self.font_badge, url_lbl).0 + sc.dp(16)).max(sc.dp(68));
        let b_prm = RectI::new(x0 + cw - prm_w - sc.dp(8), y + sc.dp(7), prm_w, sc.dp(24));
        let b_url = RectI::new(b_prm.x - url_w - sc.dp(6), y + sc.dp(7), url_w, sc.dp(24));
        self.draw_pill_btn(&b_url, url_lbl, BtnTone::Secondary, None);
        self.draw_pill_btn(&b_prm, prm_lbl, BtnTone::SoftActive, None);
        self.zone(b_url, HitCmd::CopyMcpUrl);
        self.zone(b_prm, HitCmd::CopyWorkspaceStarterPrompt);

        let ep_st = self.mcp.status_json();
        let ep_url = ep_st
            .get("tunnel")
            .and_then(|t| t.get("publicUrl"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{}/mcp", s.trim_end_matches('/')))
            .or_else(|| ep_st.get("port").and_then(|v| v.as_u64()).map(|pt| format!("http://127.0.0.1:{pt}/mcp")));
        let ep_txt = ep_url.as_deref().unwrap_or("http://127.0.0.1:37918/mcp");
        let ep_x = st_pill.x + st_pill.w + sc.dp(10);
        let ep_max = (b_url.x - ep_x - sc.dp(8)).max(0);
        if ep_max >= sc.dp(60) {
            let ep_tr = self.truncate(self.font_mono, ep_txt, ep_max);
            self.draw_text_clipped(self.font_mono, &ep_tr, ep_x, y + sc.dp(11), p.ink_secondary, strip_r);
        }
        y += strip_h + sc.dp(12);

        // 3. Side-by-side 2-column Permission Tiles (neutral borders, no colored stripes)
        let perm_h = sc.dp(54);
        let p_gap = sc.dp(10);
        let tile_w = (cw - p_gap) / 2;
        self.draw_ws_perm_tile(
            RectI::new(x0, y, tile_w, perm_h),
            self.tr("Ghi file tự do trong Project", "Auto-allow File Writes", "允许自动写入文件"),
            "api.ws.edit / write / patch",
            ws.allow_workspace_write,
            HitCmd::ToggleWorkspaceWrite(ws.id.clone(), ws.allow_workspace_write),
            p,
        );
        self.draw_ws_perm_tile(
            RectI::new(x0 + tile_w + p_gap, y, cw - tile_w - p_gap, perm_h),
            self.tr("Chạy Shell tự do trong Project", "Auto-allow Shell Commands", "允许自动运行命令"),
            "api.ws.runCommand / jobs.start",
            ws.allow_workspace_shell,
            HitCmd::ToggleWorkspaceShell(ws.id.clone(), ws.allow_workspace_shell),
            p,
        );
        y += perm_h + sc.dp(14);

        // 4. Focused Sub-tabs + Scrollable Body
        let log_count = {
            let tl = self.mcp.tool_logs().len();
            if tl > 0 { tl } else { self.mcp.access_logs().len() }
        };
        self.draw_ws_subtab_bar(ws, x0, y, cw, log_count, p);
        y += sc.dp(36);

        let body_h = (rc.y + rc.h - y - sc.dp(12)).max(sc.dp(80));
        let body_clip = RectI::new(x0, y, cw, body_h);
        match self.ws_subtab {
            0 => self.draw_ws_roots_list(ws, body_clip, p),
            1 => self.draw_ws_rules_list(ws, body_clip, p),
            _ => self.draw_ws_logs_list(body_clip, p),
        }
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
        self.with_pm(|pm| {
            let rad = sc.dpf(RAD_CARD);
            for card in [l.left_col, l.right_col] {
                fill_rr_border(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), rad, surf_bg, p.border_subtle);
            }
            fill_rr_border(pm, (l.name_box.x as f32, l.name_box.y as f32, l.name_box.w as f32, l.name_box.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });

        self.draw_workspaces_left_col(&l, &workspaces, selected_id, &active_id, p);
        self.draw_workspaces_right_col(l.right_col, selected_ws.as_ref(), &active_id, p);
    }
}
#[allow(clippy::too_many_arguments)]
pub(in crate::ui::studio) fn compute_ws_row_action_rects(
    row: RectI,
    is_active: bool,
    is_pending_del: bool,
    del_icon_w: i32,
    del_confirm_w: i32,
    on_w: i32,
    on_h: i32,
    gap: i32,
    left_pad: i32,
) -> (RectI, Option<RectI>, i32) {
    let del_w = if is_pending_del { del_confirm_w } else { del_icon_w };
    let del_h = del_icon_w.min((row.h - 4).max(20));
    let del_x = row.x + row.w - del_w - gap;
    let del_y = row.y + (row.h - del_h) / 2;
    let del_r = RectI::new(del_x, del_y, del_w, del_h);
    let (on_r, right_edge) = if is_active {
        let ox = del_r.x - gap - on_w;
        let oy = row.y + (row.h - on_h) / 2;
        (Some(RectI::new(ox, oy, on_w, on_h)), ox)
    } else {
        (None, del_r.x)
    };
    let name_max_w = (right_edge - (row.x + left_pad) - gap).max(32);
    (del_r, on_r, name_max_w)
}

#[cfg(test)]
mod tests {
    use super::compute_ws_row_action_rects;
    use crate::platform::gfx::RectI;

    #[test]
    fn active_on_badge_never_overlaps_delete_confirm_button() {
        let row = RectI::new(20, 100, 240, 44);
        let (del_norm, on_norm, _) = compute_ws_row_action_rects(row, true, false, 28, 52, 30, 18, 6, 10);
        let on_norm = on_norm.expect("active workspace has ON badge");
        assert!(on_norm.x + on_norm.w <= del_norm.x);
        assert!(del_norm.w >= 26 && del_norm.h >= 26);

        let (del_conf, on_conf, name_w) = compute_ws_row_action_rects(row, true, true, 28, 52, 30, 18, 6, 10);
        let on_conf = on_conf.expect("active workspace keeps ON badge shifted left");
        assert_eq!(del_conf.w, 52);
        assert!(on_conf.x + on_conf.w + 6 <= del_conf.x);
        assert!(name_w >= 32);
    }
}

