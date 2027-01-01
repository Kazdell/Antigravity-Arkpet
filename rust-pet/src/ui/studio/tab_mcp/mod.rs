use crate::core::desktop_control::SessionState;
use crate::platform::gfx::{
    draw_divider_1px, fill_circle, fill_rr_border, RectI,
};
use crate::ui::icons::IconKind;
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

use super::widgets::BtnTone;
use super::{HitCmd, StudioTab, StudioWindow};

pub(in crate::ui::studio) mod diag_inspector;
mod dive_and_logs;
pub(in crate::ui::studio) mod sessions;
mod tunnel;
mod wizard;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum McpSetupCmd {
    SetGuideTrack(u8),
    InstallIde(crate::core::assistant::mcp_setup::IdeTarget),
    CopyAiSetupPrompt,
    CopyPostConnectPrompt,
    SetDetailSubtab(u8),
    SetLogsSourceTab(u8),
    SetToolVerdictFilter(u8),
    SelectDiagIdx(usize),
    StepDiag(i8),
    SelectToolLogIdx(usize),
    CopySelectedDiag,
    CopySelectedToolLog,
    #[allow(dead_code)]
    SetLogLevelFilter(u8),
    ClearLogsDisplay,
    ToggleTokenReveal,
    ToggleConfigExpanded,
    SelectWizardPath(u8),
    ApplyPolicyPreset(u8),
    RequestDestructiveConfirm(u8),
    ConfirmDestructive,
    CancelDestructive,
}

fn shorten_relay_url(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    if without_scheme.len() <= 38 {
        return without_scheme.to_string();
    }
    if let Some((host, rest)) = without_scheme.split_once('/') {
        let short_host = host.split('.').next().unwrap_or(host);
        let tail = if rest.len() > 22 {
            format!("{}...{}", &rest[..10], &rest[rest.len().saturating_sub(8)..])
        } else {
            rest.to_string()
        };
        return format!("{short_host}.../{tail}");
    }
    format!("{}...", &without_scheme[..35])
}

pub(in crate::ui::studio) fn build_ai_setup_prompt(exe_path: &str) -> String {
    format!(
        "Configure Antigravity Pet Assistant MCP on this Windows machine using the built-in CLI (always pass --out because the binary is a GUI subsystem app):\n\
1. Run: \"{exe_path}\" mcp status --out %TEMP%\\arkpet_mcp_status.json and read %TEMP%\\arkpet_mcp_status.json.\n\
2. Install for my IDE: \"{exe_path}\" mcp install cursor --out %TEMP%\\arkpet_mcp_install.json (or claude / vscode / antigravity).\n\
3. Read the output JSON to confirm success and report the config path."
    )
}

pub(in crate::ui::studio) fn build_post_connect_prompt() -> String {
    "You are now connected to Antigravity Pet Assistant MCP via ArkPet Relay. First call mcp_search(query=\"\") to inspect available namespaces, then call mcp_execute with a read-only check to confirm the connection is active.".to_string()
}

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_tab_mcp(&mut self, content: RectI) {
        let p = self.palette();
        let sc = self.dpi_scale;
        let clip = RectI::new(
            content.x + sc.dp(18),
            content.y + sc.dp(12),
            content.w - sc.dp(36),
            content.h - sc.dp(24),
        );
        let col_gap = sc.dp(12);
        let card_gap = sc.dp(10);
        let hero_h = sc.dp(42);
        let hero_card = RectI::new(clip.x, clip.y, clip.w, hero_h);
        let body_y = clip.y + hero_h + card_gap;
        let body_h = (clip.h - hero_h - card_gap).max(sc.dp(240));
        // U3.1: Raycast Master-Detail 2-column layout (Master 240–280dp, Detail = remainder)
        let master_w = ((clip.w * 28) / 100).clamp(sc.dp(240), sc.dp(280));
        let detail_w = (clip.w - col_gap - master_w).max(sc.dp(280));
        let ctl_h = if self.settings.desktop_control_enabled || self.desktop_session_active() {
            sc.dp(150)
        } else {
            sc.dp(88)
        };
        let (master_h, ctl_h) = compute_mcp_left_col_heights(body_h, card_gap, sc.dp(210), ctl_h, sc.dp(84), sc.dp(160));
        let master_card = RectI::new(clip.x, body_y, master_w, master_h);
        let ctl_card = RectI::new(clip.x, body_y + master_h + card_gap, master_w, ctl_h);
        let detail_card = RectI::new(clip.x + master_w + col_gap, body_y, detail_w, body_h);

        let mcp_st = self.mcp.status_json();
        let diags = crate::core::diagnostic_logs();
        let surf_bg = p.bg_surface(self.mica_active());
        self.with_pm(|pm| {
            let rad = sc.dpf(RAD_CARD);
            for card in [hero_card, master_card, ctl_card, detail_card] {
                fill_rr_border(
                    pm,
                    (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                    rad,
                    surf_bg,
                    p.border_subtle,
                );
            }
        });

        self.draw_mcp_hero_strip(hero_card, &mcp_st, p);
        self.draw_mcp_master_col(master_card, &mcp_st, p);
        self.draw_mcp_desktop_ctl_card(ctl_card, p);

        // Detail pane header + 4 sub-tabs (Tổng quan / Tools / Live Logs / Cấu hình)
        let pad = sc.dp(12);
        let mut dy = detail_card.y + pad;
        let sub = self.mcp_sessions_ui.detail_subtab.min(3);
        let subtabs = [
            (0u8, self.tr("Tổng quan", "Overview", "概览")),
            (1u8, "Tools"),
            (2u8, self.tr("Live Logs", "Live Logs", "实时日志")),
            (3u8, self.tr("Cấu hình", "Config", "配置")),
        ];
        let mut sx = detail_card.x + pad;
        for (idx, lbl) in subtabs {
            let bw = self.measure(self.font_small, lbl).0 + sc.dp(18);
            let r = RectI::new(sx, dy, bw, sc.dp(26));
            let tone = if sub == idx { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn_clipped(&r, lbl, tone, None, Some(detail_card));
            self.zone(r, HitCmd::McpSetup(McpSetupCmd::SetDetailSubtab(idx)));
            sx += bw + sc.dp(6);
        }
        dy += sc.dp(34);
        let inner_w = detail_card.w - pad * 2;
        let confirm_h = self.draw_mcp_destructive_confirm_bar(
            RectI::new(detail_card.x + pad, dy, inner_w, sc.dp(40)),
            p,
        );
        dy += confirm_h;
        let body_area = RectI::new(
            detail_card.x + pad,
            dy,
            inner_w,
            (detail_card.y + detail_card.h - pad - dy).max(sc.dp(100)),
        );
        match sub {
            0 => self.draw_mcp_overview_subtab(body_area, &mcp_st, p),
            1 => self.draw_mcp_tools_subtab(body_area, p),
            2 => self.draw_mcp_live_logs_subtab(body_area, &diags, p),
            _ => self.draw_mcp_config_subtab(body_area, &mcp_st, p),
        }
    }

    fn draw_mcp_hero_strip(&mut self, card: RectI, mcp_st: &serde_json::Value, p: ThemePalette) {
        let sc = self.dpi_scale;
        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tun = mcp_st.get("tunnel");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let pref_prov = tun.and_then(|t| t.get("preferredProvider")).and_then(|v| v.as_str()).unwrap_or("tailscale");
        let has_tunnel_url = !tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("").is_empty();
        let t_has_err = !tun.and_then(|t| t.get("error")).and_then(|v| v.as_str()).unwrap_or("").is_empty();
        let t_active = matches!(t_state, "running" | "starting" | "reconnecting");

        let bh = sc.dp(26);
        let by = card.y + (card.h - bh) / 2;
        let (cta_lbl, cta_cmd, cta_icon) = if !running {
            (self.tr("Bật MCP Server", "Start MCP Server", "开启 MCP"), HitCmd::ToggleMcp, None)
        } else if has_tunnel_url {
            (self.tr("Copy HTTPS URL", "Copy HTTPS URL", "复制 HTTPS"), HitCmd::CopyMcpUrl, Some(IconKind::Copy))
        } else {
            (self.tr("Copy Config JSON", "Copy Config JSON", "复制配置 JSON"), HitCmd::CopyMcpConfig, Some(IconKind::Copy))
        };
        let cta_w = (self.measure(self.font_badge, cta_lbl).0 + sc.dp(28)).clamp(sc.dp(110), sc.dp(148));
        let cta_r = RectI::new(card.x + card.w - sc.dp(12) - cta_w, by, cta_w, bh);
        let rec_lbl = self.tr("Tạo lại kết nối", "Reconnect", "重建连接");
        let rec_w = (self.measure(self.font_badge, rec_lbl).0 + sc.dp(18)).clamp(sc.dp(88), sc.dp(122));
        let rec_r = RectI::new(cta_r.x - sc.dp(6) - rec_w, by, rec_w, bh);
        self.draw_pill_btn_clipped(&rec_r, rec_lbl, BtnTone::AccentOutline, None, Some(card));
        self.draw_pill_btn_clipped(&cta_r, cta_lbl, BtnTone::PrimaryCta, cta_icon, Some(card));
        self.zone(rec_r, HitCmd::ReconnectAndRecoverMcp);
        self.zone(cta_r, cta_cmd);

        let left_lim = rec_r.x - sc.dp(10);
        let mut nx = card.x + sc.dp(12);
        let nh = sc.dp(24);
        let ny = card.y + (card.h - nh) / 2;

        let pub_down = Self::is_public_funnel_down(mcp_st);
        let mcp_dot = if running { p.status_ok } else { p.ink_muted };
        let tun_dot = if pub_down || t_has_err || t_state == "error" { p.status_danger } else if t_state == "running" { p.status_ok } else if t_active { p.status_warn } else { p.ink_muted };
        let prov_name = match pref_prov {
            "relay" => "ArkPet Relay",
            "cloudflared" => "Cloudflare",
            _ => "Tailscale",
        };
        let tun_st = if pub_down { "Public DOWN" } else if t_state == "running" { "HTTPS" } else if t_active { "..." } else { self.tr("Tắt", "Off", "关") };
        let (ctl_dot, ctl_txt) = match self.desktop_ctl.as_ref().map(|c| c.status().state) {
            Some(SessionState::Running) => (p.status_ok, self.tr("Đang chạy", "Running", "运行中")),
            Some(SessionState::Paused | SessionState::Reviewing) => (p.status_warn, self.tr("Tạm dừng", "Paused", "已暂停")),
            _ => (p.ink_muted, self.tr("Sẵn sàng", "Ready", "就绪")),
        };

        let nodes = [
            (mcp_dot, format!("MCP :{port}")),
            (tun_dot, format!("{prov_name} · {tun_st}")),
            (ctl_dot, format!("Desktop: {ctl_txt}")),
        ];
        for (idx, (dot, label)) in nodes.iter().enumerate() {
            if idx > 0 {
                let arr_w = sc.dp(14);
                if nx + arr_w + sc.dp(60) > left_lim {
                    break;
                }
                let (_, ah) = self.measure(self.font_badge, "→");
                self.draw_text_clipped(self.font_badge, "→", nx + sc.dp(2), ny + (nh - ah) / 2, p.ink_muted, card);
                nx += arr_w;
            }
            let (lw, lh) = self.measure(self.font_badge, label);
            let nw = (lw + sc.dp(22)).min((left_lim - nx).max(0));
            if nw < sc.dp(56) {
                break;
            }
            let nr = RectI::new(nx, ny, nw, nh);
            self.with_pm(|pm| {
                fill_rr_border(pm, (nr.x as f32, nr.y as f32, nr.w as f32, nr.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
                fill_circle(pm, (nr.x + sc.dp(9)) as f32, nr.y as f32 + nr.h as f32 * 0.5, sc.dpf(3.0), *dot);
            });
            let tr = self.truncate(self.font_badge, label, (nw - sc.dp(20)).max(24));
            self.draw_text_clipped(self.font_badge, &tr, nr.x + sc.dp(16), nr.y + (nr.h - lh) / 2, p.ink_primary, nr);
            nx += nw + sc.dp(4);
        }
    }

    pub(in crate::ui::studio) fn draw_mcp_left_col(&mut self, col: RectI, mcp_st: &serde_json::Value, p: ThemePalette) {
        let sc = self.dpi_scale;
        let x0 = col.x + sc.dp(14);
        let cw = (col.w - sc.dp(28)).max(160);
        let mut y = col.y + sc.dp(12);

        self.draw_mcp_server_section(col, x0, cw, &mut y, mcp_st);
        self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), p.border_subtle));
        y += sc.dp(9);
        self.draw_mcp_tunnel_section(col, x0, cw, &mut y, mcp_st, p);

        // Compact Workspace link row
        let (ws_lbl, ws_ok) = match self.assistant.active_workspace() {
            Some(ws) => {
                let turbo = if ws.allow_workspace_write && ws.allow_workspace_shell {
                    self.tr("Auto-Run: ON", "Auto-Run: ON", "自动执行: 开")
                } else if ws.allow_workspace_write || ws.allow_workspace_shell {
                    self.tr("Auto-Run: Một phần", "Auto-Run: Partial", "自动执行: 部分")
                } else {
                    self.tr("Auto-Run: Hỏi duyệt", "Auto-Run: Prompt", "自动执行: 询问")
                };
                (format!("WS: {} · {turbo}", ws.name), ws.allow_workspace_write && ws.allow_workspace_shell)
            }
            None => (
                self.tr("Workspace: Chưa chọn · Mở Workspaces", "Workspace: None · Open Workspaces", "工作区：未选择").to_string(),
                false,
            ),
        };
        let foot_h = sc.dp(22);
        let foot_y = col.y + col.h - sc.dp(10) - foot_h;
        let ws_h = sc.dp(26);
        let ws_r = RectI::new(x0, y, cw, ws_h);
        if ws_r.y + ws_r.h <= foot_y - sc.dp(8) {
            let ws_tr = self.truncate(self.font_badge, &ws_lbl, cw - sc.dp(34));
            self.draw_pill_btn_clipped(&ws_r, &ws_tr, BtnTone::Secondary, Some(IconKind::FolderPlus), Some(col));
            if ws_ok {
                self.with_pm(|pm| fill_circle(pm, (ws_r.x + ws_r.w) as f32 - sc.dpf(10.0), ws_r.y as f32 + ws_r.h as f32 * 0.5, sc.dpf(3.0), p.status_ok));
            }
            self.zone(ws_r, HitCmd::Tab(StudioTab::Workspaces));
            y += ws_h + sc.dp(8);
        }

        // Two-Track Onboarding Drawer (always visible inline in Overview)
        let rem_h = (foot_y - sc.dp(8)) - y;
        if rem_h >= sc.dp(80) {
            let guide = RectI::new(x0, y, cw, rem_h.min(sc.dp(200)));
            self.draw_mcp_guide_box(guide, mcp_st, p);
        }

        // Meta footer pinned at bottom of Card 1
        if foot_y > col.y + sc.dp(40) {
            let div_y = (foot_y - sc.dp(6)) as f32;
            self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, div_y), ((x0 + cw) as f32, div_y), p.border_subtle));
            let rtt_ms = mcp_st.get("lastPublicProbeMs").and_then(|v| v.as_u64()).unwrap_or(0);
            let busy_w = mcp_st.get("busyWorkers").and_then(|v| v.as_u64()).unwrap_or(0);
            let pool_w = mcp_st.get("workerPoolSize").and_then(|v| v.as_u64()).unwrap_or(48);
            let fails_n = mcp_st.get("consecutivePublicFails").and_then(|v| v.as_u64()).unwrap_or(0);
            let oauth_n = self.assistant.oauth_connected_count();

            let mut rx = x0 + cw;
            if oauth_n > 0 {
                let rev_lbl = self.tr("Thu hồi OAuth", "Revoke OAuth", "撤销 OAuth");
                let rev_w = (self.measure(self.font_badge, rev_lbl).0 + sc.dp(14)).max(sc.dp(74));
                if rx - rev_w > x0 + sc.dp(60) {
                    let b_rev = RectI::new(rx - rev_w, foot_y, rev_w, foot_h);
                    self.draw_pill_btn_clipped(&b_rev, rev_lbl, BtnTone::StopAction, None, Some(col));
                    self.zone(b_rev, HitCmd::RevokeMcpOauth);
                    rx = b_rev.x - sc.dp(6);
                }
            }
            let meta = if fails_n > 0 {
                format!("RTT {rtt_ms}ms · W {busy_w}/{pool_w} · Fails {fails_n}")
            } else {
                format!("RTT {rtt_ms}ms · W {busy_w}/{pool_w} · OAuth {oauth_n}")
            };
            let m_tr = self.truncate(self.font_mono, &meta, (rx - x0 - sc.dp(4)).max(sc.dp(40)));
            let (_, mh) = self.measure(self.font_mono, &m_tr);
            self.draw_text_clipped(
                self.font_mono,
                &m_tr,
                x0,
                foot_y + (foot_h - mh) / 2,
                if fails_n > 0 { p.status_warn } else { p.ink_muted },
                col,
            );
        }
    }

    pub(in crate::ui::studio) fn draw_mcp_server_section(
        &mut self,
        col: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
        mcp_st: &serde_json::Value,
    ) {
        let p = self.palette();
        let sc = self.dpi_scale;
        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(2);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let sse_n = mcp_st.get("activeSseStreams").and_then(|v| v.as_u64()).unwrap_or(0);

        let tel_lbl = if sse_n > 0 {
            format!("{tool_count}t · {call_count} calls · {sse_n} SSE")
        } else {
            format!("Code Mode · {tool_count}t · {call_count}")
        };
        let (tw, th) = self.measure(self.font_badge, &tel_lbl);
        let pill_w = (tw + sc.dp(14)).min((cw / 2).max(sc.dp(84)));
        let pill_h = sc.dp(20);
        let pill_r = RectI::new(x0 + cw - pill_w, *y, pill_w, pill_h);
        let title_raw = self.tr("Kết nối & Đường hầm", "Connection & Tunnel", "连接与隧道");
        let title_max = (pill_r.x - x0 - sc.dp(8)).max(sc.dp(72));
        let title_tr = self.truncate(self.font_h2, title_raw, title_max);
        self.draw_text_clipped(self.font_h2, &title_tr, x0, *y, p.ink_primary, col);
        let (p_bg, p_brd, p_fg) = if running {
            (p.ok_soft_bg, p.border_subtle, p.status_ok)
        } else {
            (p.bg_base, p.border_subtle, p.ink_muted)
        };
        self.with_pm(|pm| {
            fill_rr_border(pm, (pill_r.x as f32, pill_r.y as f32, pill_r.w as f32, pill_r.h as f32), sc.dpf(RAD_CTRL), p_bg, p_brd);
        });
        let tel_tr = self.truncate(self.font_badge, &tel_lbl, pill_r.w - sc.dp(10));
        let (tw2, _) = self.measure(self.font_badge, &tel_tr);
        self.draw_text_clipped(self.font_badge, &tel_tr, pill_r.x + (pill_r.w - tw2).max(0) / 2, pill_r.y + (pill_h - th) / 2, p_fg, pill_r);
        *y += sc.dp(26);

        // Compact Endpoint Box with inline Start/Stop button
        let ep_h = sc.dp(30);
        let ep_r = RectI::new(x0, *y, cw, ep_h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (ep_r.x as f32, ep_r.y as f32, ep_r.w as f32, ep_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });
        let pwr_w = sc.dp(56);
        let pwr_h = sc.dp(22);
        let pwr_r = RectI::new(ep_r.x + ep_r.w - sc.dp(5) - pwr_w, ep_r.y + (ep_h - pwr_h) / 2, pwr_w, pwr_h);
        let (pwr_lbl, pwr_tone) = if running {
            (self.tr("Dừng", "Stop", "停止"), BtnTone::StopAction)
        } else {
            (self.tr("Bật", "Start", "开启"), BtnTone::Secondary)
        };
        self.draw_pill_btn_clipped(&pwr_r, pwr_lbl, pwr_tone, None, Some(col));
        if pwr_r.y + pwr_r.h <= col.y + col.h {
            self.zone(pwr_r, HitCmd::ToggleMcp);
        }
        let (ep_txt, ep_font, ep_col) = if running {
            (format!("http://127.0.0.1:{port}/mcp"), self.font_mono, p.status_ok)
        } else {
            (
                self.tr("Đang tắt · bấm Bật để nhận kết nối", "Stopped · click Start to connect", "已停止 · 点击开启").to_string(),
                self.font_small,
                p.ink_muted,
            )
        };
        let ep_max = (pwr_r.x - (ep_r.x + sc.dp(10)) - sc.dp(6)).max(sc.dp(48));
        let ep_tr = self.truncate(ep_font, &ep_txt, ep_max);
        let (_, eh) = self.measure(ep_font, &ep_tr);
        self.draw_text_clipped(ep_font, &ep_tr, ep_r.x + sc.dp(10), ep_r.y + (ep_h - eh) / 2, ep_col, ep_r);
        *y += ep_h + sc.dp(8);

        // Compact 3-button row: Config JSON | Copy Token | Rotate Token
        let bw3 = (cw - sc.dp(12)) / 3;
        let bh3 = sc.dp(26);
        let b_cfg = RectI::new(x0, *y, bw3, bh3);
        let b_tok = RectI::new(x0 + bw3 + sc.dp(6), *y, bw3, bh3);
        let b_rot = RectI::new(x0 + (bw3 + sc.dp(6)) * 2, *y, cw - (bw3 + sc.dp(6)) * 2, bh3);
        self.draw_pill_btn_clipped(&b_cfg, self.tr("Config JSON", "Config JSON", "配置 JSON"), BtnTone::Secondary, Some(IconKind::Copy), Some(col));
        self.draw_pill_btn_clipped(&b_tok, self.tr("Copy Token", "Copy Token", "复制令牌"), BtnTone::Secondary, Some(IconKind::Copy), Some(col));
        self.draw_pill_btn_clipped(&b_rot, self.tr("Đổi Token", "Rotate Token", "重置令牌"), BtnTone::Secondary, None, Some(col));
        if b_cfg.y + b_cfg.h <= col.y + col.h {
            self.zone(b_cfg, HitCmd::CopyMcpConfig);
            self.zone(b_tok, HitCmd::CopyMcpToken);
            self.zone(b_rot, HitCmd::RotateMcpToken);
        }
        *y += bh3 + sc.dp(10);
    }

    pub(in crate::ui::studio) fn draw_mcp_guide_box(&mut self, guide: RectI, mcp_st: &serde_json::Value, p: ThemePalette) {
        use crate::core::assistant::mcp_setup::{detect_installed_ides, IdeTarget};
        let sc = self.dpi_scale;
        if guide.h < sc.dp(56) {
            return;
        }
        self.with_pm(|pm| {
            fill_rr_border(pm, (guide.x as f32, guide.y as f32, guide.w as f32, guide.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });
        let gx = guide.x + sc.dp(10);
        let gw = (guide.w - sc.dp(20)).max(sc.dp(80));
        let track = self.layout_cache.mcp_guide_track();

        // Track selector row (Zero Colored Borders: bg_surface0 + border_subtle)
        let tab_h = sc.dp(22);
        let tab_y = guide.y + sc.dp(7);
        let half_w = (gw - sc.dp(4)) / 2;
        let t0_r = RectI::new(gx, tab_y, half_w, tab_h);
        let t1_r = RectI::new(gx + half_w + sc.dp(4), tab_y, gw - half_w - sc.dp(4), tab_h);
        self.draw_pill_btn_clipped(&t0_r, self.tr("1. Local IDE", "1. Local IDE", "1. 本地 IDE"), if track == 0 { BtnTone::SoftActive } else { BtnTone::Secondary }, None, Some(guide));
        self.draw_pill_btn_clipped(&t1_r, self.tr("2. Web AI", "2. Web AI", "2. 网页 AI"), if track == 1 { BtnTone::SoftActive } else { BtnTone::Secondary }, None, Some(guide));
        self.zone(t0_r, HitCmd::McpSetup(McpSetupCmd::SetGuideTrack(0)));
        self.zone(t1_r, HitCmd::McpSetup(McpSetupCmd::SetGuideTrack(1)));
        let mut sy = tab_y + tab_h + sc.dp(7);
        let lim_y = guide.y + guide.h - sc.dp(5);

        if track == 0 {
            if self.mcp_sessions_ui.cached_ides.is_none() {
                self.mcp_sessions_ui.cached_ides = Some(detect_installed_ides());
            }
            let detected_flags: [bool; 4] = {
                let rows = self.mcp_sessions_ui.cached_ides.as_deref().unwrap_or(&[]);
                std::array::from_fn(|i| {
                    rows.iter().any(|d| d.target == IdeTarget::ALL[i] && d.detected)
                })
            };
            let btn_h = sc.dp(24);
            let btn_gap = sc.dp(4);
            let bw = (gw - btn_gap * 3) / 4;
            if sy + btn_h <= lim_y {
                for (i, target) in IdeTarget::ALL.iter().enumerate() {
                    let bx = gx + (i as i32) * (bw + btn_gap);
                    let br = RectI::new(bx, sy, if i == 3 { gw - (bw + btn_gap) * 3 } else { bw }, btn_h);
                    let short = match target {
                        IdeTarget::Cursor => "Cursor",
                        IdeTarget::Claude => "Claude",
                        IdeTarget::VsCode => "VS Code",
                        IdeTarget::Antigravity => "Agy",
                    };
                    let has_cfg = detected_flags[i];
                    self.draw_pill_btn_clipped(&br, short, BtnTone::Secondary, None, Some(guide));
                    if has_cfg {
                        self.with_pm(|pm| fill_circle(pm, (br.x + sc.dp(7)) as f32, br.y as f32 + br.h as f32 * 0.5, sc.dpf(2.5), p.status_ok));
                    }
                    self.zone(br, HitCmd::McpSetup(McpSetupCmd::InstallIde(*target)));
                }
                sy += btn_h + sc.dp(6);
            }
            if sy + sc.dp(15) <= lim_y {
                let hint = self.tr("Bấm tên IDE để tự ghi config (.bak an toàn).", "Click an IDE to auto-write config (safe .bak).", "点击 IDE 自动写入配置（保留 .bak 备份）。");
                let tr = self.truncate(self.font_small, hint, gw);
                self.draw_text_clipped(self.font_small, &tr, gx, sy, p.ink_muted, guide);
                sy += sc.dp(17);
            }
            let pr_h = sc.dp(24);
            if sy + pr_h <= lim_y {
                let pr_r = RectI::new(gx, sy, gw, pr_h);
                self.draw_pill_btn_clipped(&pr_r, self.tr("Copy Prompt cài qua AI Agent", "Copy AI Agent Setup Prompt", "复制 AI Agent 配置提示词"), BtnTone::Secondary, Some(IconKind::Copy), Some(guide));
                self.zone(pr_r, HitCmd::McpSetup(McpSetupCmd::CopyAiSetupPrompt));
            }
        } else {
            let row_h = sc.dp(22);
            if sy + row_h <= lim_y {
                let b_rst_w = sc.dp(58);
                let b_pst_w = sc.dp(60);
                let b_rst = RectI::new(gx + gw - b_rst_w, sy, b_rst_w, row_h);
                let b_pst = RectI::new(b_rst.x - sc.dp(4) - b_pst_w, sy, b_pst_w, row_h);
                self.draw_pill_btn_clipped(&b_pst, self.tr("Dán URL", "Paste", "粘贴"), BtnTone::Secondary, None, Some(guide));
                self.draw_pill_btn_clipped(&b_rst, self.tr("Mặc định", "Reset", "重置"), BtnTone::Secondary, None, Some(guide));
                self.zone(b_pst, HitCmd::PasteRelayUrl);
                self.zone(b_rst, HitCmd::ResetRelayUrl);
                let r_url = self.assistant.get_relay_url();
                let r_lbl = if r_url.is_empty() { "Relay: (default)".to_string() } else { format!("Relay: {}", shorten_relay_url(&r_url)) };
                let r_tr = self.truncate(self.font_mono, &r_lbl, (b_pst.x - gx - sc.dp(6)).max(sc.dp(48)));
                self.draw_text_clipped(self.font_mono, &r_tr, gx, sy + sc.dp(4), p.ink_muted, guide);
                sy += row_h + sc.dp(5);
            }
            if sy + row_h <= lim_y {
                let (eff_url, _) = Self::effective_mcp_url(mcp_st);
                let short_url = shorten_relay_url(&eff_url);
                let b2_w = sc.dp(82);
                let b1_w = sc.dp(66);
                let b2 = RectI::new(gx + gw - b2_w, sy, b2_w, row_h);
                let b1 = RectI::new(b2.x - sc.dp(4) - b1_w, sy, b1_w, row_h);
                self.draw_pill_btn_clipped(&b1, self.tr("Copy URL", "Copy URL", "复制 URL"), BtnTone::Secondary, Some(IconKind::Copy), Some(guide));
                self.draw_pill_btn_clipped(&b2, self.tr("Copy Prompt", "Copy Prompt", "复制提示"), BtnTone::Secondary, Some(IconKind::Copy), Some(guide));
                self.zone(b1, HitCmd::CopyMcpUrl);
                self.zone(b2, HitCmd::McpSetup(McpSetupCmd::CopyPostConnectPrompt));
                let u_tr = self.truncate(self.font_mono, &short_url, (b1.x - gx - sc.dp(6)).max(sc.dp(44)));
                self.draw_text_clipped(self.font_mono, &u_tr, gx, sy + sc.dp(4), p.ink_muted, guide);
                sy += row_h + sc.dp(5);
            }
            let steps = [
                self.tr("1. Bật ArkPet Relay ở trên (URL HTTPS cố định).", "1. Enable ArkPet Relay above (fixed HTTPS URL).", "1. 开启上方 ArkPet Relay（固定 HTTPS URL）。"),
                self.tr("2. Copy URL dán vào Custom Connector (OAuth tự động).", "2. Paste URL into Web AI Custom Connector (auto OAuth).", "2. 复制 URL 粘贴到网页 AI 自定义连接器。"),
                self.tr("3. Dán Prompt kiểm tra vào chat đầu tiên.", "3. Paste Post-Connect Prompt in your first chat.", "3. 在首条对话粘贴验证提示词。"),
            ];
            for line in steps {
                if sy + sc.dp(15) > lim_y {
                    break;
                }
                let tr = self.truncate(self.font_small, line, gw);
                self.draw_text_clipped(self.font_small, &tr, gx, sy, p.ink_secondary, guide);
                sy += sc.dp(16);
            }
        }
    }

    #[allow(dead_code)]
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

fn compute_mcp_left_col_heights(
    clip_h: i32,
    card_gap: i32,
    min_mcp_h: i32,
    desired_ctl_h: i32,
    min_ctl_h: i32,
    abs_min_mcp_h: i32,
) -> (i32, i32) {
    let ctl_h = desired_ctl_h.min((clip_h - min_mcp_h - card_gap).max(min_ctl_h));
    let mcp_h = (clip_h - ctl_h - card_gap).max(abs_min_mcp_h);
    (mcp_h, ctl_h)
}

#[cfg(test)]
mod layout_tests {
    use super::compute_mcp_left_col_heights;

    #[test]
    fn test_left_col_height_budget_hides_guide_and_prevents_overlap() {
        let clip_h = 560;
        let gap = 12;
        let (mcp_exp, ctl_exp) = compute_mcp_left_col_heights(clip_h, gap, 368, 196, 96, 260);
        assert!(mcp_exp >= 368);
        assert!(ctl_exp >= 96);
        assert_eq!(mcp_exp + gap + ctl_exp, clip_h);

        let (mcp_col, ctl_col) = compute_mcp_left_col_heights(clip_h, gap, 368, 96, 96, 260);
        assert!(mcp_col >= 368);
        assert_eq!(ctl_col, 96);
        assert_eq!(mcp_col + gap + ctl_col, clip_h);
    }

    #[test]
    fn test_s2_two_track_prompts_and_url_shorten() {
        let sample = format!("{}://arkpet-relay.arkpet.workers.dev/u/AbCdEf1234567890XyZ/mcp", "https");
        let short = super::shorten_relay_url(&sample);
        assert!(short.len() < sample.len());
        assert!(short.starts_with("arkpet-relay..."));
        let ai_prompt = super::build_ai_setup_prompt("D:\\DesktopPet\\rust-pet.exe");
        assert!(ai_prompt.contains("mcp status --out"));
        assert!(ai_prompt.contains("mcp install"));
        let post_prompt = super::build_post_connect_prompt();
        assert!(post_prompt.contains("mcp_search"));
        assert!(post_prompt.contains("mcp_execute"));
    }
}
