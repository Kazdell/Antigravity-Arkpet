use crate::core::desktop_control::SessionState;
use crate::platform::gfx::{
    draw_divider_1px, fill_circle, fill_rr_border, RectI,
};
use crate::ui::theme::{ThemePalette, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_mcp_desktop_ctl_card(&mut self, card: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let mut y = card.y + sc.dp(12);

        let title_raw = self.tr("Điều khiển Desktop", "Desktop Control", "桌面控制");
        if let Some(st) = self.desktop_ctl.as_ref().map(|c| c.status()) {
            let (st_lbl, st_col) = match st.state {
                SessionState::Ready => (self.tr("Sẵn sàng", "Ready", "就绪"), p.ink_secondary),
                SessionState::Running => (self.tr("Đang chạy", "Running", "运行中"), p.status_ok),
                SessionState::Reviewing => (self.tr("Chờ duyệt", "Reviewing", "待确认"), p.status_warn),
                SessionState::Paused => (self.tr("Tạm dừng", "Paused", "已暂停"), p.status_warn),
                SessionState::Stopped => (self.tr("Đã dừng", "Stopped", "已停止"), p.err_fg),
            };
            let mut right_x = card.x + card.w - sc.dp(14);
            let bh = sc.dp(22);
            if matches!(st.state, SessionState::Running | SessionState::Reviewing | SessionState::Paused) {
                let sw = sc.dp(50);
                let stop_r = RectI::new(right_x - sw, y - 1, sw, bh);
                self.draw_pill_btn_clipped(&stop_r, self.tr("Dừng", "Stop", "停止"), BtnTone::Secondary, None, Some(card));
                if stop_r.y >= card.y && stop_r.y + stop_r.h <= card.y + card.h {
                    self.zone(stop_r, HitCmd::StopDesktopControl);
                }
                right_x = stop_r.x - sc.dp(6);
            }
            if st.state == SessionState::Running {
                let pw = sc.dp(68);
                let pause_r = RectI::new(right_x - pw, y - 1, pw, bh);
                self.draw_pill_btn_clipped(&pause_r, self.tr("Tạm dừng", "Pause", "暂停"), BtnTone::Secondary, None, Some(card));
                if pause_r.y >= card.y && pause_r.y + pause_r.h <= card.y + card.h {
                    self.zone(pause_r, HitCmd::PauseDesktopControl);
                }
                right_x = pause_r.x - sc.dp(8);
            } else if matches!(st.state, SessionState::Paused | SessionState::Stopped) {
                let rw = sc.dp(68);
                let res_lbl = if st.state == SessionState::Stopped {
                    self.tr("Đặt lại", "Reset", "重置")
                } else {
                    self.tr("Tiếp tục", "Resume", "继续")
                };
                let res_r = RectI::new(right_x - rw, y - 1, rw, bh);
                self.draw_pill_btn_clipped(&res_r, res_lbl, BtnTone::SoftActive, None, Some(card));
                if res_r.y >= card.y && res_r.y + res_r.h <= card.y + card.h {
                    self.zone(res_r, HitCmd::ResumeDesktopControl);
                }
                right_x = res_r.x - sc.dp(8);
            }
            let (bw, _) = self.measure(self.font_badge, st_lbl);
            let dot_left = right_x - bw - sc.dp(14);
            let title_max = (dot_left - x0 - sc.dp(6)).max(sc.dp(56));
            let title_tr = self.truncate(self.font_h2, title_raw, title_max);
            self.draw_text_clipped(self.font_h2, &title_tr, x0, y, p.ink_primary, card);
            self.with_pm(|pm| fill_circle(pm, (right_x - bw - sc.dp(10)) as f32, y as f32 + sc.dpf(8.0), sc.dpf(3.5), st_col));
            self.draw_text_clipped(self.font_badge, st_lbl, right_x - bw, y + sc.dp(2), st_col, card);
            y += sc.dp(23);

            let rem_pill = if st.remote_enabled {
                self.tr("Remote: BẬT", "Remote: ON", "远程: 开")
            } else {
                self.tr("Remote: TẮT", "Remote: OFF", "远程: 关")
            };
            let act_pill = match self.lang_code() {
                "en" => format!("{} actions", st.actions_done),
                "zh" => format!("{} 指令", st.actions_done),
                _ => format!("{} lệnh", st.actions_done),
            };
            let ph = sc.dp(20);
            let py = y - sc.dp(2);
            let ov_w = sc.dp(84);
            let ov_r = RectI::new(card.x + card.w - sc.dp(14) - ov_w, py, ov_w, ph);
            let p1_w = (self.measure(self.font_badge, rem_pill).0 + sc.dp(14)).min((ov_r.x - x0 - sc.dp(6)).max(sc.dp(54)));
            let p1_r = RectI::new(x0, py, p1_w, ph);
            let p2_x = x0 + p1_w + sc.dp(6);
            let p2_avail = ov_r.x - sc.dp(6) - p2_x;
            let p2_w = (self.measure(self.font_badge, &act_pill).0 + sc.dp(14)).min(p2_avail.max(0));
            let show_p2 = p2_w >= sc.dp(42);
            let p2_r = RectI::new(p2_x, py, p2_w, ph);
            self.with_pm(|pm| {
                let (bg1, br1) = if st.remote_enabled { (p.ok_soft_bg, p.border_subtle) } else { (p.bg_base, p.border_subtle) };
                fill_rr_border(pm, (p1_r.x as f32, p1_r.y as f32, p1_r.w as f32, p1_r.h as f32), sc.dpf(RAD_CTRL), bg1, br1);
                if show_p2 {
                    fill_rr_border(pm, (p2_r.x as f32, p2_r.y as f32, p2_r.w as f32, p2_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
                }
            });
            self.draw_text_clipped(self.font_badge, rem_pill, p1_r.x + sc.dp(7), py + sc.dp(3), if st.remote_enabled { p.status_ok } else { p.ink_muted }, p1_r);
            if show_p2 {
                self.draw_text_clipped(self.font_badge, &act_pill, p2_r.x + sc.dp(7), py + sc.dp(3), p.ink_secondary, p2_r);
            }
            self.draw_pill_btn_clipped(&ov_r, self.tr("Thử Overlay", "Test Overlay", "测试叠加层"), BtnTone::Secondary, None, Some(card));
            if ov_r.y >= card.y && ov_r.y + ov_r.h <= card.y + card.h {
                self.zone(ov_r, HitCmd::TestPrtsOverlay);
            }
            y += sc.dp(22);
        } else {
            self.draw_text_clipped(self.font_h2, title_raw, x0, y, p.ink_primary, card);
            y += sc.dp(43);
        }

        self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), p.border_subtle));
        y += sc.dp(6);

        let expanded = self.settings.desktop_control_enabled || self.desktop_session_active();
        let toggle_h = if expanded { sc.dp(30) } else { sc.dp(28) };
        let main_lbl = self.tr(
            "Cho phép AI điều khiển màn hình (Desktop Control)",
            "Allow AI screen control (Desktop Control)",
            "允许 AI 控制屏幕 (Desktop Control)",
        );
        if y + toggle_h <= card.y + card.h - sc.dp(4) {
            self.draw_clean_toggle_row(
                RectI::new(card.x + sc.dp(6), y, card.w - sc.dp(12), toggle_h),
                card,
                main_lbl,
                self.settings.desktop_control_enabled,
                HitCmd::ToggleSetting("desktopControlEnabled"),
            );
        }
        y += toggle_h;
        if expanded {
            for (key, lbl, val) in [
                ("captureExcludePet", self.tr("Ẩn Pet/HUD khỏi ảnh chụp AI", "Hide Pet/HUD from AI screenshots", "在 AI 截图中隐藏宠物/HUD"), self.settings.capture_exclude_pet),
                ("geminiAutoPaste", self.tr("Tự dán prompt vào Gemini (Ctrl+V)", "Auto-paste prompt into Gemini (Ctrl+V)", "自动将提示词粘贴到 Gemini (Ctrl+V)"), self.settings.gemini_auto_paste),
                ("geminiAutoSubmit", self.tr("Tự nhấn Enter khi gửi sang Gemini", "Auto-press Enter when sending to Gemini", "发送到 Gemini 时自动按 Enter"), self.settings.gemini_auto_submit),
            ] {
                if y + toggle_h <= card.y + card.h - sc.dp(4) {
                    self.draw_clean_toggle_row(
                        RectI::new(card.x + sc.dp(6), y, card.w - sc.dp(12), toggle_h),
                        card,
                        lbl,
                        val,
                        HitCmd::ToggleSetting(key),
                    );
                }
                y += toggle_h;
            }
        }
    }

}

#[allow(dead_code)]
fn format_mcp_log_line(ts: &str, tool: &str, target: &str) -> String {
    if target.trim().is_empty() {
        format!("[{ts}] {tool}")
    } else {
        format!("[{ts}] {tool} · {target}")
    }
}

#[allow(dead_code)]
fn format_mcp_log_line_with_metrics(
    ts: &str,
    tool: &str,
    target: &str,
    duration_ms: u64,
    api_calls: u32,
    truncated_bytes: usize,
) -> String {
    let mut base = format_mcp_log_line(ts, tool, target);
    let mut parts = Vec::new();
    if duration_ms > 0 {
        parts.push(format!("{duration_ms}ms"));
    }
    if api_calls > 0 {
        parts.push(format!("{api_calls} api"));
    }
    if truncated_bytes > 0 {
        parts.push(format!("-{truncated_bytes}B"));
    }
    if !parts.is_empty() {
        base.push_str(" · ");
        base.push_str(&parts.join(" · "));
    }
    base
}

impl StudioWindow {
    /// U3.4: Sub-tab 2 — Tools list with interactive permission controls & quick policy presets.
    pub(super) fn draw_mcp_tools_subtab(&mut self, area: RectI, p: ThemePalette) {
        use super::super::widgets::BadgeTone;
        use super::super::StudioTab;
        use super::McpSetupCmd;

        let sc = self.dpi_scale;
        let mut y = area.y + sc.dp(2);

        let active_ws = self.assistant.active_workspace();
        let hdr = self.tr("Công cụ Code Mode & phân quyền", "Code Mode Tools & Permissions", "Code Mode 工具与权限");
        self.draw_text_clipped(self.font_h2, hdr, area.x, y + sc.dp(2), p.ink_primary, area);
        let ws_badge = match &active_ws {
            Some(ws) => format!("WS: {}", ws.name),
            None => self.tr("Chưa bật Workspace", "No active Workspace", "未启用工作区").to_string(),
        };
        let (wbw, _) = self.measure(self.font_badge, &ws_badge);
        let w_max = (wbw + sc.dp(12)).min((area.w / 3).max(sc.dp(88)));
        let ws_tr = self.truncate(self.font_badge, &ws_badge, w_max);
        let (wtw, _) = self.measure(self.font_badge, &ws_tr);
        self.draw_text_clipped(
            self.font_badge,
            &ws_tr,
            area.x + area.w - wtw,
            y + sc.dp(4),
            if active_ws.is_some() { p.accent } else { p.ink_muted },
            area,
        );
        y += sc.dp(24);

        // Quick policy preset bar (Read-only | Workspace Safe | Full Dev)
        let cur_preset: Option<u8> = active_ws.as_ref().and_then(|ws| {
            match (ws.allow_workspace_write, ws.allow_workspace_shell, self.settings.desktop_control_enabled) {
                (false, false, false) => Some(0),
                (true, false, false) => Some(1),
                (true, true, true) => Some(2),
                _ => None,
            }
        });
        let pgap = sc.dp(6);
        let pw = (area.w - pgap * 2) / 3;
        let ph = sc.dp(24);
        let presets = [
            (0u8, self.tr("Read-only", "Read-only", "只读模式")),
            (1u8, self.tr("Workspace Safe", "Workspace Safe", "工作区安全")),
            (2u8, self.tr("Full Dev", "Full Dev", "完整开发")),
        ];
        for (i, (pid, lbl)) in presets.iter().enumerate() {
            let pr = RectI::new(area.x + i as i32 * (pw + pgap), y, pw, ph);
            let tone = if cur_preset == Some(*pid) { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn_clipped(&pr, lbl, tone, None, Some(area));
            self.zone(pr, HitCmd::McpSetup(McpSetupCmd::ApplyPolicyPreset(*pid)));
        }
        y += ph + sc.dp(8);

        let catalog: [(&str, &str, &[&str]); 8] = [
            ("mcp_search", "Tra cứu nhanh tài liệu & hàm SDK khả dụng theo namespace", &["discovery", "read"]),
            ("mcp_execute", "Chạy script JS ES2023 sandbox với api.ws / api.jobs / api.desktop", &["sandbox", "js", "pipeline"]),
            ("api.ws.read", "Đọc nội dung file trong Workspace đã cấp phép", &["workspace", "fs"]),
            ("api.ws.search", "Tìm kiếm toàn văn trong Workspace", &["workspace", "search"]),
            ("api.ws.edit", "Sửa đổi trực tiếp file trong Workspace", &["workspace", "mutating"]),
            ("api.ws.runCommand", "Chạy lệnh CLI / Cargo / PowerShell trong Workspace", &["shell", "mutating"]),
            ("api.jobs.start", "Khởi chạy tác vụ nền dài hơi và theo dõi tiến độ", &["jobs", "async"]),
            ("api.desktop.sysHealth", "Đọc chỉ số sức khỏe RAM / hệ thống chỉ-đọc", &["system", "read"]),
        ];

        let next_approval = match self.settings.pet_approval_mode.to_ascii_lowercase().as_str() {
            "auto" => "risky",
            "risky" => "all",
            "all" => "off",
            _ => "auto",
        };
        let approval_lbl = match self.settings.pet_approval_mode.to_ascii_lowercase().as_str() {
            "risky" => self.tr("Duyệt: Risky", "Approve: Risky", "审批: 高风险"),
            "all" => self.tr("Duyệt: All", "Approve: All", "审批: 全部"),
            "off" => self.tr("Duyệt: Off", "Approve: Off", "审批: 关闭"),
            _ => self.tr("Duyệt: Auto", "Approve: Auto", "审批: 自动"),
        };

        let row_h = sc.dp(36);
        let row_gap = sc.dp(4);
        for (name, desc, tags) in catalog {
            if y + row_h > area.y + area.h - sc.dp(2) {
                break;
            }
            let rr = RectI::new(area.x, y, area.w, row_h);
            self.with_pm(|pm| {
                fill_rr_border(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
            });
            let canon = name.strip_prefix("api.").unwrap_or(name);
            let is_read = name == "mcp_search" || crate::bridges::mcp_server::is_read_only_tool(canon);
            let right_reserve = if is_read {
                let perm_lbl = self.tr("Read-only · Tự duyệt", "Read-only · Auto", "只读 · 自动");
                let chip_w = self.measure(self.font_badge, perm_lbl).0 + sc.dp(28);
                self.draw_status_badge(rr.x + rr.w - chip_w - sc.dp(8), rr.y + (rr.h - sc.dp(20)) / 2, BadgeTone::Ok, perm_lbl);
                chip_w + sc.dp(20)
            } else {
                let (btn_lbl, btn_tone, btn_cmd) = match name {
                    "api.ws.edit" => {
                        let on = active_ws.as_ref().is_some_and(|w| w.allow_workspace_write);
                        let cmd = match &active_ws {
                            Some(ws) => HitCmd::ToggleWorkspaceWrite(ws.id.clone(), ws.allow_workspace_write),
                            None => HitCmd::Tab(StudioTab::Workspaces),
                        };
                        (
                            if on { self.tr("Write · Tự duyệt", "Write · Auto", "写入 · 自动") } else { self.tr("Write · Hỏi xác nhận", "Write · Ask", "写入 · 需确认") },
                            if on { BtnTone::SoftActive } else { BtnTone::Secondary },
                            cmd,
                        )
                    }
                    "api.ws.runCommand" | "api.jobs.start" => {
                        let on = active_ws.as_ref().is_some_and(|w| w.allow_workspace_shell);
                        let cmd = match &active_ws {
                            Some(ws) => HitCmd::ToggleWorkspaceShell(ws.id.clone(), ws.allow_workspace_shell),
                            None => HitCmd::Tab(StudioTab::Workspaces),
                        };
                        (
                            if on { self.tr("Shell · Tự duyệt", "Shell · Auto", "命令 · 自动") } else { self.tr("Shell · Hỏi xác nhận", "Shell · Ask", "命令 · 需确认") },
                            if on { BtnTone::SoftActive } else { BtnTone::Secondary },
                            cmd,
                        )
                    }
                    _ => {
                        let active_tone = if matches!(self.settings.pet_approval_mode.to_ascii_lowercase().as_str(), "auto" | "off") {
                            BtnTone::SoftActive
                        } else {
                            BtnTone::Secondary
                        };
                        (approval_lbl, active_tone, HitCmd::SetApprovalMode(next_approval))
                    }
                };
                let bw = (self.measure(self.font_badge, btn_lbl).0 + sc.dp(20)).max(sc.dp(106));
                let bh = sc.dp(24);
                let br = RectI::new(rr.x + rr.w - bw - sc.dp(8), rr.y + (rr.h - bh) / 2, bw, bh);
                self.draw_pill_btn_clipped(&br, btn_lbl, btn_tone, None, Some(rr));
                self.zone(br, btn_cmd);
                bw + sc.dp(20)
            };

            let tag_suffix = if tags.len() > 2 {
                format!(" [{} +{}]", tags[0], tags.len() - 1)
            } else {
                format!(" [{}]", tags.join(" · "))
            };
            let left_max = (rr.w - right_reserve - sc.dp(8)).max(sc.dp(80));
            let name_line = self.truncate(self.font_mono, &format!("{name}{tag_suffix}"), left_max);
            self.draw_text_clipped(self.font_mono, &name_line, rr.x + sc.dp(10), rr.y + sc.dp(4), p.ink_primary, rr);
            let desc_tr = self.truncate(self.font_small, desc, left_max);
            self.draw_text_clipped(self.font_small, &desc_tr, rr.x + sc.dp(10), rr.y + sc.dp(19), p.ink_muted, rr);
            y += row_h + row_gap;
        }
    }

}

#[cfg(test)]
mod tests {
    use super::{format_mcp_log_line, format_mcp_log_line_with_metrics};

    #[test]
    fn test_format_mcp_log_line() {
        assert_eq!(format_mcp_log_line("12:00", "desktop_status", ""), "[12:00] desktop_status");
        assert_eq!(
            format_mcp_log_line("12:01", "desktop_act", "click (0.50,0.50)"),
            "[12:01] desktop_act · click (0.50,0.50)"
        );
        assert_eq!(
            format_mcp_log_line_with_metrics("12:02", "mcp_execute", "ws_read", 42, 3, 128),
            "[12:02] mcp_execute · ws_read · 42ms · 3 api · -128B"
        );
    }
}
