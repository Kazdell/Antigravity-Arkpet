//! Studio MCP Tab — Active Sessions & Connection Manager sub-panel (Track C / v0.8.15-v0.8.16).
//!
//! - Uses `McpSessionsUiState` to keep `ui/studio/mod.rs` compact (`+1` field).
//! - Refreshes snapshot strictly on `status_seq` change, sub-tab switch, or manual Refresh
//!   (zero 1s `SetTimer` redraw storm).
//! - Uses opaque `session_handle: u64` + inline 2-click confirm (`Ngắt` -> `Ngắt?` within 3s)
//!   with `BtnTone::StopAction` and registers hit-zones only for rows fully inside `list_clip`.

use std::time::{Duration, Instant};

use crate::bridges::mcp_server::{
    build_session_display_name, format_relative_age, McpSessionSnapshot, McpSessionStatus,
};
use crate::core::assistant::now_epoch_f64;
use crate::platform::gfx::{draw_divider_1px, fill_circle, fill_rr, fill_rr_border, RectI};
use crate::ui::theme::{ThemePalette, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, ScrollTarget, StudioWindow};

const REVOKE_CONFIRM_WINDOW: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(in crate::ui::studio) struct McpSessionsUiState {
    pub(in crate::ui::studio) show_sessions: bool,
    pub(in crate::ui::studio) cached_seq: u64,
    pub(in crate::ui::studio) cached_at_epoch: f64,
    pub(in crate::ui::studio) cached_sessions: Vec<McpSessionSnapshot>,
    pub(in crate::ui::studio) cached_revoked_count: usize,
    pub(in crate::ui::studio) confirm_revoke: Option<(u64, Instant)>,
    pub(in crate::ui::studio) detail_subtab: u8,
    pub(in crate::ui::studio) logs_source_tab: u8,
    pub(in crate::ui::studio) tool_verdict_filter: u8,
    pub(in crate::ui::studio) selected_diag_idx: Option<usize>,
    pub(in crate::ui::studio) selected_tool_log_idx: Option<usize>,
    pub(in crate::ui::studio) diag_copied_until: Option<Instant>,
    pub(in crate::ui::studio) last_seen_diag_len: usize,
    pub(in crate::ui::studio) log_level_filter: u8,
    pub(in crate::ui::studio) logs_cleared_before_len: usize,
    pub(in crate::ui::studio) reveal_token: bool,
    pub(in crate::ui::studio) config_expanded: bool,
    pub(in crate::ui::studio) wizard_path: u8,
    pub(in crate::ui::studio) pending_destructive: Option<u8>,
    pub(in crate::ui::studio) cached_ides: Option<Vec<crate::core::assistant::mcp_setup::IdeDetectRow>>,
}

impl McpSessionsUiState {
    pub(in crate::ui::studio) fn session_status_counts(&self) -> (usize, usize, usize, usize) {
        let (mut active, mut idle, mut dead) = (0, 0, 0);
        for s in &self.cached_sessions {
            match s.status {
                McpSessionStatus::Active => active += 1,
                McpSessionStatus::Idle => idle += 1,
                McpSessionStatus::Dead => dead += 1,
            }
        }
        (active, idle, dead, self.cached_sessions.len())
    }
}

impl StudioWindow {
    pub(in crate::ui::studio) fn refresh_mcp_sessions_cache(&mut self, force: bool) {
        let seq = self.mcp.status_seq();
        if !force && self.mcp_sessions_ui.cached_seq == seq && self.mcp_sessions_ui.cached_at_epoch > 0.0 {
            return;
        }
        self.mcp_sessions_ui.cached_sessions = self.mcp.list_sessions();
        self.mcp_sessions_ui.cached_revoked_count = self.mcp.revoked_sessions_count();
        self.mcp_sessions_ui.cached_seq = seq;
        self.mcp_sessions_ui.cached_at_epoch = now_epoch_f64();
    }

    pub(in crate::ui::studio) fn draw_mcp_sessions_list(
        &mut self,
        card: RectI,
        mut list_clip: RectI,
        p: ThemePalette,
    ) {
        self.refresh_mcp_sessions_cache(false);
        let sc = self.dpi_scale;
        let x0 = card.x + sc.dp(14);
        let cw = (card.w - sc.dp(28)).max(160);
        let now = self.mcp_sessions_ui.cached_at_epoch;
        let (active_n, idle_n, dead_n, total_n) = self.mcp_sessions_ui.session_status_counts();

        // Summary header with total/status breakdown + Refresh / Prune actions.
        if list_clip.h > sc.dp(48) {
            let hdr_h = sc.dp(26);
            let hy = list_clip.y + sc.dp(1);
            let bh = sc.dp(22);
            let mut rx = card.x + card.w - sc.dp(14);
            let ref_w = sc.dp(62);
            let ref_r = RectI::new(rx - ref_w, hy, ref_w, bh);
            self.draw_pill_btn_clipped(&ref_r, self.tr("Làm mới", "Refresh", "刷新"), BtnTone::Secondary, None, Some(list_clip));
            self.zone(ref_r, HitCmd::RefreshMcpSessions);
            rx = ref_r.x - sc.dp(6);
            if dead_n > 0 {
                let prune_w = sc.dp(68);
                let prune_r = RectI::new(rx - prune_w, hy, prune_w, bh);
                self.draw_pill_btn_clipped(&prune_r, self.tr("Dọn chết", "Prune", "清理失效"), BtnTone::Secondary, None, Some(list_clip));
                self.zone(prune_r, HitCmd::PruneDeadMcpSessions);
                rx = prune_r.x - sc.dp(6);
            }
            let summary = match self.lang_code() {
                "en" => {
                    let tail = if dead_n > 0 { format!(" · {dead_n} Dead") } else { String::new() };
                    format!("Sessions: {total_n} total ({active_n} Live · {idle_n} Idle{tail})")
                }
                "zh" => {
                    let tail = if dead_n > 0 { format!(" · {dead_n} 失效") } else { String::new() };
                    format!("会话: 共 {total_n} ({active_n} 在线 · {idle_n} 空闲{tail})")
                }
                _ => {
                    let tail = if dead_n > 0 { format!(" · {dead_n} Dead") } else { String::new() };
                    format!("Phiên: {total_n} tổng ({active_n} Live · {idle_n} Idle{tail})")
                }
            };
            let s_tr = self.truncate(self.font_badge, &summary, (rx - x0 - sc.dp(4)).max(sc.dp(48)));
            let (_, sh) = self.measure(self.font_badge, &s_tr);
            self.draw_text_clipped(self.font_badge, &s_tr, x0, hy + (bh - sh) / 2, p.ink_secondary, list_clip);
            list_clip.y += hdr_h;
            list_clip.h = (list_clip.h - hdr_h).max(0);
        }

        // P2-2: Fixed recovery banner above `list_clip` so `total_h` & scrollbar stay 100% accurate.
        let revoked_n = self.mcp_sessions_ui.cached_revoked_count;
        if revoked_n > 0 && list_clip.h > sc.dp(44) {
            let banner_h = sc.dp(32);
            let banner_r = RectI::new(x0, list_clip.y, cw, banner_h - sc.dp(4));
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (banner_r.x as f32, banner_r.y as f32, banner_r.w as f32, banner_r.h as f32),
                    sc.dpf(RAD_CTRL),
                    p.warn_soft_bg,
                    p.border_subtle,
                );
            });
            let restore_lbl = self.tr("Khôi phục tất cả", "Restore All", "全部恢复");
            let rbtn_w = (self.measure(self.font_badge, restore_lbl).0 + sc.dp(16)).max(sc.dp(92));
            let rbtn_h = (banner_r.h - sc.dp(6)).max(sc.dp(18));
            let rbtn_r = RectI::new(banner_r.x + banner_r.w - rbtn_w - sc.dp(4), banner_r.y + (banner_r.h - rbtn_h) / 2, rbtn_w, rbtn_h);
            let msg = match self.lang_code() {
                "en" => format!("{revoked_n} revoked session(s)"),
                "zh" => format!("有 {revoked_n} 个已断开会话"),
                _ => format!("Có {revoked_n} phiên đã ngắt"),
            };
            let msg_tr = self.truncate(self.font_small, &msg, (rbtn_r.x - banner_r.x - sc.dp(14)).max(40));
            let (_, mh) = self.measure(self.font_small, &msg_tr);
            self.draw_text_clipped(self.font_small, &msg_tr, banner_r.x + sc.dp(10), banner_r.y + (banner_r.h - mh) / 2, p.status_warn, banner_r);
            self.draw_pill_btn_clipped(&rbtn_r, restore_lbl, BtnTone::SoftActive, None, Some(banner_r));
            if rbtn_r.y >= banner_r.y && rbtn_r.y + rbtn_r.h <= banner_r.y + banner_r.h {
                self.zone(rbtn_r, HitCmd::ClearRevokedMcpSessions);
            }

            list_clip.y += banner_h;
            list_clip.h = (list_clip.h - banner_h).max(0);
        }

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

        let row_h = sc.dp(38);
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
                    let age = format_relative_age((now - s.last_seen).round() as i64);
                    let sse_tag = if s.live_sse_count > 0 {
                        format!(" · SSE {}", s.live_sse_count)
                    } else {
                        String::new()
                    };
                    let display_name = build_session_display_name(
                        s.session_handle,
                        &s.client_label,
                        s.via_funnel,
                        s.via_relay,
                        &s.workspace_label,
                        self.lang_code(),
                    );
                    let line1 = format!("{display_name}{sse_tag}");
                    let tool_part = if s.last_tool.is_empty() {
                        String::new()
                    } else {
                        format!(" · {}", s.last_tool)
                    };
                    let line2 = format!("{status_txt} · {} calls · {age}{tool_part} · {}", s.call_count, s.masked_id);
                    (dot_col, confirming, btn_lbl, line1, line2, s.session_handle)
                };
                let row_r = RectI::new(list_clip.x + sc.dp(2), ry + sc.dp(1), list_clip.w - rpad - sc.dp(4), row_h - sc.dp(2));
                let hov = row_r.contains(self.hover_pt.0, self.hover_pt.1);
                let btn_w = sc.dp(58);
                let btn_h = sc.dp(24);
                let btn_r = RectI::new(
                    card.x + card.w - btn_w - sc.dp(14) - rpad,
                    ry + (row_h - btn_h) / 2,
                    btn_w,
                    btn_h,
                );
                let dot_x = (x0 + sc.dp(5)) as f32;
                let dot_y = (ry + row_h / 2) as f32;
                self.with_pm(|pm| {
                    if hov {
                        fill_rr(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CTRL), p.hover_row_bg);
                    }
                    fill_circle(pm, dot_x, dot_y, sc.dpf(3.5), dot_col);
                    if i + 1 < len {
                        let div_y = (ry + row_h - 1) as f32;
                        draw_divider_1px(pm, (x0 as f32, div_y), ((card.x + card.w - sc.dp(14) - rpad) as f32, div_y), p.border_subtle);
                    }
                });

                let text_x = x0 + sc.dp(15);
                let text_w = (btn_r.x - text_x - sc.dp(8)).max(cw / 3);
                let t1 = self.truncate(self.font_small, &line1, text_w);
                let t2 = self.truncate(self.font_mono, &line2, text_w);
                self.draw_text_clipped(self.font_small, &t1, text_x, ry + sc.dp(4), p.ink_primary, list_clip);
                self.draw_text_clipped(self.font_mono, &t2, text_x, ry + sc.dp(20), p.ink_muted, list_clip);

                let tone = if confirming { BtnTone::StopAction } else { BtnTone::Secondary };
                self.draw_pill_btn_clipped(&btn_r, btn_lbl, tone, None, Some(list_clip));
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
        self.invalidate();
    }

    pub(in crate::ui::studio) fn handle_refresh_mcp_sessions(&mut self) {
        self.mcp_sessions_ui.confirm_revoke = None;
        self.refresh_mcp_sessions_cache(true);
        self.invalidate();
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

    pub(in crate::ui::studio) fn handle_clear_revoked_mcp_sessions(&mut self) {
        let restored = self.mcp.clear_all_revoked_sessions();
        self.mcp_sessions_ui.confirm_revoke = None;
        self.refresh_mcp_sessions_cache(true);
        let msg = match self.lang_code() {
            "en" => format!("Restored {restored} revoked MCP session(s)."),
            "zh" => format!("已恢复 {restored} 个已断开的 MCP 会话。"),
            _ => format!("Đã khôi phục {restored} phiên MCP bị ngắt."),
        };
        self.set_banner(msg, true);
    }

    pub(in crate::ui::studio) fn handle_reconnect_and_recover_mcp(&mut self) {
        let (cleared, res) = self.mcp.reconnect_and_recover_mcp(true);
        self.mcp_sessions_ui.confirm_revoke = None;
        self.refresh_mcp_sessions_cache(true);
        let ok = res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let msg = if cleared > 0 {
            match self.lang_code() {
                "en" => format!("Reconnecting MCP & cleared {cleared} revoked session(s)..."),
                "zh" => format!("正在重建 MCP 连接并恢复 {cleared} 个已断开会话..."),
                _ => format!("Đang tạo lại kết nối MCP & khôi phục {cleared} phiên đã ngắt..."),
            }
        } else {
            self.tr(
                "Đang tạo lại kết nối MCP Tunnel...",
                "Reconnecting MCP Tunnel...",
                "正在重建 MCP 隧道连接...",
            )
            .to_string()
        };
        self.set_banner(msg, ok);
    }

    pub(in crate::ui::studio) fn handle_revoke_mcp_session(&mut self, handle: u64) {
        let confirmed = self
            .mcp_sessions_ui
            .confirm_revoke
            .is_some_and(|(h, at)| h == handle && at.elapsed() <= REVOKE_CONFIRM_WINDOW);
        if !confirmed {
            self.mcp_sessions_ui.confirm_revoke = Some((handle, Instant::now()));
            self.invalidate();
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

    /// U3.6: Sub-tab 4 — Configuration using SettingsCard & SettingsExpander + masked token (••••••) reveal toggle.
    pub(super) fn draw_mcp_config_subtab(&mut self, area: RectI, mcp_st: &serde_json::Value, p: ThemePalette) {
        use crate::ui::studio::widgets::SettingsCardSpec;
        use super::McpSetupCmd;
        use crate::ui::icons::IconKind;

        let sc = self.dpi_scale;
        let mut y = area.y + sc.dp(4);
        let card_h = sc.dp(50);

        // Card 1: Masked Bearer Token / Secret with temporary reveal toggle
        let raw_tok = mcp_st.get("token").and_then(|v| v.as_str()).unwrap_or("");
        let tok_disp = if raw_tok.is_empty() {
            self.tr("Chưa có token", "No token yet", "暂无令牌").to_string()
        } else if self.mcp_sessions_ui.reveal_token {
            raw_tok.to_string()
        } else {
            "••••••••••••".to_string()
        };
        let c1 = RectI::new(area.x, y, area.w, card_h);
        let tr1 = self.draw_settings_card(
            c1,
            &SettingsCardSpec {
                icon: Some(IconKind::Eye(self.mcp_sessions_ui.reveal_token)),
                title: self.tr("Bearer Token / Bí mật MCP", "MCP Bearer Token / Secret", "MCP 密钥令牌"),
                caption: Some(&tok_disp),
            },
            sc.dp(146),
        );
        let eye_lbl = if self.mcp_sessions_ui.reveal_token {
            self.tr("Ẩn", "Hide", "隐藏")
        } else {
            self.tr("Hiện", "Show", "显示")
        };
        let eye_r = RectI::new(tr1.x, tr1.y + sc.dp(12), sc.dp(52), sc.dp(26));
        let cp_r = RectI::new(eye_r.x + eye_r.w + sc.dp(6), tr1.y + sc.dp(12), sc.dp(88), sc.dp(26));
        self.draw_pill_btn_clipped(&eye_r, eye_lbl, BtnTone::Secondary, None, Some(c1));
        self.draw_pill_btn_clipped(&cp_r, self.tr("Copy Token", "Copy Token", "复制"), BtnTone::Secondary, Some(IconKind::Copy), Some(c1));
        self.zone(eye_r, HitCmd::McpSetup(McpSetupCmd::ToggleTokenReveal));
        self.zone(cp_r, HitCmd::CopyMcpToken);
        y += card_h + sc.dp(8);

        // Card 2: SettingsExpander for OAuth / Token Rotation & Advanced Sessions
        let exp_r = RectI::new(area.x, y, area.w, sc.dp(44));
        let expanded = self.mcp_sessions_ui.config_expanded;
        self.draw_settings_expander_header(
            exp_r,
            &SettingsCardSpec {
                icon: Some(IconKind::Sliders),
                title: self.tr("Phiên OAuth & Bảo mật nâng cao", "OAuth Sessions & Security", "OAuth 会话与安全"),
                caption: Some(self.tr("Xoay token, thu hồi OAuth, quản lý phiên kết nối", "Rotate token, revoke OAuth, manage sessions", "轮换令牌、撤销 OAuth 与会话管理")),
            },
            expanded,
            HitCmd::McpSetup(McpSetupCmd::ToggleConfigExpanded),
        );
        y += exp_r.h + sc.dp(8);

        if expanded {
            let act_r = RectI::new(area.x, y, area.w, sc.dp(30));
            let b1 = RectI::new(act_r.x, act_r.y, sc.dp(110), sc.dp(26));
            let b2 = RectI::new(b1.x + b1.w + sc.dp(8), act_r.y, sc.dp(126), sc.dp(26));
            let b3 = RectI::new(b2.x + b2.w + sc.dp(8), act_r.y, sc.dp(132), sc.dp(26));
            self.draw_pill_btn_clipped(&b1, self.tr("Xoay Token", "Rotate Token", "轮换令牌"), BtnTone::Secondary, None, Some(area));
            self.draw_pill_btn_clipped(&b2, self.tr("Thu hồi OAuth", "Revoke OAuth", "撤销 OAuth"), BtnTone::StopAction, None, Some(area));
            self.draw_pill_btn_clipped(&b3, self.tr("Cài đặt 2 luồng", "2-Track Guide", "双轨指南"), BtnTone::Secondary, None, Some(area));
            self.zone(b1, HitCmd::RotateMcpToken);
            self.zone(b2, HitCmd::McpSetup(McpSetupCmd::RequestDestructiveConfirm(1)));
            self.zone(b3, HitCmd::ToggleMcpGuide);
            y += sc.dp(34);
        }

        // Remaining height: Active Sessions list (reusing existing Track C panel)
        let rem_h = (area.y + area.h - y).max(sc.dp(80));
        let sc_r = RectI::new(area.x, y, area.w, rem_h);
        self.draw_mcp_sessions_list(sc_r, sc_r, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_snap(handle: u64, status: McpSessionStatus) -> McpSessionSnapshot {
        McpSessionSnapshot {
            session_handle: handle,
            masked_id: format!("pet_{handle}"),
            client_label: String::new(),
            workspace_label: String::new(),
            via_funnel: false,
            via_relay: false,
            status,
            created_at: 0.0,
            last_seen: 0.0,
            call_count: 0,
            last_tool: String::new(),
            live_sse_count: 0,
        }
    }

    #[test]
    fn session_status_counts_tracks_all_states_and_total() {
        let ui = McpSessionsUiState {
            cached_sessions: vec![
                mk_snap(1, McpSessionStatus::Active),
                mk_snap(2, McpSessionStatus::Active),
                mk_snap(3, McpSessionStatus::Idle),
                mk_snap(4, McpSessionStatus::Dead),
                mk_snap(5, McpSessionStatus::Dead),
            ],
            ..Default::default()
        };
        assert_eq!(ui.session_status_counts(), (2, 1, 2, 5));
    }
}
