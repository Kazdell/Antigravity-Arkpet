use crate::core::desktop_control::SessionState;
use crate::platform::gfx::{
    draw_divider_1px, draw_prts_panel, fill_circle, fill_rr, fill_rr_border, RectI,
};
use crate::ui::icons::IconKind;
use crate::ui::theme::{
    ACCENT_PRTS, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_BTN_HOV, BG_INSET, BG_SURFACE, BORDER_SUBTLE,
    DANGER_BORDER, DANGER_SOFT_BG, ERR_FG, HAIRLINE, INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_FG,
    RAD_CARD, RAD_CTRL, STATUS_DANGER, WARN_FG,
};

use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioTab, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_tab_mcp(&mut self, content: RectI) {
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
        let ctl_h = sc.dp(196);
        let ctl_card = RectI::new(clip.x + left_w + col_gap, clip.y, right_w, ctl_h);
        let log_y = ctl_card.y + ctl_card.h + sc.dp(12);
        let log_card = RectI::new(
            ctl_card.x,
            log_y,
            right_w,
            (clip.y + clip.h - log_y).max(sc.dp(96)),
        );

        self.with_pm(|pm| {
            let rad = sc.dpf(RAD_CARD);
            for card in [col_left, ctl_card, log_card] {
                draw_prts_panel(
                    pm,
                    (card.x as f32, card.y as f32, card.w as f32, card.h as f32),
                    rad,
                    sc,
                    BG_SURFACE,
                    BORDER_SUBTLE,
                    ACCENT_PRTS,
                );
            }
        });

        self.draw_mcp_left_col(col_left);
        self.draw_mcp_desktop_ctl_card(ctl_card);
        self.draw_mcp_activity_card(log_card);
    }

    fn draw_mcp_left_col(&mut self, col: RectI) {
        let sc = self.dpi_scale;
        let mcp_st = self.mcp.status_json();
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(9);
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

        self.draw_mcp_server_section(col, x0, cw, &mut y, &mcp_st, has_tunnel_url);
        self.with_pm(|pm| draw_divider_1px(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), BORDER_SUBTLE));
        y += sc.dp(10);
        self.draw_mcp_tunnel_section(col, x0, cw, &mut y, tun);

        let compact_on = mcp_st.get("compactTools").and_then(|v| v.as_bool()).unwrap_or(false);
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
                    BtnTone::SoftSuccess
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
        let thin_lbl = if compact_on {
            self.tr("Thin Schema: 3", "Thin Schema: 3", "精简模式: 3")
        } else {
            self.tr("Full Schema", "Full Schema", "完整模式")
        };
        let thin_w = (self.measure(self.font_badge, thin_lbl).0 + sc.dp(24)).clamp(sc.dp(120), (cw * 40) / 100);
        let ws_w = (cw - thin_w - sc.dp(6)).max(sc.dp(120));
        let ws_h = sc.dp(26);
        let ws_r = RectI::new(x0, y, ws_w, ws_h);
        let thin_r = RectI::new(x0 + ws_w + sc.dp(6), y, cw - ws_w - sc.dp(6), ws_h);
        let ws_tr = self.truncate(self.font_badge, &ws_lbl, ws_w - sc.dp(28));
        self.draw_pill_btn(&ws_r, &ws_tr, ws_tone, Some(IconKind::FolderPlus));
        self.draw_pill_btn(
            &thin_r,
            thin_lbl,
            if compact_on { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
        );
        self.zone(ws_r, HitCmd::Tab(StudioTab::Workspaces));
        self.zone(thin_r, HitCmd::ToggleMcpCompact);
        y += ws_h + sy_gap;

        let guide = RectI::new(x0, y, cw, (col.y + col.h - sc.dp(12)) - y);
        self.draw_mcp_guide_box(guide, &mcp_st, tool_count, call_count, last_tool);
    }

    fn draw_mcp_server_section(
        &mut self,
        col: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
        mcp_st: &serde_json::Value,
        has_tunnel_url: bool,
    ) {
        let sc = self.dpi_scale;
        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(9);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let passcode_set = mcp_st.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false);
        let oauth_n = self.assistant.oauth_connected_count();

        self.draw_text(
            self.font_h2,
            self.tr("MCP Server & Kết nối AI", "MCP Server & AI Connections", "MCP 服务器与 AI 连接"),
            x0,
            *y,
            INK_PRIMARY,
        );
        let tel_lbl = format!("{tool_count} tools · {call_count} calls");
        let (tw, _) = self.measure(self.font_badge, &tel_lbl);
        self.draw_text_clipped(
            self.font_badge,
            &tel_lbl,
            col.x + col.w - tw - sc.dp(16),
            *y + sc.dp(2),
            if running { OK_FG } else { INK_MUTED },
            col,
        );
        *y += sc.dp(26);

        let st_line = if running {
            match self.lang_code() {
                "en" => format!("Running · http://127.0.0.1:{port}/mcp"),
                "zh" => format!("运行中 · http://127.0.0.1:{port}/mcp"),
                _ => format!("Đang chạy · http://127.0.0.1:{port}/mcp"),
            }
        } else {
            self.tr(
                "Đang tắt · nhấn Bật MCP để nhận kết nối",
                "Stopped · click Start MCP Server to connect",
                "已停止 · 点击开启 MCP 服务器以连接",
            )
            .to_string()
        };
        let st_tr = self.truncate(self.font_small, &st_line, cw - sc.dp(16));
        self.with_pm(|pm| fill_circle(pm, x0 as f32 + sc.dpf(5.0), *y as f32 + sc.dpf(8.0), sc.dpf(3.5), if running { OK_FG } else { INK_MUTED }));
        self.draw_text_clipped(self.font_small, &st_tr, x0 + sc.dp(14), *y, if running { OK_FG } else { INK_SECONDARY }, col);
        *y += sc.dp(22);

        let auth_kind = if passcode_set {
            self.tr("Passcode riêng", "Custom Passcode", "自定义口令")
        } else {
            "Bearer Token"
        };
        let oauth_line = format!("OAuth: {oauth_n} client · Auth: {auth_kind}");
        let rev_lbl = self.tr("Thu hồi", "Revoke", "撤销");
        let rev_w = (self.measure(self.font_badge, rev_lbl).0 + sc.dp(22)).max(sc.dp(80));
        let oauth_max_w = if oauth_n > 0 { cw - rev_w - sc.dp(10) } else { cw };
        let oauth_tr = self.truncate(self.font_small, &oauth_line, oauth_max_w);
        self.draw_text_clipped(self.font_small, &oauth_tr, x0, *y, INK_MUTED, col);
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

    fn tunnel_provider_status(
        lang: &str,
        pref_prov: &str,
        t_state: &str,
        prov_installed: bool,
        prov_logged_in: bool,
    ) -> (&'static str, [u8; 4]) {
        match (t_state, pref_prov) {
            ("running", "cloudflared") => (
                crate::core::i18n::tr(lang, "Cloudflare Quick Tunnel đang mở (URL tạm thời)", "Cloudflare Quick Tunnel active (temp URL)", "Cloudflare Quick Tunnel 已开启（临时网址）"),
                OK_FG,
            ),
            ("running", _) => (
                crate::core::i18n::tr(lang, "Tailscale Funnel đang mở (URL HTTPS cố định)", "Tailscale Funnel active (fixed HTTPS URL)", "Tailscale Funnel 已开启（固定 HTTPS）"),
                OK_FG,
            ),
            ("starting", _) => (
                crate::core::i18n::tr(lang, "Đang khởi tạo đường hầm HTTPS... vui lòng đợi", "Starting HTTPS tunnel... please wait", "正在启动 HTTPS 隧道... 请稍候"),
                ACCENT_SOFT_FG,
            ),
            (_, "tailscale") if !prov_installed => (
                crate::core::i18n::tr(lang, "Chưa cài Tailscale · Hãy chuyển sang Cloudflare", "Tailscale not installed · Switch to Cloudflare", "未安装 Tailscale · 请切换至 Cloudflare"),
                WARN_FG,
            ),
            (_, "tailscale") if !prov_logged_in => (
                crate::core::i18n::tr(lang, "Tailscale chưa Sign in · Mở app Tailscale hoặc chọn Cloudflare", "Tailscale not signed in · Sign in or use Cloudflare", "Tailscale 未登录 · 请登录或选用 Cloudflare"),
                WARN_FG,
            ),
            (_, "tailscale") => (
                crate::core::i18n::tr(lang, "Tailscale đã đăng nhập · Sẵn sàng bật Funnel", "Tailscale signed in · Ready for Funnel", "Tailscale 已登录 · 可开启 Funnel"),
                INK_SECONDARY,
            ),
            (_, _) if !prov_installed => (
                crate::core::i18n::tr(lang, "Chưa có cloudflared.exe · Cài cloudflared hoặc dùng Tailscale", "cloudflared.exe missing · Install it or use Tailscale", "缺少 cloudflared.exe · 请安装或改用 Tailscale"),
                WARN_FG,
            ),
            _ => (
                crate::core::i18n::tr(lang, "Cloudflare sẵn sàng · Không cần tài khoản", "Cloudflare ready · No account needed", "Cloudflare 就绪 · 无需账号"),
                INK_SECONDARY,
            ),
        }
    }

    fn draw_mcp_tunnel_section(
        &mut self,
        col: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
        tun: Option<&serde_json::Value>,
    ) {
        let pref_prov = tun.and_then(|t| t.get("preferredProvider")).and_then(|v| v.as_str()).unwrap_or("tailscale");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let t_active = matches!(t_state, "running" | "starting");
        let t_mcp_url = tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let t_err = tun.and_then(|t| t.get("error")).and_then(|v| v.as_str()).unwrap_or("");
        let enable_url = tun.and_then(|t| t.get("enableFunnelUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let prov_info = tun.and_then(|t| t.get("providers")).and_then(|p| p.get(pref_prov));
        let prov_installed = prov_info.and_then(|p| p.get("installed")).and_then(|v| v.as_bool()).unwrap_or(false);
        let prov_logged_in = prov_info.and_then(|p| p.get("loggedIn")).and_then(|v| v.as_bool()).unwrap_or(false);

        let sc = self.dpi_scale;
        self.draw_text_clipped(self.font_h2, "Public HTTPS Tunnel", x0, *y + sc.dp(2), INK_PRIMARY, col);
        let seg_w = sc.dp(176).min((cw - sc.dp(120)).max(sc.dp(120)));
        let seg_x = x0 + cw - seg_w;
        let seg_r = RectI::new(seg_x, *y - sc.dp(2), seg_w, sc.dp(25));
        self.with_pm(|pm| fill_rr_border(pm, (seg_r.x as f32, seg_r.y as f32, seg_r.w as f32, seg_r.h as f32), sc.dpf(RAD_CTRL), BG_INSET, BORDER_SUBTLE));
        let pw = (seg_w - sc.dp(6)) / 2;
        for (i, (pid, lbl)) in [("tailscale", "Tailscale"), ("cloudflared", "Cloudflare")].iter().enumerate() {
            let pr = RectI::new(seg_x + sc.dp(2) + i as i32 * (pw + sc.dp(2)), seg_r.y + sc.dp(2), pw, sc.dp(21));
            let active = pref_prov == *pid;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), if active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (ptw, pth) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, pr.x + (pr.w - ptw) / 2, pr.y + (pr.h - pth) / 2, if active { ACCENT_SOFT_FG } else { INK_SECONDARY }, col);
            self.zone(pr, HitCmd::SelectTunnelProvider(pid));
        }
        *y += sc.dp(30);

        let (prov_msg, prov_col) = Self::tunnel_provider_status(&self.settings.language, pref_prov, t_state, prov_installed, prov_logged_in);
        let prov_tr = self.truncate(self.font_small, prov_msg, cw);
        self.draw_text_clipped(self.font_small, &prov_tr, x0, *y, prov_col, col);
        *y += sc.dp(24);

        let tun_h = sc.dp(30);
        if !enable_url.is_empty() {
            let half = (cw - sc.dp(8)) / 2;
            let b_retry = RectI::new(x0, *y, half, tun_h);
            let b_link = RectI::new(x0 + half + sc.dp(8), *y, cw - half - sc.dp(8), tun_h);
            self.draw_pill_btn(&b_retry, self.tr("Thử bật lại", "Retry", "重试"), BtnTone::Secondary, None);
            self.draw_pill_btn(&b_link, self.tr("Mở link bật Funnel", "Enable Funnel Link", "打开 Funnel 启用链接"), BtnTone::PrimaryCta, None);
            self.zone(b_retry, HitCmd::ToggleTunnel);
            self.zone(b_link, HitCmd::OpenExternalUrl(enable_url.to_string()));
        } else if t_active {
            let half = (cw - sc.dp(8)) / 2;
            let b_stop = RectI::new(x0, *y, half, tun_h);
            let b_copy = RectI::new(x0 + half + sc.dp(8), *y, cw - half - sc.dp(8), tun_h);
            self.draw_pill_btn(&b_stop, self.tr("Dừng Tunnel", "Stop Tunnel", "停止隧道"), BtnTone::StopAction, None);
            self.draw_pill_btn(&b_copy, self.tr("Copy HTTPS URL", "Copy HTTPS URL", "复制 HTTPS 地址"), BtnTone::PrimaryCta, Some(IconKind::Copy));
            self.zone(b_stop, HitCmd::ToggleTunnel);
            self.zone(b_copy, HitCmd::CopyMcpUrl);
        } else {
            let b_tun = RectI::new(x0, *y, cw, tun_h);
            self.draw_pill_btn(&b_tun, self.tr("Bật Public HTTPS Tunnel (Auto-bật MCP)", "Start Public HTTPS Tunnel (Auto-start MCP)", "开启公网 HTTPS 隧道（自动启动 MCP）"), BtnTone::Secondary, None);
            self.zone(b_tun, HitCmd::ToggleTunnel);
        }
        *y += sc.dp(38);

        let (t_lbl, t_col) = if !t_mcp_url.is_empty() {
            (format!("HTTPS: {t_mcp_url}"), OK_FG)
        } else if !t_err.is_empty() {
            let err_prefix = self.tr("Lỗi", "Error", "错误");
            (format!("{err_prefix}: {t_err}"), ERR_FG)
        } else {
            (
                self.tr(
                    "Public URL: chưa kích hoạt (chỉ cần cho Gemini / Claude Web)",
                    "Public URL: inactive (only needed for Gemini / Claude Web)",
                    "公网 URL：未启用（仅 Gemini / Claude Web 需要）",
                )
                .to_string(),
                INK_MUTED,
            )
        };
        let t_tr = self.truncate(self.font_small, &t_lbl, cw);
        self.draw_text_clipped(self.font_small, &t_tr, x0, *y, t_col, col);
        *y += sc.dp(24);
    }

    fn draw_mcp_guide_box(
        &mut self,
        guide: RectI,
        mcp_st: &serde_json::Value,
        tool_count: u64,
        call_count: u64,
        last_tool: &str,
    ) {
        let sc = self.dpi_scale;
        if guide.h < sc.dp(76) {
            return;
        }
        self.with_pm(|pm| {
            draw_divider_1px(pm, (guide.x as f32, guide.y as f32), ((guide.x + guide.w) as f32, guide.y as f32), BORDER_SUBTLE);
        });
        let gx = guide.x;
        let gw = guide.w;
        self.draw_text_clipped(self.font_badge, self.tr("HƯỚNG DẪN KẾT NỐI NHANH", "QUICK CONNECTION GUIDE", "快速连接指南"), gx, guide.y + sc.dp(9), ACCENT_SOFT_FG, guide);
        let steps = [
            self.tr("1. IDE / Desktop: Bật MCP -> Copy Config JSON dán vào config.", "1. IDE / Desktop: Start MCP -> Copy Config JSON into config.", "1. IDE / 桌面端：开启 MCP -> 复制配置 JSON 粘贴到配置。"),
            self.tr("2. Web AI (Gemini/Claude): Bật Tunnel -> Copy HTTPS URL.", "2. Web AI (Gemini/Claude): Start Tunnel -> Copy HTTPS URL.", "2. 网页 AI (Gemini/Claude)：开启隧道 -> 复制 HTTPS URL。"),
            self.tr("3. Điều khiển màn hình: Bật PRTS-Dive bên phải để AI thao tác.", "3. Screen control: Enable PRTS-Dive on the right to allow desktop actions.", "3. 屏幕控制：在右侧开启 PRTS-Dive 以允许桌面操作。"),
        ];
        let mut sy = guide.y + sc.dp(28);
        let foot_line_h = sc.dp(15);
        let foot = {
            let max_chats = mcp_st.get("maxConcurrentChats").and_then(|v| v.as_u64()).unwrap_or(5);
            let max_cmds = mcp_st.get("maxCmdsPerChatPerMin").and_then(|v| v.as_u64()).unwrap_or(36);
            let max_global = mcp_st.get("maxGlobalCmdsPerMin").and_then(|v| v.as_u64()).unwrap_or(150);
            if !last_tool.is_empty() {
                match self.lang_code() {
                    "en" => format!("Latest: {last_tool} · {call_count} calls · {max_chats} chats × {max_cmds}/m (cap {max_global}/m)"),
                    "zh" => format!("最近: {last_tool} · {call_count} 次调用 · {max_chats} 会话 × {max_cmds}/分（上限 {max_global}/分）"),
                    _ => format!("Gần nhất: {last_tool} · {call_count} lượt gọi · {max_chats} chat × {max_cmds}/p (trần {max_global}/p)"),
                }
            } else {
                match self.lang_code() {
                    "en" => format!("Streamable HTTP 2025-03-26 · Max {max_chats} chats · {max_cmds}/m · cap {max_global}/m · {tool_count} tools"),
                    "zh" => format!("Streamable HTTP 2025-03-26 · 最多 {max_chats} 会话 · {max_cmds}/分 · 上限 {max_global}/分 · {tool_count} 工具"),
                    _ => format!("Streamable HTTP 2025-03-26 · Tối đa {max_chats} chat · {max_cmds}/p · trần {max_global}/p · {tool_count} tools"),
                }
            }
        };
        let foot_lines = self.wrap_text_lines(self.font_badge, &foot, gw, 2);
        let fl_cnt = foot_lines.len() as i32;
        let mut fy = guide.y + guide.h - sc.dp(4) - fl_cnt * foot_line_h;
        let step_limit = fy - sc.dp(8);
        for line in steps {
            let wrapped = self.wrap_text_lines(self.font_small, line, gw, 2);
            for wline in wrapped {
                if sy + sc.dp(16) > step_limit {
                    break;
                }
                self.draw_text_clipped(self.font_small, &wline, gx, sy, INK_SECONDARY, guide);
                sy += sc.dp(17);
            }
        }
        self.with_pm(|pm| {
            draw_divider_1px(pm, (gx as f32, (fy - sc.dp(5)) as f32), ((gx + gw) as f32, (fy - sc.dp(5)) as f32), BORDER_SUBTLE);
        });
        for fl in foot_lines {
            self.draw_text_clipped(self.font_badge, &fl, gx, fy, INK_MUTED, guide);
            fy += foot_line_h;
        }
    }

    fn wrap_text_lines(&self, font: windows_sys::Win32::Graphics::Gdi::HFONT, text: &str, max_w: i32, max_lines: usize) -> Vec<String> {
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

    fn draw_mcp_desktop_ctl_card(&mut self, card: RectI) {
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

    fn draw_mcp_activity_card(&mut self, card: RectI) {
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
