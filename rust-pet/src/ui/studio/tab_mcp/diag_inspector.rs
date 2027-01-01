//! Sprint 3: Full Live Logs console with `Tool Calls` (real `duration_ms`) + `Diagnostics (1..N)` inspector.

use std::time::Instant;

use crate::platform::gfx::{fill_circle, fill_rr, fill_rr_border, RectI};
use crate::ui::theme::{ThemePalette, RAD_CTRL, RAD_GRID};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, ScrollTarget, StudioWindow};
use super::McpSetupCmd;

const MAX_DETAIL_BYTES: usize = 4096;

/// Steps `cur` within `0..total` by `delta` (-1 = older/prev, +1 = newer/next).
/// Returns `None` if `total == 0`.
pub(in crate::ui::studio) fn step_diag_index(
    cur: Option<usize>,
    total: usize,
    delta: i8,
) -> Option<usize> {
    if total == 0 {
        return None;
    }
    let base = cur.unwrap_or(total - 1).min(total - 1);
    let next = if delta < 0 {
        base.saturating_sub(1)
    } else if delta > 0 {
        (base + 1).min(total - 1)
    } else {
        base
    };
    Some(next)
}

impl StudioWindow {
    fn clamp_utf8_bytes(s: &str, max_bytes: usize) -> &str {
        if s.len() <= max_bytes {
            return s;
        }
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        &s[..end]
    }

    fn classify_tool_verdict(verdict: &str, status: &str) -> u8 {
        let v = if verdict.trim().is_empty() { status } else { verdict };
        let lo = v.to_ascii_lowercase();
        if lo.contains("rate") || lo.contains("busy") {
            3
        } else if lo.contains("approv") || lo.contains("review") {
            4
        } else if lo.contains("err") || lo.contains("fail") || lo.contains("deni") || lo.contains("deny") || lo.contains("block") || lo.contains("timeout") {
            2
        } else {
            1
        }
    }

    fn latency_bucket(duration_ms: u64) -> u8 {
        if duration_ms >= 5_000 {
            2
        } else if duration_ms >= 1_000 {
            1
        } else {
            0
        }
    }

    /// Sprint 3: Unified Live Logs Console — Tool Calls (M) + Diagnostics (N) with Detail Pane & Scrollbar.
    pub(super) fn draw_mcp_live_logs_subtab(&mut self, area: RectI, diags: &[String], p: ThemePalette) {
        let sc = self.dpi_scale;
        let mut y = area.y + sc.dp(4);
        let skip = self.mcp_sessions_ui.logs_cleared_before_len.min(diags.len());
        let visible_diags = &diags[skip..];
        let tool_logs = self.mcp.tool_logs();
        let src_tab = self.mcp_sessions_ui.logs_source_tab.min(1);
        if src_tab == 1 {
            self.mcp_sessions_ui.last_seen_diag_len = diags.len();
        }
        let has_unseen_diag = src_tab == 0 && diags.len() > self.mcp_sessions_ui.last_seen_diag_len;

        // Row 1: Source segmented toggle [Tool Calls (M)] [Diagnostics (N)] + Clear View
        let btn_h = sc.dp(26).max(26);
        let tc_lbl = format!("Tool Calls ({})", tool_logs.len());
        let dg_lbl = format!("Diagnostics ({})", visible_diags.len());
        let tc_w = (self.measure(self.font_badge, &tc_lbl).0 + sc.dp(22)).max(sc.dp(102));
        let dg_w = (self.measure(self.font_badge, &dg_lbl).0 + sc.dp(26)).max(sc.dp(112));
        let seg_r = RectI::new(area.x, y, (tc_w + dg_w).min(area.w - sc.dp(96)).max(sc.dp(160)), btn_h);
        self.draw_segmented_bar(
            seg_r,
            area,
            &[
                (&tc_lbl, src_tab == 0, HitCmd::McpSetup(McpSetupCmd::SetLogsSourceTab(0))),
                (&dg_lbl, src_tab == 1, HitCmd::McpSetup(McpSetupCmd::SetLogsSourceTab(1))),
            ],
        );
        if has_unseen_diag {
            self.with_pm(|pm| {
                fill_circle(pm, (seg_r.x + seg_r.w - sc.dp(8)) as f32, (seg_r.y + sc.dp(7)) as f32, sc.dpf(3.0), p.err_fg);
            });
        }
        let clr_w = sc.dp(90);
        let clr_r = RectI::new(area.x + area.w - clr_w, y, clr_w, btn_h);
        self.draw_pill_btn_clipped(&clr_r, self.tr("Xóa hiển thị", "Clear View", "清空显示"), BtnTone::Secondary, None, Some(area));
        self.zone(clr_r, HitCmd::McpSetup(McpSetupCmd::ClearLogsDisplay));
        y += btn_h + sc.dp(6);

        if src_tab == 0 {
            self.draw_mcp_tool_calls_view(RectI::new(area.x, y, area.w, (area.y + area.h - y).max(sc.dp(100))), &tool_logs, p);
        } else {
            self.draw_mcp_diagnostics_view(RectI::new(area.x, y, area.w, (area.y + area.h - y).max(sc.dp(100))), visible_diags, p);
        }
    }

    fn draw_mcp_tool_calls_view(
        &mut self,
        area: RectI,
        logs: &[crate::bridges::mcp_server::ToolActivityEntry],
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        let mut y = area.y;
        let filt = self.mcp_sessions_ui.tool_verdict_filter.min(4);
        let btn_h = sc.dp(26).max(26);

        // Filter chips (All / OK / Err / RateLim / Approval)
        let mut fx = area.x;
        for (idx, lbl) in [(0u8, "All"), (1u8, "OK"), (2u8, "Err"), (3u8, "RateLim"), (4u8, "Approval")] {
            let bw = self.measure(self.font_badge, lbl).0 + sc.dp(14);
            if fx + bw > area.x + area.w {
                break;
            }
            let r = RectI::new(fx, y, bw, btn_h);
            let tone = if filt == idx { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn_clipped(&r, lbl, tone, None, Some(area));
            self.zone(r, HitCmd::McpSetup(McpSetupCmd::SetToolVerdictFilter(idx)));
            fx += bw + sc.dp(5);
        }
        y += btn_h + sc.dp(6);

        let filtered: Vec<(usize, &crate::bridges::mcp_server::ToolActivityEntry)> = logs
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, e)| filt == 0 || Self::classify_tool_verdict(&e.verdict, &e.status) == filt)
            .collect();

        let detail_h = if self.mcp_sessions_ui.selected_tool_log_idx.is_some() { sc.dp(74) } else { 0 };
        let list_h = (area.y + area.h - y - if detail_h > 0 { detail_h + sc.dp(6) } else { 0 }).max(sc.dp(64));
        let con_r = RectI::new(area.x, y, area.w, list_h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (con_r.x as f32, con_r.y as f32, con_r.w as f32, con_r.h as f32), RAD_GRID, p.bg_crust, p.border_subtle);
        });

        let row_h = sc.dp(24);
        let total_h = (filtered.len() as i32) * row_h + sc.dp(10);
        self.mcp_log_max_scroll = (total_h - con_r.h).max(0);
        self.mcp_log_scroll = self.mcp_log_scroll.clamp(0, self.mcp_log_max_scroll);

        if filtered.is_empty() {
            let empty = self.tr("Chưa có lệnh gọi công cụ nào.", "No tool calls recorded yet.", "暂无工具调用记录。");
            self.draw_text_clipped(self.font_small, empty, con_r.x + sc.dp(10), con_r.y + sc.dp(12), p.ink_muted, con_r);
        } else {
            let mut ry = con_r.y + sc.dp(5) - self.mcp_log_scroll;
            for (orig_idx, entry) in &filtered {
                let rr = RectI::new(con_r.x + sc.dp(4), ry, con_r.w - sc.dp(16), row_h - sc.dp(2));
                if rr.y + rr.h >= con_r.y && rr.y <= con_r.y + con_r.h {
                    let sel = self.mcp_sessions_ui.selected_tool_log_idx == Some(*orig_idx);
                    let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
                    if sel || hov {
                        let bg = if sel { p.accent_soft_bg } else { p.hover_row_bg };
                        self.with_pm(|pm| fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), bg));
                    }
                    let lat_txt = format!("{}ms", entry.duration_ms);
                    let (lw, _) = self.measure(self.font_mono, &lat_txt);
                    let lat_col = match Self::latency_bucket(entry.duration_ms) {
                        2 => p.err_fg,
                        1 => p.status_warn,
                        _ => p.ink_secondary,
                    };
                    let lat_x = rr.x + rr.w - lw - sc.dp(6);
                    self.draw_text_clipped(self.font_mono, &lat_txt, lat_x, rr.y + sc.dp(3), lat_col, con_r);

                    let v_bucket = Self::classify_tool_verdict(&entry.verdict, &entry.status);
                    let (v_lbl, v_bg, v_fg) = match v_bucket {
                        2 => ("ERR", p.danger_soft_bg, p.err_fg),
                        3 => ("RATE", p.warn_soft_bg, p.status_warn),
                        4 => ("APPR", p.accent_soft_bg, p.accent),
                        _ => ("OK", p.ok_soft_bg, p.status_ok),
                    };
                    let vw = sc.dp(40);
                    let vr = RectI::new(lat_x - vw - sc.dp(6), rr.y + sc.dp(2), vw, rr.h - sc.dp(4));
                    self.with_pm(|pm| fill_rr(pm, (vr.x as f32, vr.y as f32, vr.w as f32, vr.h as f32), sc.dpf(3.0), v_bg));
                    let (vtw, _) = self.measure(self.font_badge, v_lbl);
                    self.draw_text_clipped(self.font_badge, v_lbl, vr.x + (vr.w - vtw).max(0) / 2, vr.y + sc.dp(1), v_fg, con_r);

                    let line = if entry.target.trim().is_empty() {
                        format!("[{}] {}", entry.ts, entry.tool)
                    } else {
                        format!("[{}] {} · {}", entry.ts, entry.tool, entry.target)
                    };
                    let line_tr = self.truncate(self.font_mono, &line, (vr.x - rr.x - sc.dp(12)).max(sc.dp(48)));
                    self.draw_text_clipped(self.font_mono, &line_tr, rr.x + sc.dp(6), rr.y + sc.dp(3), p.ink_primary, con_r);
                    if let Some(hit) = Self::intersect_rect(rr, con_r) {
                        self.zone(hit, HitCmd::McpSetup(McpSetupCmd::SelectToolLogIdx(*orig_idx)));
                    }
                }
                ry += row_h;
            }
            self.draw_scrollbar(ScrollTarget::McpLogs, con_r, self.mcp_log_scroll, self.mcp_log_max_scroll, con_r.h);
        }

        if let Some(sel_idx) = self.mcp_sessions_ui.selected_tool_log_idx {
            if let Some(entry) = logs.get(sel_idx) {
                let dr = RectI::new(area.x, con_r.y + con_r.h + sc.dp(6), area.w, detail_h);
                self.with_pm(|pm| {
                    fill_rr_border(pm, (dr.x as f32, dr.y as f32, dr.w as f32, dr.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
                });
                let cp_r = RectI::new(dr.x + dr.w - sc.dp(72), dr.y + sc.dp(6), sc.dp(64), btn_h);
                self.draw_pill_btn_clipped(&cp_r, "Copy", BtnTone::Secondary, None, Some(dr));
                self.zone(cp_r, HitCmd::McpSetup(McpSetupCmd::CopySelectedToolLog));
                let meta = format!("[{}] {} · {} · {}ms · {} api", entry.ts, entry.tool, entry.verdict, entry.duration_ms, entry.api_calls);
                let meta_tr = self.truncate(self.font_mono, &meta, (cp_r.x - dr.x - sc.dp(14)).max(sc.dp(60)));
                self.draw_text_clipped(self.font_mono, &meta_tr, dr.x + sc.dp(8), dr.y + sc.dp(9), p.ink_primary, dr);
                let safe_target = Self::clamp_utf8_bytes(&entry.target, MAX_DETAIL_BYTES);
                let lines = self.wrap_text_lines(self.font_mono, safe_target, dr.w - sc.dp(16), 2);
                let mut dy = dr.y + sc.dp(34);
                for ln in lines {
                    self.draw_text_clipped(self.font_mono, &ln, dr.x + sc.dp(8), dy, p.ink_secondary, dr);
                    dy += sc.dp(16);
                }
            }
        }
    }

    fn draw_mcp_diagnostics_view(&mut self, area: RectI, diags: &[String], p: ThemePalette) {
        let sc = self.dpi_scale;
        let mut y = area.y;
        let btn_h = sc.dp(26).max(26);
        let n = diags.len();
        let cur_idx = if n == 0 {
            None
        } else {
            Some(self.mcp_sessions_ui.selected_diag_idx.unwrap_or(n - 1).min(n - 1))
        };

        // Nav bar: [◀ Trước] [i / N] [Sau ▶] ... [Copy lỗi]
        let prev_r = RectI::new(area.x, y, sc.dp(78), btn_h);
        let next_x = prev_r.x + prev_r.w + sc.dp(6);
        let cnt_txt = match cur_idx {
            Some(i) => format!("{} / {n}", i + 1),
            None => "0 / 0".to_string(),
        };
        let cnt_w = (self.measure(self.font_mono, &cnt_txt).0 + sc.dp(16)).max(sc.dp(56));
        let next_r = RectI::new(next_x + cnt_w + sc.dp(6), y, sc.dp(74), btn_h);
        self.draw_pill_btn_clipped(&prev_r, self.tr("◀ Trước", "◀ Prev", "◀ 上一条"), BtnTone::Secondary, None, Some(area));
        self.draw_text_clipped(self.font_mono, &cnt_txt, next_x + sc.dp(6), y + sc.dp(5), p.ink_secondary, area);
        self.draw_pill_btn_clipped(&next_r, self.tr("Sau ▶", "Next ▶", "下一条 ▶"), BtnTone::Secondary, None, Some(area));
        if n > 0 {
            self.zone(prev_r, HitCmd::McpSetup(McpSetupCmd::StepDiag(-1)));
            self.zone(next_r, HitCmd::McpSetup(McpSetupCmd::StepDiag(1)));
        }

        let copied_recently = self.mcp_sessions_ui.diag_copied_until.is_some_and(|t| Instant::now() < t);
        let cp_lbl = if copied_recently {
            self.tr("Đã copy", "Copied", "已复制")
        } else {
            self.tr("Copy lỗi", "Copy Error", "复制错误")
        };
        let cp_w = sc.dp(84);
        let cp_r = RectI::new(area.x + area.w - cp_w, y, cp_w, btn_h);
        let cp_tone = if n == 0 { BtnTone::Secondary } else if copied_recently { BtnTone::SoftActive } else { BtnTone::Secondary };
        self.draw_pill_btn_clipped(&cp_r, cp_lbl, cp_tone, None, Some(area));
        if n > 0 {
            self.zone(cp_r, HitCmd::McpSetup(McpSetupCmd::CopySelectedDiag));
        }
        y += btn_h + sc.dp(6);

        let detail_h = sc.dp(82);
        let list_h = (area.y + area.h - y - detail_h - sc.dp(6)).max(sc.dp(60));
        let con_r = RectI::new(area.x, y, area.w, list_h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (con_r.x as f32, con_r.y as f32, con_r.w as f32, con_r.h as f32), RAD_GRID, p.bg_crust, p.border_subtle);
        });

        let row_h = sc.dp(22);
        let total_h = (n as i32) * row_h + sc.dp(10);
        self.mcp_log_max_scroll = (total_h - con_r.h).max(0);
        self.mcp_log_scroll = self.mcp_log_scroll.clamp(0, self.mcp_log_max_scroll);

        if n == 0 {
            let empty = self.tr("Không có lỗi chẩn đoán nào.", "No diagnostic entries.", "暂无诊断错误。");
            self.draw_text_clipped(self.font_small, empty, con_r.x + sc.dp(10), con_r.y + sc.dp(12), p.ink_muted, con_r);
        } else {
            let mut ry = con_r.y + sc.dp(5) - self.mcp_log_scroll;
            for (idx, line) in diags.iter().enumerate().rev() {
                let rr = RectI::new(con_r.x + sc.dp(4), ry, con_r.w - sc.dp(16), row_h - sc.dp(2));
                if rr.y + rr.h >= con_r.y && rr.y <= con_r.y + con_r.h {
                    let is_sel = cur_idx == Some(idx);
                    let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
                    if is_sel || hov {
                        let bg = if is_sel { p.accent_soft_bg } else { p.hover_row_bg };
                        self.with_pm(|pm| fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), bg));
                    }
                    let lo = line.to_ascii_lowercase();
                    let col = if lo.contains("err") || lo.contains("fail") || lo.contains("denied") {
                        p.err_fg
                    } else if lo.contains("warn") || lo.contains("retry") || lo.contains("timeout") {
                        p.status_warn
                    } else {
                        p.ink_secondary
                    };
                    let txt = self.truncate(self.font_mono, &format!("#{} {line}", idx + 1), rr.w - sc.dp(12));
                    self.draw_text_clipped(self.font_mono, &txt, rr.x + sc.dp(6), rr.y + sc.dp(2), col, con_r);
                    if let Some(hit) = Self::intersect_rect(rr, con_r) {
                        self.zone(hit, HitCmd::McpSetup(McpSetupCmd::SelectDiagIdx(idx)));
                    }
                }
                ry += row_h;
            }
            self.draw_scrollbar(ScrollTarget::McpLogs, con_r, self.mcp_log_scroll, self.mcp_log_max_scroll, con_r.h);
        }

        // Detail Pane (wrapped, safe 4KB UTF-8 cap)
        let dr = RectI::new(area.x, con_r.y + con_r.h + sc.dp(6), area.w, detail_h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (dr.x as f32, dr.y as f32, dr.w as f32, dr.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });
        if let Some(raw) = cur_idx.and_then(|i| diags.get(i)) {
            let safe = Self::clamp_utf8_bytes(raw, MAX_DETAIL_BYTES);
            let wrapped = self.wrap_text_lines(self.font_mono, safe, dr.w - sc.dp(16), 4);
            let mut dy = dr.y + sc.dp(6);
            for ln in wrapped {
                self.draw_text_clipped(self.font_mono, &ln, dr.x + sc.dp(8), dy, p.ink_primary, dr);
                dy += sc.dp(17);
            }
        } else {
            let empty = self.tr("Chọn một dòng chẩn đoán để xem toàn văn.", "Select a diagnostic entry to inspect.", "选择一条诊断记录查看详情。");
            self.draw_text_clipped(self.font_small, empty, dr.x + sc.dp(10), dr.y + sc.dp(10), p.ink_muted, dr);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::step_diag_index;
    use super::super::super::StudioWindow;

    #[test]
    fn diag_step_bounds_zero_one_many() {
        assert_eq!(step_diag_index(None, 0, -1), None);
        assert_eq!(step_diag_index(None, 1, -1), Some(0));
        assert_eq!(step_diag_index(None, 1, 1), Some(0));
        assert_eq!(step_diag_index(None, 18, -1), Some(16));
        assert_eq!(step_diag_index(Some(0), 18, -1), Some(0));
        assert_eq!(step_diag_index(Some(17), 18, 1), Some(17));
        assert_eq!(step_diag_index(Some(50), 5, 0), Some(4));
    }

    #[test]
    fn utf8_clamp_never_splits_multibyte_char() {
        let s = "Lỗi tiếng Việt: ".repeat(300);
        let out = StudioWindow::clamp_utf8_bytes(&s, 4096);
        assert!(out.len() <= 4096);
        assert!(out.is_char_boundary(out.len()));
    }

    #[test]
    fn tool_verdict_and_latency_buckets() {
        assert_eq!(StudioWindow::classify_tool_verdict("ok", ""), 1);
        assert_eq!(StudioWindow::classify_tool_verdict("error", ""), 2);
        assert_eq!(StudioWindow::classify_tool_verdict("rate_limited", ""), 3);
        assert_eq!(StudioWindow::classify_tool_verdict("approval_required", ""), 4);
        assert_eq!(StudioWindow::latency_bucket(999), 0);
        assert_eq!(StudioWindow::latency_bucket(1_000), 1);
        assert_eq!(StudioWindow::latency_bucket(4_999), 1);
        assert_eq!(StudioWindow::latency_bucket(5_000), 2);
        assert_eq!(StudioWindow::latency_bucket(15_000), 2);
    }
}
