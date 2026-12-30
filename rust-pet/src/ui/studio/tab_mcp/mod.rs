use crate::platform::gfx::{
    draw_divider_1px, draw_prts_panel, fill_circle, RectI,
};
use crate::ui::icons::IconKind;
use crate::ui::theme::{ThemePalette, RAD_CARD};

use super::widgets::BtnTone;
use super::{HitCmd, StudioTab, StudioWindow};

mod dive_and_logs;
pub(in crate::ui::studio) mod sessions;
mod tunnel;

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_tab_mcp(&mut self, content: RectI) {
        let p = self.palette();
        let sc = self.dpi_scale;
        let clip = RectI::new(
            content.x + sc.dp(18),
            content.y + sc.dp(12),
            content.w - sc.dp(36),
            content.h - sc.dp(28),
        );
        let col_gap = sc.dp(14);
        let left_w = (clip.w - col_gap) / 2;
        let right_w = clip.w - col_gap - left_w;
        let col_left = RectI::new(clip.x, clip.y, left_w, clip.h);
        let dive_expanded = self.settings.desktop_control_enabled || self.desktop_session_active();
        let ctl_h = if dive_expanded { sc.dp(196) } else { sc.dp(92) };
        let ctl_card = RectI::new(clip.x + left_w + col_gap, clip.y, right_w, ctl_h);
        let log_y = ctl_card.y + ctl_card.h + sc.dp(12);
        let log_card = RectI::new(
            ctl_card.x,
            log_y,
            right_w,
            (clip.y + clip.h - log_y).max(sc.dp(96)),
        );

        let mcp_st = self.mcp.status_json();
        let diags = crate::core::diagnostic_logs();
        let mcp_running = mcp_st
            .get("running")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| self.mcp.is_running());
        let has_diag = !diags.is_empty();
        let surf_bg = p.bg_surface(self.mica_active());
        let bars = [
            (col_left, if mcp_running { p.accent } else { p.border_control }),
            (ctl_card, if self.desktop_session_active() { p.accent } else { p.border_control }),
            (log_card, if has_diag { p.status_danger } else { p.border_control }),
        ];
        self.with_pm(|pm| {
            let rad = sc.dpf(RAD_CARD);
            for (card, bar) in bars {
                draw_prts_panel(
                    pm,
                    (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                    rad,
                    sc,
                    surf_bg,
                    p.border_subtle,
                    bar,
                );
            }
        });

        self.draw_mcp_left_col(col_left, &mcp_st, p);
        self.draw_mcp_desktop_ctl_card(ctl_card, p);
        self.draw_mcp_activity_card(log_card, &diags, p);
    }

    pub(in crate::ui::studio) fn draw_mcp_left_col(&mut self, col: RectI, mcp_st: &serde_json::Value, p: ThemePalette) {
        let sc = self.dpi_scale;
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(2);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let last_tool = mcp_st.get("lastTool").and_then(|v| v.as_str()).unwrap_or("");
        let tun = mcp_st.get("tunnel");
        let has_tunnel_url = !tun
            .and_then(|t| t.get("mcpUrl"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .is_empty();

        let x0 = col.x + sc.dp(16);
        let cw = (col.w - sc.dp(32)).max(160);
        let mut y = col.y + sc.dp(14);

        self.draw_mcp_server_section(col, x0, cw, &mut y, mcp_st, has_tunnel_url);
        self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), p.border_subtle));
        y += sc.dp(10);
        self.draw_mcp_tunnel_section(col, x0, cw, &mut y, mcp_st, p);

        let (ws_lbl, ws_tone) = match self.assistant.active_workspace() {
            Some(ws) => {
                let turbo = if ws.allow_workspace_write && ws.allow_workspace_shell {
                    self.tr("Auto-Run: ON", "Auto-Run: ON", "自动执行: 开")
                } else if ws.allow_workspace_write || ws.allow_workspace_shell {
                    self.tr("Auto-Run: Một phần", "Auto-Run: Partial", "自动执行: 部分")
                } else {
                    self.tr("Auto-Run: Hỏi duyệt", "Auto-Run: Prompt", "自动执行: 询问")
                };
                let lbl = format!("WS: {} · {turbo}", ws.name);
                let tone = if ws.allow_workspace_write && ws.allow_workspace_shell {
                    BtnTone::Secondary
                } else {
                    BtnTone::SoftActive
                };
                (lbl, tone)
            }
            None => (
                self.tr(
                    "Workspace: Chưa chọn · Mở Workspaces",
                    "Workspace: None · Open Workspaces",
                    "工作区：未选择 · 打开工作区",
                )
                .to_string(),
                BtnTone::Secondary,
            ),
        };
        let sy_gap = sc.dp(8);
        let ws_h = sc.dp(26);
        let ws_r = RectI::new(x0, y, cw, ws_h);
        let ws_tr = self.truncate(self.font_badge, &ws_lbl, cw - sc.dp(34));
        self.draw_pill_btn(&ws_r, &ws_tr, ws_tone, Some(IconKind::FolderPlus));
        if matches!(ws_tone, BtnTone::Secondary) && self.assistant.active_workspace().is_some() {
            self.with_pm(|pm| fill_circle(pm, (ws_r.x + ws_r.w) as f32 - sc.dpf(10.0), ws_r.y as f32 + ws_r.h as f32 * 0.5, sc.dpf(3.0), p.status_ok));
        }
        self.zone(ws_r, HitCmd::Tab(StudioTab::Workspaces));
        y += ws_h + sy_gap;

        let guide = RectI::new(x0, y, cw, (col.y + col.h - sc.dp(12)) - y);
        self.draw_mcp_guide_box(guide, mcp_st, tool_count, call_count, last_tool, p);
    }

    pub(in crate::ui::studio) fn draw_mcp_server_section(
        &mut self,
        col: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
        mcp_st: &serde_json::Value,
        has_tunnel_url: bool,
    ) {
        let p = self.palette();
        let sc = self.dpi_scale;
        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(2);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let sse_n = mcp_st.get("activeSseStreams").and_then(|v| v.as_u64()).unwrap_or(0);
        let passcode_set = mcp_st.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false);
        let oauth_n = self.assistant.oauth_connected_count();

        self.draw_text(
            self.font_h2,
            self.tr("MCP Server & Kết nối AI", "MCP Server & AI Connections", "MCP 服务器与 AI 连接"),
            x0,
            *y,
            p.ink_primary,
        );
        let tel_lbl = if sse_n > 0 {
            format!("Code Mode · {tool_count}t · {call_count} calls · {sse_n} SSE")
        } else {
            format!("Code Mode · {tool_count}t · {call_count} calls")
        };
        let (tw, _) = self.measure(self.font_mono, &tel_lbl);
        self.draw_text_clipped(
            self.font_mono,
            &tel_lbl,
            col.x + col.w - tw - sc.dp(16),
            *y + sc.dp(3),
            if running { p.status_ok } else { p.ink_muted },
            col,
        );
        *y += sc.dp(26);

        let (st_line, st_font) = if running {
            let s = match self.lang_code() {
                "en" => format!("Running · http://127.0.0.1:{port}/mcp"),
                "zh" => format!("运行中 · http://127.0.0.1:{port}/mcp"),
                _ => format!("Đang chạy · http://127.0.0.1:{port}/mcp"),
            };
            (s, self.font_mono)
        } else {
            (
                self.tr(
                    "Đang tắt · nhấn Bật MCP để nhận kết nối",
                    "Stopped · click Start MCP Server to connect",
                    "已停止 · 点击开启 MCP 服务器以连接",
                )
                .to_string(),
                self.font_small,
            )
        };
        let st_tr = self.truncate(st_font, &st_line, cw - sc.dp(16));
        self.with_pm(|pm| fill_circle(pm, x0 as f32 + sc.dpf(5.0), *y as f32 + sc.dpf(8.0), sc.dpf(3.5), if running { p.status_ok } else { p.ink_muted }));
        self.draw_text_clipped(st_font, &st_tr, x0 + sc.dp(14), *y, if running { p.status_ok } else { p.ink_secondary }, col);
        *y += sc.dp(22);

        let auth_kind = if passcode_set {
            self.tr("Passcode riêng", "Custom Passcode", "自定义口令")
        } else {
            "Bearer Token"
        };
        let rtt_ms = mcp_st.get("lastPublicProbeMs").and_then(|v| v.as_u64()).unwrap_or(0);
        let busy_w = mcp_st.get("busyWorkers").and_then(|v| v.as_u64()).unwrap_or(0);
        let pool_w = mcp_st.get("workerPoolSize").and_then(|v| v.as_u64()).unwrap_or(48);
        let sess_n = mcp_st.get("activeSessions").and_then(|v| v.as_u64()).unwrap_or(0);
        let fails_n = mcp_st.get("consecutivePublicFails").and_then(|v| v.as_u64()).unwrap_or(0);
        let self_test = mcp_st.get("lastSelfTest").and_then(|v| v.as_str()).unwrap_or("");
        let oauth_line = if !self_test.is_empty() {
            format!("RTT {rtt_ms}ms · W {busy_w}/{pool_w} · S {sess_n} · {self_test}")
        } else {
            format!("OAuth: {oauth_n} · {auth_kind} · RTT {rtt_ms}ms · W {busy_w}/{pool_w} · S {sess_n} · Fails {fails_n}")
        };
        let rev_lbl = self.tr("Thu hồi", "Revoke", "撤销");
        let rev_w = (self.measure(self.font_badge, rev_lbl).0 + sc.dp(22)).max(sc.dp(80));
        let oauth_max_w = if oauth_n > 0 { cw - rev_w - sc.dp(10) } else { cw };
        let oauth_tr = self.truncate(self.font_small, &oauth_line, oauth_max_w);
        self.draw_text_clipped(self.font_small, &oauth_tr, x0, *y, p.ink_muted, col);
        if oauth_n > 0 {
            let b_rev = RectI::new(x0 + cw - rev_w, *y - sc.dp(3), rev_w, sc.dp(24));
            self.draw_pill_btn(&b_rev, rev_lbl, BtnTone::StopAction, None);
            self.zone(b_rev, HitCmd::RevokeMcpOauth);
        }
        *y += sc.dp(28);

        let power_w = (cw * 46) / 100;
        let btn_h = sc.dp(30);
        let b_mcp = RectI::new(x0, *y, power_w, btn_h);
        let b_cfg = RectI::new(x0 + power_w + sc.dp(8), *y, cw - power_w - sc.dp(8), btn_h);
        let (mcp_btn_lbl, mcp_tone) = if running {
            (
                self.tr("Dừng Server", "Stop Server", "停止服务器"),
                BtnTone::StopAction,
            )
        } else {
            (
                self.tr("Bật MCP Server", "Start MCP Server", "开启 MCP 服务器"),
                BtnTone::PrimaryCta,
            )
        };
        self.draw_pill_btn(&b_mcp, mcp_btn_lbl, mcp_tone, None);
        self.draw_pill_btn(
            &b_cfg,
            self.tr("Copy Config JSON", "Copy Config JSON", "复制配置 JSON"),
            BtnTone::AccentOutline,
            Some(IconKind::Copy),
        );
        self.zone(b_mcp, HitCmd::ToggleMcp);
        self.zone(b_cfg, HitCmd::CopyMcpConfig);
        *y += sc.dp(38);

        let bw3 = (cw - sc.dp(12)) / 3;
        let bh3 = sc.dp(28);
        let b_url = RectI::new(x0, *y, bw3, bh3);
        let b_tok = RectI::new(x0 + bw3 + sc.dp(6), *y, bw3, bh3);
        let b_rot = RectI::new(x0 + (bw3 + sc.dp(6)) * 2, *y, cw - (bw3 + sc.dp(6)) * 2, bh3);
        let url_lbl = if has_tunnel_url {
            self.tr("Copy HTTPS", "Copy HTTPS", "复制 HTTPS")
        } else {
            self.tr("Copy URL", "Copy URL", "复制地址")
        };
        self.draw_pill_btn(&b_url, url_lbl, BtnTone::Secondary, Some(IconKind::Copy));
        self.draw_pill_btn(&b_tok, self.tr("Copy Token", "Copy Token", "复制令牌"), BtnTone::Secondary, Some(IconKind::Copy));
        self.draw_pill_btn(&b_rot, self.tr("Đổi Token", "Rotate Token", "重置令牌"), BtnTone::Secondary, None);
        self.zone(b_url, HitCmd::CopyMcpUrl);
        self.zone(b_tok, HitCmd::CopyMcpToken);
        self.zone(b_rot, HitCmd::RotateMcpToken);
        *y += sc.dp(38);
    }

    pub(in crate::ui::studio) fn draw_mcp_guide_box(
        &mut self,
        guide: RectI,
        mcp_st: &serde_json::Value,
        tool_count: u64,
        call_count: u64,
        last_tool: &str,
        p: ThemePalette,
    ) {
        let sc = self.dpi_scale;
        if guide.h < sc.dp(76) {
            return;
        }
        self.with_pm(|pm| {
            draw_divider_1px(pm, (guide.x as f32, guide.y as f32), ((guide.x + guide.w) as f32, guide.y as f32), p.border_subtle);
        });
        let gx = guide.x;
        let gw = guide.w;
        self.draw_text_clipped(self.font_badge, self.tr("HƯỚNG DẪN KẾT NỐI NHANH", "QUICK CONNECTION GUIDE", "快速连接指南"), gx, guide.y + sc.dp(9), p.ink_muted, guide);
        let steps = [
            self.tr("1. IDE / Desktop: Bật MCP -> Copy Config JSON dán vào config.", "1. IDE / Desktop: Start MCP -> Copy Config JSON into config.", "1. IDE / 桌面端：开启 MCP -> 复制配置 JSON 粘贴到配置。"),
            self.tr("2. Web AI (Gemini/Claude): Bật Tunnel -> Copy HTTPS URL.", "2. Web AI (Gemini/Claude): Start Tunnel -> Copy HTTPS URL.", "2. 网页 AI (Gemini/Claude)：开启隧道 -> 复制 HTTPS URL。"),
            self.tr("3. Điều khiển màn hình: Bật Desktop Control bên phải để AI thao tác.", "3. Screen control: Enable Desktop Control on the right to allow desktop actions.", "3. 屏幕控制：在右侧开启 Desktop Control 以允许桌面操作。"),
        ];
        let mut sy = guide.y + sc.dp(28);
        let foot_line_h = sc.dp(15);
        let foot = {
            let max_chats = mcp_st.get("maxConcurrentChats").and_then(|v| v.as_u64()).unwrap_or(5);
            let max_cmds = mcp_st.get("maxCmdsPerChatPerMin").and_then(|v| v.as_u64()).unwrap_or(360);
            let max_global = mcp_st.get("maxGlobalCmdsPerMin").and_then(|v| v.as_u64()).unwrap_or(1800);
            if !last_tool.is_empty() {
                match self.lang_code() {
                    "en" => format!("Latest: {last_tool} · {call_count} calls · {max_chats} chats × {max_cmds}/m (cap {max_global}/m)"),
                    "zh" => format!("最近: {last_tool} · {call_count} 次调用 · {max_chats} 会话 × {max_cmds}/分（上限 {max_global}/分）"),
                    _ => format!("Gần nhất: {last_tool} · {call_count} lượt gọi · {max_chats} chat × {max_cmds}/p (trần {max_global}/p)"),
                }
            } else {
                match self.lang_code() {
                    "en" => format!("Streamable HTTP 2025-06-18 · Max {max_chats} chats · {max_cmds}/m · cap {max_global}/m · {tool_count} tools"),
                    "zh" => format!("Streamable HTTP 2025-06-18 · 最多 {max_chats} 会话 · {max_cmds}/分 · 上限 {max_global}/分 · {tool_count} 工具"),
                    _ => format!("Streamable HTTP 2025-06-18 · Tối đa {max_chats} chat · {max_cmds}/p · trần {max_global}/p · {tool_count} tools"),
                }
            }
        };
        let foot_lines = self.wrap_text_lines(self.font_mono, &foot, gw, 2);
        let fl_cnt = foot_lines.len() as i32;
        let mut fy = guide.y + guide.h - sc.dp(4) - fl_cnt * foot_line_h;
        let step_limit = fy - sc.dp(8);
        for line in steps {
            let wrapped = self.wrap_text_lines(self.font_small, line, gw, 2);
            for wline in wrapped {
                if sy + sc.dp(16) > step_limit {
                    break;
                }
                self.draw_text_clipped(self.font_small, &wline, gx, sy, p.ink_secondary, guide);
                sy += sc.dp(17);
            }
        }
        self.with_pm(|pm| {
            draw_divider_1px(pm, (gx as f32, (fy - sc.dp(5)) as f32), ((gx + gw) as f32, (fy - sc.dp(5)) as f32), p.border_subtle);
        });
        for fl in foot_lines {
            self.draw_text_clipped(self.font_mono, &fl, gx, fy, p.ink_muted, guide);
            fy += foot_line_h;
        }
    }

    pub(in crate::ui::studio) fn wrap_text_lines(&self, font: windows_sys::Win32::Graphics::Gdi::HFONT, text: &str, max_w: i32, max_lines: usize) -> Vec<String> {
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in text.split_whitespace() {
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if self.measure(font, &cand).0 <= max_w {
                cur = cand;
            } else {
                if !cur.is_empty() {
                    lines.push(cur);
                    if lines.len() >= max_lines {
                        cur = String::new();
                        break;
                    }
                }
                cur = word.to_string();
            }
        }
        if !cur.is_empty() && lines.len() < max_lines {
            lines.push(cur);
        }
        if lines.is_empty() {
            lines.push(self.truncate(font, text, max_w));
        }
        lines
    }

}
