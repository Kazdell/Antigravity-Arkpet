use crate::core::desktop_control::SessionState;
use crate::platform::gfx::{
    draw_divider_1px, fill_circle, fill_rr_border, RectI,
};
use crate::ui::theme::{
    DANGER_BORDER, DANGER_SOFT_BG, ERR_FG, HAIRLINE, INK_MUTED, INK_PRIMARY,
    INK_SECONDARY, OK_FG, RAD_CARD, STATUS_DANGER, WARN_FG,
};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_mcp_desktop_ctl_card(&mut self, card: RectI) {
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let mut y = card.y + sc.dp(12);

        self.draw_text_clipped(
            self.font_h2,
            self.tr("Điều khiển Desktop (PRTS-Dive)", "Desktop Control (PRTS-Dive)", "桌面控制 (PRTS-Dive)"),
            x0,
            y,
            INK_PRIMARY,
            card,
        );

        if let Some(st) = self.desktop_ctl.as_ref().map(|c| c.status()) {
            let (st_lbl, st_col) = match st.state {
                SessionState::Ready => (self.tr("Sẵn sàng", "Ready", "就绪"), INK_SECONDARY),
                SessionState::Running => (self.tr("Đang chạy", "Running", "运行中"), OK_FG),
                SessionState::Reviewing => (self.tr("Chờ duyệt", "Reviewing", "待确认"), WARN_FG),
                SessionState::Paused => (self.tr("Tạm dừng", "Paused", "已暂停"), WARN_FG),
                SessionState::Stopped => (self.tr("Đã dừng", "Stopped", "已停止"), ERR_FG),
            };
            let mut right_x = card.x + card.w - sc.dp(14);
            let bh = sc.dp(22);
            if matches!(st.state, SessionState::Running | SessionState::Reviewing | SessionState::Paused) {
                let sw = sc.dp(52);
                let stop_r = RectI::new(right_x - sw, y - 1, sw, bh);
                self.draw_pill_btn(&stop_r, self.tr("Dừng", "Stop", "停止"), BtnTone::Secondary, None);
                self.zone(stop_r, HitCmd::StopDesktopControl);
                right_x = stop_r.x - sc.dp(6);
            }
            if st.state == SessionState::Running {
                let pw = sc.dp(72);
                let pause_r = RectI::new(right_x - pw, y - 1, pw, bh);
                self.draw_pill_btn(&pause_r, self.tr("Tạm dừng", "Pause", "暂停"), BtnTone::Secondary, None);
                self.zone(pause_r, HitCmd::PauseDesktopControl);
                right_x = pause_r.x - sc.dp(8);
            } else if matches!(st.state, SessionState::Paused | SessionState::Stopped) {
                let rw = sc.dp(72);
                let res_lbl = if st.state == SessionState::Stopped {
                    self.tr("Đặt lại", "Reset", "重置")
                } else {
                    self.tr("Tiếp tục", "Resume", "继续")
                };
                let res_r = RectI::new(right_x - rw, y - 1, rw, bh);
                self.draw_pill_btn(&res_r, res_lbl, BtnTone::SoftActive, None);
                self.zone(res_r, HitCmd::ResumeDesktopControl);
                right_x = res_r.x - sc.dp(8);
            }
            let (bw, _) = self.measure(self.font_badge, st_lbl);
            let dot_x = (right_x - bw - sc.dp(10)) as f32;
            self.with_pm(|pm| fill_circle(pm, dot_x, y as f32 + sc.dpf(8.0), sc.dpf(3.5), st_col));
            self.draw_text_clipped(self.font_badge, st_lbl, right_x - bw, y + sc.dp(2), st_col, card);
            y += sc.dp(23);

            let sub = match self.lang_code() {
                "en" => format!(
                    "Remote: {} · Actions: {} · Rev #{} · {}",
                    if st.remote_enabled { "ON" } else { "OFF" },
                    st.actions_done,
                    st.scene_revision,
                    st.session_id
                ),
                "zh" => format!(
                    "远程控制: {} · 已执行: {} · 版本 #{} · {}",
                    if st.remote_enabled { "开" } else { "关" },
                    st.actions_done,
                    st.scene_revision,
                    st.session_id
                ),
                _ => format!(
                    "Điều khiển từ xa: {} · Lệnh: {} · Cảnh #{} · {}",
                    if st.remote_enabled { "BẬT" } else { "TẮT" },
                    st.actions_done,
                    st.scene_revision,
                    st.session_id
                ),
            };
            let ov_w = sc.dp(84);
            let ov_r = RectI::new(card.x + card.w - sc.dp(14) - ov_w, y - sc.dp(2), ov_w, sc.dp(20));
            let sub_tr = self.truncate(self.font_small, &sub, (cw - ov_w - sc.dp(8)).max(80));
            self.draw_text_clipped(
                self.font_small,
                &sub_tr,
                x0,
                y,
                if st.remote_enabled { INK_SECONDARY } else { INK_MUTED },
                card,
            );
            self.draw_pill_btn(&ov_r, self.tr("Thử Overlay", "Test Overlay", "测试叠加层"), BtnTone::Secondary, None);
            self.zone(ov_r, HitCmd::TestPrtsOverlay);
            y += sc.dp(20);
        } else {
            y += sc.dp(43);
        }

        self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), HAIRLINE));
        y += sc.dp(6);

        let toggle_h = sc.dp(30);
        for (key, lbl, val) in [
            ("desktopControlEnabled", self.tr("Cho phép AI điều khiển màn hình (PRTS-Dive)", "Allow AI screen control (PRTS-Dive)", "允许 AI 控制屏幕 (PRTS-Dive)"), self.settings.desktop_control_enabled),
            ("captureExcludePet", self.tr("Ẩn Pet/HUD khỏi ảnh chụp AI", "Hide Pet/HUD from AI screenshots", "在 AI 截图中隐藏宠物/HUD"), self.settings.capture_exclude_pet),
            ("geminiAutoPaste", self.tr("Tự dán prompt vào Gemini (Ctrl+V)", "Auto-paste prompt into Gemini (Ctrl+V)", "自动将提示词粘贴到 Gemini (Ctrl+V)"), self.settings.gemini_auto_paste),
            ("geminiAutoSubmit", self.tr("Tự nhấn Enter khi gửi sang Gemini", "Auto-press Enter when sending to Gemini", "发送到 Gemini 时自动按 Enter"), self.settings.gemini_auto_submit),
        ] {
            self.draw_clean_toggle_row(
                RectI::new(card.x + sc.dp(6), y, card.w - sc.dp(12), toggle_h),
                card,
                lbl,
                val,
                HitCmd::ToggleSetting(key),
            );
            y += toggle_h;
        }
    }

    pub(in crate::ui::studio) fn draw_mcp_activity_card(&mut self, card: RectI) {
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let logs = self.mcp.tool_logs();
        let diags = crate::core::diagnostic_logs();

        self.draw_text_clipped(
            self.font_h2,
            self.tr("Nhật ký hoạt động MCP", "MCP Activity Log", "MCP 活动日志"),
            x0,
            card.y + sc.dp(12),
            INK_PRIMARY,
            card,
        );
        let count_lbl = match self.lang_code() {
            "en" => format!("{} calls", logs.len()),
            "zh" => format!("{} 条", logs.len()),
            _ => format!("{} lượt", logs.len()),
        };
        let (tw, _) = self.measure(self.font_badge, &count_lbl);
        self.draw_text_clipped(self.font_badge, &count_lbl, card.x + card.w - tw - sc.dp(14), card.y + sc.dp(14), INK_MUTED, card);

        let diag_h = if diags.is_empty() {
            0
        } else if self.diag_expanded {
            sc.dp(74)
        } else {
            sc.dp(34)
        };
        let list_clip = RectI::new(
            card.x + sc.dp(8),
            card.y + sc.dp(40),
            card.w - sc.dp(16),
            (card.h - sc.dp(52) - diag_h).max(sc.dp(40)),
        );
        if logs.is_empty() {
            self.mcp_log_max_scroll = 0;
            self.mcp_log_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr(
                    "Chưa có lệnh MCP nào được gọi trong phiên này.",
                    "No MCP tool calls logged in this session yet.",
                    "本会话尚无 MCP 工具调用记录。",
                ),
                x0,
                list_clip.y + sc.dp(8),
                INK_MUTED,
                list_clip,
            );
        } else {
            let row_h = sc.dp(26);
            let total_h = (logs.len() as i32) * row_h;
            self.mcp_log_max_scroll = (total_h - list_clip.h).max(0);
            self.mcp_log_scroll = self.mcp_log_scroll.clamp(0, self.mcp_log_max_scroll);
            let rpad = if self.mcp_log_max_scroll > 0 { sc.dp(12) } else { 0 };
            let mut ry = list_clip.y - self.mcp_log_scroll;
            for entry in logs.iter().rev() {
                if ry >= list_clip.y && ry + row_h <= list_clip.y + list_clip.h {
                    let v_up = entry.verdict.to_ascii_uppercase();
                    let col = if v_up.contains("ERR") || v_up.contains("DENY") || v_up.contains("BLOCK") || v_up.contains("FAIL") {
                        ERR_FG
                    } else if v_up.contains("WARN") || v_up.contains("PAUSE") || v_up.contains("REVIEW") || v_up.contains("STALE") || v_up.contains("TIMEOUT") {
                        WARN_FG
                    } else {
                        OK_FG
                    };
                    let (vw, _) = self.measure(self.font_badge, &entry.verdict);
                    let badge_w = vw.min(sc.dp(92));
                    let text_w = (cw - badge_w - rpad - sc.dp(10)).max(60);
                    let line = format_mcp_log_line(&entry.ts, &entry.tool, &entry.target);
                    let tr = self.truncate(self.font_small, &line, text_w);
                    self.draw_text_clipped(self.font_small, &tr, x0, ry + sc.dp(5), INK_SECONDARY, list_clip);
                    let v_tr = self.truncate(self.font_badge, &entry.verdict, sc.dp(92));
                    let (vw2, _) = self.measure(self.font_badge, &v_tr);
                    self.draw_text_clipped(
                        self.font_badge,
                        &v_tr,
                        card.x + card.w - vw2 - sc.dp(14) - rpad,
                        ry + sc.dp(6),
                        col,
                        list_clip,
                    );
                }
                ry += row_h;
            }
            self.draw_scrollbar(ScrollTarget::McpLogs, list_clip, self.mcp_log_scroll, self.mcp_log_max_scroll, list_clip.h);
        }

        if let Some(last_diag) = diags.last() {
            let box_r = RectI::new(x0, card.y + card.h - diag_h - sc.dp(8), cw, diag_h);
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                    sc.dpf(RAD_CARD),
                    DANGER_SOFT_BG,
                    DANGER_BORDER,
                );
            });
            let copy_w = sc.dp(64);
            let exp_w = sc.dp(68);
            let btn_h = sc.dp(22);
            let btn_y = box_r.y + sc.dp(6);
            let copy_r = RectI::new(box_r.x + box_r.w - copy_w - sc.dp(8), btn_y, copy_w, btn_h);
            let exp_r = RectI::new(copy_r.x - exp_w - sc.dp(5), btn_y, exp_w, btn_h);
            let exp_lbl = if self.diag_expanded {
                self.tr("Thu gọn", "Hide", "收起")
            } else {
                self.tr("Chi tiết", "Details", "详情")
            };
            self.draw_pill_btn(&exp_r, exp_lbl, BtnTone::Secondary, None);
            self.draw_pill_btn(&copy_r, self.tr("Copy lỗi", "Copy", "复制"), BtnTone::Secondary, None);
            self.zone(exp_r, HitCmd::ToggleDiagExpand);
            self.zone(copy_r, HitCmd::CopyDiag(last_diag.clone()));

            let msg = format!("DIAG ({}): {last_diag}", diags.len());
            let head_w = (exp_r.x - box_r.x - sc.dp(14)).max(60);
            let tr = self.truncate(self.font_badge, &msg, head_w);
            self.draw_text_clipped(self.font_badge, &tr, box_r.x + sc.dp(8), box_r.y + sc.dp(9), STATUS_DANGER, box_r);

            if self.diag_expanded {
                let div_y = box_r.y + sc.dp(31);
                self.with_pm(|pm| {
                    draw_divider_1px(
                        pm,
                        ((box_r.x + sc.dp(8)) as f32, div_y as f32),
                        ((box_r.x + box_r.w - sc.dp(8)) as f32, div_y as f32),
                        DANGER_BORDER,
                    );
                });
                let detail_lines = self.wrap_text_lines(self.font_mono, last_diag, box_r.w - sc.dp(16), 2);
                let mut dy = div_y + sc.dp(5);
                for dl in detail_lines {
                    self.draw_text_clipped(self.font_mono, &dl, box_r.x + sc.dp(8), dy, INK_PRIMARY, box_r);
                    dy += sc.dp(16);
                }
            }
        }
    }
}

fn format_mcp_log_line(ts: &str, tool: &str, target: &str) -> String {
    if target.trim().is_empty() {
        format!("[{ts}] {tool}")
    } else {
        format!("[{ts}] {tool} · {target}")
    }
}

#[cfg(test)]
mod tests {
    use super::format_mcp_log_line;

    #[test]
    fn test_format_mcp_log_line() {
        assert_eq!(format_mcp_log_line("12:00", "desktop_status", ""), "[12:00] desktop_status");
        assert_eq!(
            format_mcp_log_line("12:01", "desktop_act", "click (0.50,0.50)"),
            "[12:01] desktop_act · click (0.50,0.50)"
        );
    }
}
