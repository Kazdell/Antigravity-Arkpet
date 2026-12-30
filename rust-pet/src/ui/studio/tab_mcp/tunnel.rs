use crate::platform::gfx::{
    fill_rr, fill_rr_border, RectI,
};
use crate::ui::icons::IconKind;
use crate::ui::theme::{ThemePalette, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn tunnel_provider_status(
        lang: &str,
        pref_prov: &str,
        t_state: &str,
        prov_installed: bool,
        prov_logged_in: bool,
        p: ThemePalette,
    ) -> (&'static str, [u8; 4]) {
        match (t_state, pref_prov) {
            ("running", "cloudflared") => (
                crate::core::i18n::tr(lang, "Cloudflare Quick Tunnel đang mở (URL tạm thời)", "Cloudflare Quick Tunnel active (temp URL)", "Cloudflare Quick Tunnel 已开启（临时网址）"),
                p.status_ok,
            ),
            ("running", _) => (
                crate::core::i18n::tr(lang, "Tailscale Funnel đang mở (URL HTTPS cố định)", "Tailscale Funnel active (fixed HTTPS URL)", "Tailscale Funnel 已开启（固定 HTTPS）"),
                p.status_ok,
            ),
            ("starting", _) => (
                crate::core::i18n::tr(lang, "Đang khởi tạo đường hầm HTTPS... vui lòng đợi", "Starting HTTPS tunnel... please wait", "正在启动 HTTPS 隧道... 请稍候"),
                p.accent_soft_fg,
            ),
            (_, "tailscale") if !prov_installed => (
                crate::core::i18n::tr(lang, "Chưa cài Tailscale · Hãy chuyển sang Cloudflare", "Tailscale not installed · Switch to Cloudflare", "未安装 Tailscale · 请切换至 Cloudflare"),
                p.status_warn,
            ),
            (_, "tailscale") if !prov_logged_in => (
                crate::core::i18n::tr(lang, "Tailscale chưa Sign in · Mở app Tailscale hoặc chọn Cloudflare", "Tailscale not signed in · Sign in or use Cloudflare", "Tailscale 未登录 · 请登录或选用 Cloudflare"),
                p.status_warn,
            ),
            (_, "tailscale") => (
                crate::core::i18n::tr(lang, "Tailscale đã đăng nhập · Sẵn sàng bật Funnel", "Tailscale signed in · Ready for Funnel", "Tailscale 已登录 · 可开启 Funnel"),
                p.ink_secondary,
            ),
            (_, _) if !prov_installed => (
                crate::core::i18n::tr(lang, "Chưa có cloudflared.exe · Cài cloudflared hoặc dùng Tailscale", "cloudflared.exe missing · Install it or use Tailscale", "缺少 cloudflared.exe · 请安装或改用 Tailscale"),
                p.status_warn,
            ),
            _ => (
                crate::core::i18n::tr(lang, "Cloudflare sẵn sàng · Không cần tài khoản", "Cloudflare ready · No account needed", "Cloudflare 就绪 · 无需账号"),
                p.ink_secondary,
            ),
        }
    }

    pub(in crate::ui::studio) fn draw_mcp_tunnel_section(
        &mut self,
        col: RectI,
        x0: i32,
        cw: i32,
        y: &mut i32,
        mcp_st: &serde_json::Value,
        p: ThemePalette,
    ) {
        let tun = mcp_st.get("tunnel");
        let warm_mins = mcp_st.get("warmWindowMins").and_then(|v| v.as_u64()).unwrap_or(0);
        let warm_always_on = mcp_st.get("warmAlwaysOn").and_then(|v| v.as_bool()).unwrap_or(false);
        let pref_prov = tun.and_then(|t| t.get("preferredProvider")).and_then(|v| v.as_str()).unwrap_or("tailscale");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let op_inflight = tun.and_then(|t| t.get("opInflight")).and_then(|v| v.as_bool()).unwrap_or(false);
        let tunnel_desired = tun.and_then(|t| t.get("tunnelDesired")).and_then(|v| v.as_bool()).unwrap_or(false);
        let reconnect_attempt = tun.and_then(|t| t.get("reconnectAttempt")).and_then(|v| v.as_u64()).unwrap_or(0);
        let max_reconnect = tun.and_then(|t| t.get("maxReconnectAttempts")).and_then(|v| v.as_u64()).unwrap_or(5);
        let t_active = matches!(t_state, "running" | "starting" | "reconnecting");
        let t_mcp_url = tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let t_err = tun.and_then(|t| t.get("error")).and_then(|v| v.as_str()).unwrap_or("");
        let enable_url = tun.and_then(|t| t.get("enableFunnelUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let prov_info = tun.and_then(|t| t.get("providers")).and_then(|p| p.get(pref_prov));
        let prov_installed = prov_info.and_then(|p| p.get("installed")).and_then(|v| v.as_bool()).unwrap_or(false);
        let prov_logged_in = prov_info.and_then(|p| p.get("loggedIn")).and_then(|v| v.as_bool()).unwrap_or(false);

        let sc = self.dpi_scale;
        self.draw_text_clipped(self.font_h2, "Public HTTPS Tunnel", x0, *y + sc.dp(2), p.ink_primary, col);
        let seg_w = sc.dp(176).min((cw - sc.dp(120)).max(sc.dp(120)));
        let seg_x = x0 + cw - seg_w;
        let seg_r = RectI::new(seg_x, *y - sc.dp(2), seg_w, sc.dp(25));
        self.with_pm(|pm| fill_rr_border(pm, (seg_r.x as f32, seg_r.y as f32, seg_r.w as f32, seg_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
        let pw = (seg_w - sc.dp(6)) / 2;
        for (i, (pid, lbl)) in [("tailscale", "Tailscale"), ("cloudflared", "Cloudflare")].iter().enumerate() {
            let pr = RectI::new(seg_x + sc.dp(2) + i as i32 * (pw + sc.dp(2)), seg_r.y + sc.dp(2), pw, sc.dp(21));
            let active = pref_prov == *pid;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), if active { p.accent_soft_bg } else { p.bg_surface1 }));
            }
            let (ptw, pth) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, pr.x + (pr.w - ptw) / 2, pr.y + (pr.h - pth) / 2, if active { p.accent_soft_fg } else { p.ink_secondary }, col);
            self.zone(pr, HitCmd::SelectTunnelProvider(pid));
        }
        *y += sc.dp(30);

        let (prov_msg, prov_col) = if op_inflight {
            (
                self.tr("Đang xử lý kết nối Tunnel...", "Updating tunnel state...", "正在更新隧道状态...").to_string(),
                p.accent_soft_fg,
            )
        } else if t_state == "reconnecting" {
            let msg = match self.lang_code() {
                "en" => format!("Cloudflare disconnected · Auto-reconnecting (attempt {reconnect_attempt}/{max_reconnect})..."),
                "zh" => format!("Cloudflare 已断开 · 正在自动重连（第 {reconnect_attempt}/{max_reconnect} 次）..."),
                _ => format!("Cloudflare mất kết nối · Đang tự kết nối lại (lần {reconnect_attempt}/{max_reconnect})..."),
            };
            (msg, p.status_warn)
        } else if t_state == "running" && pref_prov != "cloudflared" && tunnel_desired {
            (
                self.tr("Tailscale Funnel đang mở · Auto-Heal ON", "Tailscale Funnel active · Auto-Heal ON", "Tailscale Funnel 已开启 · 自动恢复").to_string(),
                p.status_ok,
            )
        } else {
            let (m, c) = Self::tunnel_provider_status(&self.settings.language, pref_prov, t_state, prov_installed, prov_logged_in, p);
            (m.to_string(), c)
        };
        let prov_tr = self.truncate(self.font_small, &prov_msg, cw);
        self.draw_text_clipped(self.font_small, &prov_tr, x0, *y, prov_col, col);
        *y += sc.dp(24);

        let tun_h = sc.dp(30);
        if op_inflight {
            let b_busy = RectI::new(x0, *y, cw, tun_h);
            self.draw_pill_btn(&b_busy, self.tr("Đang xử lý Tunnel...", "Updating Tunnel...", "正在处理隧道..."), BtnTone::Secondary, None);
        } else if t_state == "reconnecting" {
            let half = (cw - sc.dp(8)) / 2;
            let b_stop = RectI::new(x0, *y, half, tun_h);
            let b_reconn = RectI::new(x0 + half + sc.dp(8), *y, cw - half - sc.dp(8), tun_h);
            self.draw_pill_btn(&b_stop, self.tr("Dừng tự kết nối lại", "Stop Reconnecting", "停止自动重连"), BtnTone::StopAction, None);
            self.draw_pill_btn(&b_reconn, self.tr("Kết nối lại ngay", "Force Reconnect", "强制重连"), BtnTone::PrimaryCta, None);
            self.zone(b_stop, HitCmd::ToggleTunnel);
            self.zone(b_reconn, HitCmd::ForceReconnectMcp);
        } else if !enable_url.is_empty() {
            let half = (cw - sc.dp(8)) / 2;
            let b_retry = RectI::new(x0, *y, half, tun_h);
            let b_link = RectI::new(x0 + half + sc.dp(8), *y, cw - half - sc.dp(8), tun_h);
            let link_tone = if self.mcp.is_running() { BtnTone::PrimaryCta } else { BtnTone::AccentOutline };
            self.draw_pill_btn(&b_retry, self.tr("Thử bật lại", "Retry", "重试"), BtnTone::Secondary, None);
            self.draw_pill_btn(&b_link, self.tr("Mở link bật Funnel", "Enable Funnel Link", "打开 Funnel 启用链接"), link_tone, None);
            self.zone(b_retry, HitCmd::ToggleTunnel);
            self.zone(b_link, HitCmd::OpenExternalUrl(enable_url.to_string()));
        } else if t_active {
            let gap = sc.dp(6);
            let third = (cw - gap * 2) / 3;
            let b_stop = RectI::new(x0, *y, third, tun_h);
            let b_reconn = RectI::new(x0 + third + gap, *y, third, tun_h);
            let b_copy = RectI::new(x0 + (third + gap) * 2, *y, cw - (third + gap) * 2, tun_h);
            let copy_tone = if self.mcp.is_running() { BtnTone::PrimaryCta } else { BtnTone::AccentOutline };
            self.draw_pill_btn(&b_stop, self.tr("Dừng Tunnel", "Stop Tunnel", "停止隧道"), BtnTone::StopAction, None);
            self.draw_pill_btn(&b_reconn, self.tr("Kết nối lại ngay", "Force Reconnect", "强制重连"), BtnTone::AccentOutline, None);
            self.draw_pill_btn(&b_copy, self.tr("Copy HTTPS URL", "Copy HTTPS URL", "复制 HTTPS 地址"), copy_tone, Some(IconKind::Copy));
            self.zone(b_stop, HitCmd::ToggleTunnel);
            self.zone(b_reconn, HitCmd::ForceReconnectMcp);
            self.zone(b_copy, HitCmd::CopyMcpUrl);
        } else if !t_err.is_empty() || t_state == "error" {
            let half = (cw - sc.dp(8)) / 2;
            let b_tun = RectI::new(x0, *y, half, tun_h);
            let b_reconn = RectI::new(x0 + half + sc.dp(8), *y, cw - half - sc.dp(8), tun_h);
            self.draw_pill_btn(&b_tun, self.tr("Bật Tunnel", "Start Tunnel", "开启隧道"), BtnTone::Secondary, None);
            self.draw_pill_btn(&b_reconn, self.tr("Kết nối lại ngay", "Force Reconnect", "强制重连"), BtnTone::PrimaryCta, None);
            self.zone(b_tun, HitCmd::ToggleTunnel);
            self.zone(b_reconn, HitCmd::ForceReconnectMcp);
        } else {
            let b_tun = RectI::new(x0, *y, cw, tun_h);
            self.draw_pill_btn(&b_tun, self.tr("Bật Public HTTPS Tunnel (Auto-bật MCP)", "Start Public HTTPS Tunnel (Auto-start MCP)", "开启公网 HTTPS 隧道（自动启动 MCP）"), BtnTone::Secondary, None);
            self.zone(b_tun, HitCmd::ToggleTunnel);
        }
        *y += sc.dp(38);

        let (t_lbl, t_col, t_font) = if !t_mcp_url.is_empty() {
            (format!("HTTPS: {t_mcp_url}"), p.status_ok, self.font_mono)
        } else if !t_err.is_empty() {
            let err_prefix = self.tr("Lỗi", "Error", "错误");
            (format!("{err_prefix}: {t_err}"), p.err_fg, self.font_small)
        } else {
            (
                self.tr(
                    "Public URL: chưa kích hoạt (chỉ cần cho Gemini / Claude Web)",
                    "Public URL: inactive (only needed for Gemini / Claude Web)",
                    "公网 URL：未启用（仅 Gemini / Claude Web 需要）",
                )
                .to_string(),
                p.ink_muted,
                self.font_small,
            )
        };
        let t_tr = self.truncate(t_font, &t_lbl, cw);
        self.draw_text_clipped(t_font, &t_tr, x0, *y, t_col, col);
        *y += sc.dp(22);

        let btn_w = sc.dp(68);
        let btn_h = sc.dp(22);
        let warm_lbl = if warm_always_on {
            self.tr(
                "Giữ mạng thức: Luôn thức (Funnel)",
                "Keep network awake: Always awake (Funnel)",
                "保持网络唤醒：Funnel 开启时常亮",
            )
        } else if warm_mins == 0 {
            self.tr(
                "Giữ mạng thức khi Funnel bật",
                "Keep network awake while Funnel is on",
                "Funnel 开启时保持网络唤醒",
            )
        } else {
            self.tr(
                "Giữ mạng thức: Cửa sổ 30 phút",
                "Keep network awake: 30m window",
                "保持网络唤醒：30 分钟窗口",
            )
        };
        let warm_col = if warm_always_on { p.status_ok } else { p.ink_secondary };
        let warm_tr = self.truncate(self.font_small, warm_lbl, (cw - btn_w - sc.dp(8)).max(40));
        self.draw_text_clipped(self.font_small, &warm_tr, x0, *y + sc.dp(3), warm_col, col);
        let w_btn = RectI::new(x0 + cw - btn_w, *y, btn_w, btn_h);
        let (w_btn_lbl, w_tone) = if warm_mins == 0 {
            (self.tr("Bật", "ON", "开启"), BtnTone::SoftActive)
        } else {
            ("30m", BtnTone::Secondary)
        };
        self.draw_pill_btn(&w_btn, w_btn_lbl, w_tone, None);
        self.zone(w_btn, HitCmd::ToggleWarmAlwaysOn);
        *y += btn_h + sc.dp(6);
    }

}
