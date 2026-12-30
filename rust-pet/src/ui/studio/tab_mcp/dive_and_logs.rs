use crate::core::desktop_control::SessionState;
use crate::platform::gfx::{
    draw_divider_1px, fill_circle, fill_rr_border, RectI,
};
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_mcp_desktop_ctl_card(&mut self, card: RectI, p: ThemePalette) {
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let mut y = card.y + sc.dp(12);

        self.draw_text_clipped(
            self.font_h2,
            self.tr("Điều khiển Desktop", "Desktop Control", "桌面控制"),
            x0,
            y,
            p.ink_primary,
            card,
        );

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
            let p1_w = self.measure(self.font_badge, rem_pill).0 + sc.dp(14);
            let p2_w = self.measure(self.font_badge, &act_pill).0 + sc.dp(14);
            let p1_r = RectI::new(x0, py, p1_w, ph);
            let p2_r = RectI::new(x0 + p1_w + sc.dp(6), py, p2_w, ph);
            let ov_w = sc.dp(84);
            let ov_r = RectI::new(card.x + card.w - sc.dp(14) - ov_w, py, ov_w, ph);
            self.with_pm(|pm| {
                let (bg1, br1) = if st.remote_enabled { (p.ok_soft_bg, p.status_ok_border) } else { (p.bg_base, p.border_subtle) };
                fill_rr_border(pm, (p1_r.x as f32, p1_r.y as f32, p1_r.w as f32, p1_r.h as f32), sc.dpf(RAD_CTRL), bg1, br1);
                fill_rr_border(pm, (p2_r.x as f32, p2_r.y as f32, p2_r.w as f32, p2_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
            });
            self.draw_text_clipped(self.font_badge, rem_pill, p1_r.x + sc.dp(7), py + sc.dp(3), if st.remote_enabled { p.status_ok } else { p.ink_muted }, card);
            self.draw_text_clipped(self.font_badge, &act_pill, p2_r.x + sc.dp(7), py + sc.dp(3), p.ink_secondary, card);
            self.draw_pill_btn(&ov_r, self.tr("Thử Overlay", "Test Overlay", "测试叠加层"), BtnTone::Secondary, None);
            self.zone(ov_r, HitCmd::TestPrtsOverlay);
            y += sc.dp(22);
        } else {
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
        self.draw_clean_toggle_row(
            RectI::new(card.x + sc.dp(6), y, card.w - sc.dp(12), toggle_h),
            card,
            main_lbl,
            self.settings.desktop_control_enabled,
            HitCmd::ToggleSetting("desktopControlEnabled"),
        );
        y += toggle_h;
        if expanded {
            for (key, lbl, val) in [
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
    }

    pub(in crate::ui::studio) fn draw_mcp_activity_card(&mut self, card: RectI, diags: &[String], p: ThemePalette) {
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let active_jobs = crate::bridges::mcp_server::active_jobs();
        let show_sessions = self.mcp_sessions_ui.show_sessions;
        let logs = if show_sessions { Vec::new() } else { self.mcp.tool_logs() };
        self.refresh_mcp_sessions_cache(false);
        let (active_sess, total_sess) = self.mcp_sessions_ui.active_total_counts();

        let hy = card.y + sc.dp(11);
        let bh = sc.dp(20);
        let logs_lbl = self.tr("Logs", "Logs", "日志");
        let sess_lbl = match self.lang_code() {
            "en" => format!("Sessions ({active_sess}/{total_sess})"),
            "zh" => format!("会话 ({active_sess}/{total_sess})"),
            _ => format!("Phiên ({active_sess}/{total_sess})"),
        };
        let t_logs_w = (self.measure(self.font_badge, logs_lbl).0 + sc.dp(14)).max(sc.dp(42));
        let t_sess_w = (self.measure(self.font_badge, &sess_lbl).0 + sc.dp(14)).max(sc.dp(84));
        let t_logs_r = RectI::new(x0, hy, t_logs_w, bh);
        let t_sess_r = RectI::new(t_logs_r.x + t_logs_r.w + sc.dp(4), hy, t_sess_w, bh);
        self.draw_pill_btn(
            &t_logs_r,
            logs_lbl,
            if !show_sessions { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
        );
        self.draw_pill_btn(
            &t_sess_r,
            &sess_lbl,
            if show_sessions { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
        );
        self.zone(t_logs_r, HitCmd::SetMcpLogSubTab(false));
        self.zone(t_sess_r, HitCmd::SetMcpLogSubTab(true));

        let mut rx = card.x + card.w - sc.dp(14);
        if show_sessions {
            let ref_w = sc.dp(62);
            let ref_r = RectI::new(rx - ref_w, hy, ref_w, bh);
            self.draw_pill_btn(&ref_r, self.tr("Làm mới", "Refresh", "刷新"), BtnTone::Secondary, None);
            self.zone(ref_r, HitCmd::RefreshMcpSessions);
            rx = ref_r.x - sc.dp(6);
            let prune_w = sc.dp(68);
            let prune_r = RectI::new(rx - prune_w, hy, prune_w, bh);
            self.draw_pill_btn(&prune_r, self.tr("Dọn chết", "Prune", "清理失效"), BtnTone::Secondary, None);
            self.zone(prune_r, HitCmd::PruneDeadMcpSessions);
        } else {
            let count_lbl = match self.lang_code() {
                "en" => format!("{} calls", logs.len()),
                "zh" => format!("{} 条", logs.len()),
                _ => format!("{} lượt", logs.len()),
            };
            let (tw, _) = self.measure(self.font_mono, &count_lbl);
            let diag_w = sc.dp(68);
            let diag_r = RectI::new(rx - diag_w, hy, diag_w, bh);
            self.draw_pill_btn(&diag_r, self.tr("Copy Diag", "Copy Diag", "复制诊断"), BtnTone::Secondary, None);
            self.zone(diag_r, HitCmd::CopyMcpDiagnostics);
            rx = diag_r.x - sc.dp(6);
            let test_w = sc.dp(66);
            let test_r = RectI::new(rx - test_w, hy, test_w, bh);
            self.draw_pill_btn(&test_r, self.tr("Test MCP", "Test MCP", "测试 MCP"), BtnTone::AccentOutline, None);
            self.zone(test_r, HitCmd::TestMcp);
            rx = test_r.x - sc.dp(8);
            if rx - tw > t_sess_r.x + t_sess_r.w + sc.dp(6) {
                self.draw_text_clipped(self.font_mono, &count_lbl, rx - tw, card.y + sc.dp(15), p.ink_muted, card);
            }
        }

        let diag_h = if diags.is_empty() {
            0
        } else if self.diag_expanded {
            sc.dp(74)
        } else {
            sc.dp(34)
        };
        let jobs_bottom = card.y + card.h - diag_h - sc.dp(10);
        let max_vis = if active_jobs.is_empty() {
            0
        } else {
            let fit = ((jobs_bottom - (card.y + sc.dp(38))) / sc.dp(24)).clamp(0, 3);
            if fit == 0 && card.y + sc.dp(38) + sc.dp(20) <= card.y + card.h - sc.dp(6) {
                1
            } else {
                fit
            }
        };
        let vis_jobs = (active_jobs.len() as i32).min(max_vis);
        let jobs_h = if vis_jobs > 0 { sc.dp(10) + vis_jobs * sc.dp(24) } else { 0 };
        if vis_jobs > 0 {
            let mut jy = card.y + sc.dp(38);
            let cancel_w = sc.dp(56);
            let cancel_h = sc.dp(20);
            let cancel_lbl = self.tr("Hủy", "Cancel", "取消");
            for job in active_jobs.iter().take(vis_jobs as usize) {
                let btn_x = (card.x + card.w - cancel_w - sc.dp(14)).max(card.x + sc.dp(8));
                let btn_r = RectI::new(btn_x, jy + sc.dp(1), cancel_w, cancel_h);
                let line = format!("[{}] {} · {}s · {}", job.job_id, job.command_preview, job.elapsed_secs, job.status);
                let tr = self.truncate(self.font_mono, &line, (btn_r.x - x0 - sc.dp(8)).max(24));
                self.draw_text_clipped(self.font_mono, &tr, x0, jy + sc.dp(4), p.accent, card);
                self.draw_pill_btn(&btn_r, cancel_lbl, BtnTone::Secondary, None);
                if btn_r.y + btn_r.h <= card.y + card.h && btn_r.x + btn_r.w <= card.x + card.w {
                    self.zone(btn_r, HitCmd::CancelMcpJob(job.job_id.clone()));
                }
                jy += sc.dp(24);
            }
            self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, jy as f32), ((x0 + cw) as f32, jy as f32), p.border_subtle));
        }
        let list_clip = RectI::new(
            card.x + sc.dp(8),
            card.y + sc.dp(40) + jobs_h,
            card.w - sc.dp(16),
            (card.h - sc.dp(52) - diag_h - jobs_h).max(sc.dp(40)),
        );
        if show_sessions {
            self.draw_mcp_sessions_list(card, list_clip, p);
        } else if logs.is_empty() {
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
                p.ink_muted,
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
                    let badge_raw = if entry.status.trim().is_empty() { entry.verdict.as_str() } else { entry.status.as_str() };
                    let col = status_badge_color(badge_raw, p);
                    let (vw, _) = self.measure(self.font_badge, badge_raw);
                    let badge_w = vw.min(sc.dp(96));
                    let text_w = (cw - badge_w - rpad - sc.dp(10)).max(60);
                    let line = format_mcp_log_line_with_metrics(&entry.ts, &entry.tool, &entry.target, entry.duration_ms, entry.api_calls, entry.truncated_bytes);
                    let tr = self.truncate(self.font_mono, &line, text_w);
                    self.draw_text_clipped(self.font_mono, &tr, x0, ry + sc.dp(6), p.ink_secondary, list_clip);
                    let v_tr = self.truncate(self.font_badge, badge_raw, sc.dp(96));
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
                    p.danger_soft_bg,
                    p.danger_border,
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
            let tr = self.truncate(self.font_mono, &msg, head_w);
            self.draw_text_clipped(self.font_mono, &tr, box_r.x + sc.dp(8), box_r.y + sc.dp(10), p.status_danger, box_r);

            if self.diag_expanded {
                let div_y = box_r.y + sc.dp(31);
                self.with_pm(|pm| {
                    draw_divider_1px(
                        pm,
                        ((box_r.x + sc.dp(8)) as f32, div_y as f32),
                        ((box_r.x + box_r.w - sc.dp(8)) as f32, div_y as f32),
                        p.danger_border,
                    );
                });
                let detail_lines = self.wrap_text_lines(self.font_mono, last_diag, box_r.w - sc.dp(16), 2);
                let mut dy = div_y + sc.dp(5);
                for dl in detail_lines {
                    self.draw_text_clipped(self.font_mono, &dl, box_r.x + sc.dp(8), dy, p.ink_primary, box_r);
                    dy += sc.dp(16);
                }
            }
        }
    }
}

fn status_badge_color(status: &str, p: ThemePalette) -> [u8; 4] {
    let up = status.to_ascii_uppercase();
    if up.contains("ERR") || up.contains("DENY") || up.contains("DENI") || up.contains("BLOCK") || up.contains("FAIL") {
        p.err_fg
    } else if up.contains("WARN") || up.contains("PAUSE") || up.contains("REVIEW") || up.contains("STALE") || up.contains("TIMEOUT") || up.contains("CANCEL") || up.contains("TRUNC") || up.contains("NON_ZERO") || up.contains("NONZERO") {
        p.status_warn
    } else if up.contains("RUN") {
        p.accent
    } else {
        p.status_ok
    }
}

fn format_mcp_log_line(ts: &str, tool: &str, target: &str) -> String {
    if target.trim().is_empty() {
        format!("[{ts}] {tool}")
    } else {
        format!("[{ts}] {tool} · {target}")
    }
}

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

    #[test]
    fn test_16b_p1_28_verdict_badge_colors_and_timeout_tree_kill() {
        use super::status_badge_color;
        use crate::core::settings::{CatppuccinFlavor, UiAccent};
        use crate::ui::theme::ThemePalette;
        let p = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve);
        assert_eq!(status_badge_color("denied", p), p.err_fg);
        assert_eq!(status_badge_color("DENIED", p), p.err_fg);
        assert_eq!(status_badge_color("exit_nonzero", p), p.status_warn);
        assert_eq!(status_badge_color("NONZERO", p), p.status_warn);
        assert_eq!(status_badge_color("timeout", p), p.status_warn);
        assert_eq!(status_badge_color("ok", p), p.status_ok);
    }
}
