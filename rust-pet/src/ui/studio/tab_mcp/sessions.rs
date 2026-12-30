//! Studio MCP Tab — Active Sessions & Connection Manager sub-panel (Track C / v0.8.15).
//!
//! - Uses `McpSessionsUiState` to keep `ui/studio/mod.rs` compact (`+1` field).
//! - Refreshes snapshot strictly on `status_seq` change, sub-tab switch, or manual Refresh
//!   (zero 1s `SetTimer` redraw storm).
//! - Uses opaque `session_handle: u64` + inline 2-click confirm (`Ngắt` -> `Ngắt?` within 3s)
//!   with `BtnTone::StopAction` and registers hit-zones only for rows fully inside `list_clip`.

use std::time::{Duration, Instant};

use crate::bridges::mcp_server::{format_relative_age, McpSessionSnapshot, McpSessionStatus};
use crate::core::assistant::now_epoch_f64;
use crate::platform::gfx::{fill_circle, RectI};
use crate::ui::theme::ThemePalette;

use super::super::widgets::BtnTone;
use super::super::{HitCmd, ScrollTarget, StudioWindow};

const REVOKE_CONFIRM_WINDOW: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(in crate::ui::studio) struct McpSessionsUiState {
    pub(in crate::ui::studio) show_sessions: bool,
    pub(in crate::ui::studio) cached_seq: u64,
    pub(in crate::ui::studio) cached_at_epoch: f64,
    pub(in crate::ui::studio) cached_sessions: Vec<McpSessionSnapshot>,
    pub(in crate::ui::studio) confirm_revoke: Option<(u64, Instant)>,
}

impl McpSessionsUiState {
    pub(in crate::ui::studio) fn active_total_counts(&self) -> (usize, usize) {
        let active = self
            .cached_sessions
            .iter()
            .filter(|s| s.status == McpSessionStatus::Active)
            .count();
        (active, self.cached_sessions.len())
    }
}

impl StudioWindow {
    pub(in crate::ui::studio) fn refresh_mcp_sessions_cache(&mut self, force: bool) {
        let seq = self.mcp.status_seq();
        if !force && self.mcp_sessions_ui.cached_seq == seq && self.mcp_sessions_ui.cached_at_epoch > 0.0 {
            return;
        }
        self.mcp_sessions_ui.cached_sessions = self.mcp.list_sessions();
        self.mcp_sessions_ui.cached_seq = seq;
        self.mcp_sessions_ui.cached_at_epoch = now_epoch_f64();
    }

    pub(in crate::ui::studio) fn draw_mcp_sessions_list(
        &mut self,
        card: RectI,
        list_clip: RectI,
        p: ThemePalette,
    ) {
        self.refresh_mcp_sessions_cache(false);
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let now = self.mcp_sessions_ui.cached_at_epoch;

        if self
            .mcp_sessions_ui
            .confirm_revoke
            .is_some_and(|(_, at)| at.elapsed() > REVOKE_CONFIRM_WINDOW)
        {
            self.mcp_sessions_ui.confirm_revoke = None;
        }
        let confirm_handle = self.mcp_sessions_ui.confirm_revoke.map(|(h, _)| h);

        if self.mcp_sessions_ui.cached_sessions.is_empty() {
            self.mcp_log_max_scroll = 0;
            self.mcp_log_scroll = 0;
            self.draw_text_clipped(
                self.font_small,
                self.tr(
                    "Chưa có phiên MCP nào đang được lưu.",
                    "No MCP sessions recorded yet.",
                    "当前没有已记录的 MCP 会话。",
                ),
                x0,
                list_clip.y + sc.dp(8),
                p.ink_muted,
                list_clip,
            );
            return;
        }

        let row_h = sc.dp(34);
        let total_h = (self.mcp_sessions_ui.cached_sessions.len() as i32) * row_h;
        self.mcp_log_max_scroll = (total_h - list_clip.h).max(0);
        self.mcp_log_scroll = self.mcp_log_scroll.clamp(0, self.mcp_log_max_scroll);
        let rpad = if self.mcp_log_max_scroll > 0 { sc.dp(12) } else { 0 };
        let mut ry = list_clip.y - self.mcp_log_scroll;
        let len = self.mcp_sessions_ui.cached_sessions.len();

        for i in 0..len {
            let fully_visible = ry >= list_clip.y && ry + row_h <= list_clip.y + list_clip.h;
            if fully_visible {
                let (dot_col, confirming, btn_lbl, line1, line2, handle) = {
                    let s = &self.mcp_sessions_ui.cached_sessions[i];
                    let dot_col = match s.status {
                        McpSessionStatus::Active => p.status_ok,
                        McpSessionStatus::Idle => p.status_warn,
                        McpSessionStatus::Dead => p.ink_muted,
                    };
                    let status_txt = match s.status {
                        McpSessionStatus::Active => self.tr("Live", "Live", "在线"),
                        McpSessionStatus::Idle => self.tr("Idle", "Idle", "空闲"),
                        McpSessionStatus::Dead => self.tr("Dead", "Dead", "失效"),
                    };
                    let confirming = confirm_handle == Some(s.session_handle);
                    let btn_lbl = if confirming {
                        self.tr("Ngắt?", "Stop?", "断开?")
                    } else {
                        self.tr("Ngắt", "Revoke", "断开")
                    };
                    let route_lbl = if s.via_funnel { "Funnel" } else { "Local" };
                    let age = format_relative_age((now - s.last_seen).round() as i64);
                    let sse_tag = if s.live_sse_count > 0 {
                        format!(" · SSE {}", s.live_sse_count)
                    } else {
                        String::new()
                    };
                    let line1 = format!("{} · {} · {route_lbl}{sse_tag}", s.client_label, status_txt);
                    let tool_part = if s.last_tool.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", s.last_tool)
                    };
                    let line2 = format!("{} · {} calls · {age}{tool_part}", s.masked_id, s.call_count);
                    (dot_col, confirming, btn_lbl, line1, line2, s.session_handle)
                };
                let btn_w = sc.dp(56);
                let btn_h = sc.dp(22);
                let btn_r = RectI::new(
                    card.x + card.w - btn_w - sc.dp(14) - rpad,
                    ry + (row_h - btn_h) / 2,
                    btn_w,
                    btn_h,
                );
                let dot_x = (x0 + sc.dp(4)) as f32;
                let dot_y = (ry + row_h / 2) as f32;
                self.with_pm(|pm| fill_circle(pm, dot_x, dot_y, sc.dpf(3.5), dot_col));

                let text_x = x0 + sc.dp(13);
                let text_w = (btn_r.x - text_x - sc.dp(8)).max(cw / 3);
                let t1 = self.truncate(self.font_small, &line1, text_w);
                let t2 = self.truncate(self.font_mono, &line2, text_w);
                self.draw_text_clipped(self.font_small, &t1, text_x, ry + sc.dp(2), p.ink_primary, list_clip);
                self.draw_text_clipped(self.font_mono, &t2, text_x, ry + sc.dp(18), p.ink_muted, list_clip);

                let tone = if confirming { BtnTone::StopAction } else { BtnTone::Secondary };
                self.draw_pill_btn(&btn_r, btn_lbl, tone, None);
                if handle > 0 {
                    self.zone(btn_r, HitCmd::RevokeMcpSession(handle));
                }
            }
            ry += row_h;
        }
        self.draw_scrollbar(
            ScrollTarget::McpLogs,
            list_clip,
            self.mcp_log_scroll,
            self.mcp_log_max_scroll,
            list_clip.h,
        );
    }

    pub(in crate::ui::studio) fn handle_set_mcp_log_subtab(&mut self, show_sessions: bool) {
        self.mcp_sessions_ui.show_sessions = show_sessions;
        self.mcp_sessions_ui.confirm_revoke = None;
        self.mcp_log_scroll = 0;
        self.mcp_log_max_scroll = 0;
        if show_sessions {
            self.refresh_mcp_sessions_cache(true);
        }
    }

    pub(in crate::ui::studio) fn handle_refresh_mcp_sessions(&mut self) {
        self.mcp_sessions_ui.confirm_revoke = None;
        self.refresh_mcp_sessions_cache(true);
    }

    pub(in crate::ui::studio) fn handle_prune_dead_mcp_sessions(&mut self) {
        let removed = self.mcp.prune_dead_sessions();
        self.mcp_sessions_ui.confirm_revoke = None;
        self.refresh_mcp_sessions_cache(true);
        let msg = match self.lang_code() {
            "en" => format!("Pruned {removed} dead MCP sessions."),
            "zh" => format!("已清理 {removed} 个失效 MCP 会话。"),
            _ => format!("Đã dọn {removed} phiên MCP chết."),
        };
        self.set_banner(msg, true);
    }

    pub(in crate::ui::studio) fn handle_revoke_mcp_session(&mut self, handle: u64) {
        let confirmed = self
            .mcp_sessions_ui
            .confirm_revoke
            .is_some_and(|(h, at)| h == handle && at.elapsed() <= REVOKE_CONFIRM_WINDOW);
        if !confirmed {
            self.mcp_sessions_ui.confirm_revoke = Some((handle, Instant::now()));
            return;
        }
        self.mcp_sessions_ui.confirm_revoke = None;
        let ok = self.mcp.revoke_session_by_handle(handle);
        self.refresh_mcp_sessions_cache(true);
        if ok {
            self.set_banner(
                self.tr(
                    "Đã ngắt & thu hồi phiên MCP!",
                    "Revoked MCP session!",
                    "已断开并撤销 MCP 会话！",
                ),
                true,
            );
        } else {
            self.set_banner(
                self.tr(
                    "Phiên đã không còn tồn tại.",
                    "Session is no longer active.",
                    "会话已不存在。",
                ),
                false,
            );
        }
    }
}
