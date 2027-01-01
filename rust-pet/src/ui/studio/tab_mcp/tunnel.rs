use crate::platform::gfx::{
    fill_circle, fill_rr, fill_rr_border, RectI,
};
use crate::ui::theme::{ThemePalette, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn is_public_funnel_down(mcp_st: &serde_json::Value) -> bool {
        let t_state = mcp_st
            .get("tunnel")
            .and_then(|t| t.get("state"))
            .and_then(|v| v.as_str())
            .unwrap_or("stopped");
        if t_state != "running" {
            return false;
        }
        let pub_ok = mcp_st
            .get("lastPublicProbeOk")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if pub_ok {
            return false;
        }
        let fails = mcp_st
            .get("consecutivePublicFails")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let err = mcp_st
            .get("lastPublicProbeError")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        fails >= 2 || !err.is_empty()
    }

    pub(in crate::ui::studio) fn format_public_funnel_down_msg(lang: &str, err: &str) -> String {
        let base = crate::core::i18n::tr(
            lang,
            "Local MCP OK · Public Funnel DOWN",
            "Local MCP OK · Public Funnel DOWN",
            "Local MCP OK · Public Funnel DOWN",
        );
        if err.trim().is_empty() {
            base.to_string()
        } else {
            format!("{base} ({})", err.trim())
        }
    }

    pub(in crate::ui::studio) fn tunnel_provider_status(
        lang: &str,
        pref_prov: &str,
        t_state: &str,
        prov_installed: bool,
        prov_logged_in: bool,
        p: ThemePalette,
    ) -> (&'static str, [u8; 4]) {
        match (t_state, pref_prov) {
            ("running", "relay") => (
                crate::core::i18n::tr(lang, "ArkPet Relay đang mở (URL cố định · Miễn phí)", "ArkPet Relay active (fixed HTTPS URL)", "ArkPet Relay 已开启（固定 HTTPS）"),
                p.status_ok,
            ),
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
            (_, "relay") if !prov_installed => (
                crate::core::i18n::tr(lang, "Chưa có Relay URL · Mở ? Hướng dẫn để dán URL Worker", "Relay URL unset · Open ? Guide to paste Worker URL", "未配置 Relay URL · 打开 ? 指南粘贴 Worker 地址"),
                p.status_warn,
            ),
            (_, "relay") => (
                crate::core::i18n::tr(lang, "ArkPet Relay sẵn sàng · Miễn phí · Cố định · 0 cài tool", "ArkPet Relay ready · Free · Fixed · 0 tools", "ArkPet Relay 就绪 · 免费 · 固定 · 免装工具"),
                p.ink_secondary,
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
        let reconnect_attempt = tun.and_then(|t| t.get("reconnectAttempt")).and_then(|v| v.as_u64()).unwrap_or(0);
        let max_reconnect = tun.and_then(|t| t.get("maxReconnectAttempts")).and_then(|v| v.as_u64()).unwrap_or(5);
        let t_active = matches!(t_state, "running" | "starting" | "reconnecting");
        let t_mcp_url = tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let t_err = tun.and_then(|t| t.get("error")).and_then(|v| v.as_str()).unwrap_or("");
        let pub_probe_err = mcp_st.get("lastPublicProbeError").and_then(|v| v.as_str()).unwrap_or("");
        let pub_down = Self::is_public_funnel_down(mcp_st);
        let enable_url = tun.and_then(|t| t.get("enableFunnelUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let prov_info = tun.and_then(|t| t.get("providers")).and_then(|p| p.get(pref_prov));
        let prov_installed = prov_info.and_then(|p| p.get("installed")).and_then(|v| v.as_bool()).unwrap_or(false);
        let prov_logged_in = prov_info.and_then(|p| p.get("loggedIn")).and_then(|v| v.as_bool()).unwrap_or(false);

        let sc = self.dpi_scale;
        let seg_w = sc.dp(210).min((cw - sc.dp(72)).max(sc.dp(168)));
        let seg_x = x0 + cw - seg_w;
        let tun_hdr = self.truncate(self.font_h2, "Public HTTPS Tunnel", (seg_x - x0 - sc.dp(8)).max(sc.dp(60)));
        self.draw_text_clipped(self.font_h2, &tun_hdr, x0, *y + sc.dp(2), p.ink_primary, col);
        let seg_r = RectI::new(seg_x, *y - sc.dp(2), seg_w, sc.dp(24));
        let seg_vis = seg_r.y >= col.y && seg_r.y + seg_r.h <= col.y + col.h;
        if seg_vis {
            self.with_pm(|pm| fill_rr_border(pm, (seg_r.x as f32, seg_r.y as f32, seg_r.w as f32, seg_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle));
        }
        let seg_gap = sc.dp(1);
        let pw = (seg_w - sc.dp(4) - seg_gap * 2) / 3;
        for (i, (pid, lbl, short_lbl)) in [("relay", "ArkPet", "ArkPet"), ("tailscale", "Tailscale", "TS"), ("cloudflared", "CF", "CF")].iter().enumerate() {
            let px = seg_x + sc.dp(2) + i as i32 * (pw + seg_gap);
            let cur_w = if i == 2 { (seg_x + seg_w - sc.dp(2)) - px } else { pw };
            let pr = RectI::new(px, seg_r.y + sc.dp(2), cur_w, sc.dp(20));
            if !seg_vis {
                continue;
            }
            let active = pref_prov == *pid;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), if active { p.accent_soft_bg } else { p.bg_surface1 }));
            }
            let (full_w, _) = self.measure(self.font_badge, lbl);
            let chosen = if full_w <= pr.w - sc.dp(4) { *lbl } else { *short_lbl };
            let (ptw, pth) = self.measure(self.font_badge, chosen);
            self.draw_text_clipped(self.font_badge, chosen, pr.x + (pr.w - ptw) / 2, pr.y + (pr.h - pth) / 2, if active { p.accent_soft_fg } else { p.ink_secondary }, col);
            self.zone(pr, HitCmd::SelectTunnelProvider(pid));
        }
        *y += sc.dp(28);

        // Compact single-row tunnel URL/status + inline action button(s)
        let row_h = sc.dp(26);
        let in_col = *y + row_h <= col.y + col.h;
        let mut right_x = x0 + cw;
        if op_inflight {
            let bw = sc.dp(92);
            let b = RectI::new(right_x - bw, *y, bw, row_h);
            self.draw_pill_btn_clipped(&b, self.tr("Đang xử lý...", "Updating...", "处理中..."), BtnTone::Secondary, None, Some(col));
            right_x = b.x - sc.dp(8);
        } else if t_state == "reconnecting" || pub_down {
            let bw1 = sc.dp(74);
            let bw2 = sc.dp(56);
            let b_rec = RectI::new(right_x - bw1, *y, bw1, row_h);
            let b_stp = RectI::new(b_rec.x - sc.dp(6) - bw2, *y, bw2, row_h);
            self.draw_pill_btn_clipped(&b_stp, self.tr("Dừng", "Stop", "停止"), BtnTone::StopAction, None, Some(col));
            self.draw_pill_btn_clipped(&b_rec, self.tr("Thử lại", "Retry", "重试"), BtnTone::AccentOutline, None, Some(col));
            if in_col {
                self.zone(b_stp, HitCmd::ToggleTunnel);
                self.zone(b_rec, HitCmd::ForceReconnectMcp);
            }
            right_x = b_stp.x - sc.dp(8);
        } else if !enable_url.is_empty() {
            let bw1 = sc.dp(92);
            let bw2 = sc.dp(62);
            let b_lnk = RectI::new(right_x - bw1, *y, bw1, row_h);
            let b_rtr = RectI::new(b_lnk.x - sc.dp(6) - bw2, *y, bw2, row_h);
            self.draw_pill_btn_clipped(&b_rtr, self.tr("Thử lại", "Retry", "重试"), BtnTone::Secondary, None, Some(col));
            self.draw_pill_btn_clipped(&b_lnk, self.tr("Bật Funnel", "Enable", "启用"), BtnTone::AccentOutline, None, Some(col));
            if in_col {
                self.zone(b_rtr, HitCmd::ToggleTunnel);
                self.zone(b_lnk, HitCmd::OpenExternalUrl(enable_url.to_string()));
            }
            right_x = b_rtr.x - sc.dp(8);
        } else if t_active {
            let bw = sc.dp(64);
            let b_stop = RectI::new(right_x - bw, *y, bw, row_h);
            self.draw_pill_btn_clipped(&b_stop, self.tr("Dừng", "Stop", "停止"), BtnTone::StopAction, None, Some(col));
            if in_col {
                self.zone(b_stop, HitCmd::ToggleTunnel);
            }
            right_x = b_stop.x - sc.dp(8);
        } else {
            let bw = sc.dp(90);
            let b_on = RectI::new(right_x - bw, *y, bw, row_h);
            let tone = if !t_err.is_empty() || t_state == "error" { BtnTone::Secondary } else { BtnTone::AccentOutline };
            self.draw_pill_btn_clipped(&b_on, self.tr("Bật Tunnel", "Start Tunnel", "开启隧道"), tone, None, Some(col));
            if in_col {
                self.zone(b_on, HitCmd::ToggleTunnel);
            }
            right_x = b_on.x - sc.dp(8);
        }

        let (dot_col, status_txt, status_font) = if pub_down {
            (
                p.status_danger,
                Self::format_public_funnel_down_msg(&self.settings.language, pub_probe_err),
                self.font_small,
            )
        } else if !t_mcp_url.is_empty() {
            (p.status_ok, t_mcp_url.to_string(), self.font_mono)
        } else if !t_err.is_empty() {
            (p.err_fg, format!("{}: {t_err}", self.tr("Lỗi", "Error", "错误")), self.font_small)
        } else if op_inflight {
            (p.accent_soft_fg, self.tr("Đang khởi tạo kết nối Tunnel...", "Starting HTTPS tunnel...", "正在启动隧道...").to_string(), self.font_small)
        } else if t_state == "reconnecting" {
            let msg = match self.lang_code() {
                "en" => format!("Reconnecting ({reconnect_attempt}/{max_reconnect})..."),
                "zh" => format!("正在自动重连 ({reconnect_attempt}/{max_reconnect})..."),
                _ => format!("Đang tự kết nối lại ({reconnect_attempt}/{max_reconnect})..."),
            };
            (p.status_warn, msg, self.font_small)
        } else {
            let (m, c) = Self::tunnel_provider_status(&self.settings.language, pref_prov, t_state, prov_installed, prov_logged_in, p);
            let d = if t_state == "running" { p.status_ok } else if c == p.status_warn { p.status_warn } else { p.ink_muted };
            (d, m.to_string(), self.font_small)
        };
        if *y + sc.dp(16) <= col.y + col.h {
            self.with_pm(|pm| fill_circle(pm, x0 as f32 + sc.dpf(5.0), *y as f32 + row_h as f32 * 0.5, sc.dpf(3.5), dot_col));
        }
        let st_max = (right_x - (x0 + sc.dp(14))).max(sc.dp(48));
        let st_tr = self.truncate(status_font, &status_txt, st_max);
        let (_, sth) = self.measure(status_font, &st_tr);
        let st_col = if pub_down || !t_err.is_empty() { p.err_fg } else if !t_mcp_url.is_empty() { p.status_ok } else { p.ink_secondary };
        self.draw_text_clipped(status_font, &st_tr, x0 + sc.dp(14), *y + (row_h - sth) / 2, st_col, col);
        *y += row_h + sc.dp(8);

        // Keep-awake row
        let btn_w = sc.dp(56);
        let btn_h = sc.dp(22);
        let warm_lbl = if warm_always_on || warm_mins == 0 {
            self.tr("Giữ mạng thức khi Tunnel bật (Auto-Heal)", "Keep network awake while Tunnel is on", "隧道开启时保持网络唤醒").to_string()
        } else {
            format!("{}{warm_mins}{}", self.tr("Giữ mạng thức: ", "Keep awake: ", "保持唤醒："), self.tr(" phút", "m window", " 分钟"))
        };
        let warm_tr = self.truncate(self.font_small, &warm_lbl, (cw - btn_w - sc.dp(8)).max(40));
        self.draw_text_clipped(self.font_small, &warm_tr, x0, *y + sc.dp(3), if warm_always_on { p.ink_primary } else { p.ink_secondary }, col);
        let w_btn = RectI::new(x0 + cw - btn_w, *y, btn_w, btn_h);
        let (w_btn_lbl, w_tone) = if warm_mins == 0 {
            (self.tr("Bật", "ON", "开启").to_string(), BtnTone::SoftActive)
        } else {
            (format!("{warm_mins}m"), BtnTone::Secondary)
        };
        self.draw_pill_btn_clipped(&w_btn, &w_btn_lbl, w_tone, None, Some(col));
        if w_btn.y + w_btn.h <= col.y + col.h {
            self.zone(w_btn, HitCmd::ToggleWarmAlwaysOn);
        }
        *y += btn_h + sc.dp(8);
    }

}

impl StudioWindow {
    /// U3.3: Sub-tab 1 — Overview with transport summary, uptime, 12-sample latency sparkline (M-UI-04) & safe URL wrap.
    pub(super) fn draw_mcp_overview_subtab(&mut self, area: RectI, mcp_st: &serde_json::Value, p: ThemePalette) {

        use crate::platform::gfx::fill_rr;

        let sc = self.dpi_scale;
        let pad = sc.dp(10);
        let mut y = area.y + sc.dp(4);

        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tun = mcp_st.get("tunnel");
        let pref = tun.and_then(|t| t.get("preferredProvider")).and_then(|v| v.as_str()).unwrap_or("relay");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let pub_url = tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let uptime_s = mcp_st.get("uptimeSecs").and_then(|v| v.as_u64()).unwrap_or(0);
        let up_txt = if uptime_s >= 3600 {
            format!("{}h {}m", uptime_s / 3600, (uptime_s % 3600) / 60)
        } else if uptime_s >= 60 {
            format!("{}m {}s", uptime_s / 60, uptime_s % 60)
        } else {
            format!("{uptime_s}s")
        };
        let transport_lbl = match pref {
            "relay" => "ArkPet Relay (WS/HTTPS) + Local HTTP",
            "cloudflared" => "Cloudflare Tunnel + Local HTTP",
            _ => "Tailscale Funnel + Local HTTP",
        };

        // Top summary card: transport + uptime + 12-sample sparkline (M-UI-04)
        let sum_h = sc.dp(92);
        let sum_r = RectI::new(area.x, y, area.w, sum_h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (sum_r.x as f32, sum_r.y as f32, sum_r.w as f32, sum_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });
        self.draw_text_clipped(self.font_small, &format!("Transport: {transport_lbl}"), sum_r.x + pad, sum_r.y + sc.dp(8), p.ink_primary, sum_r);
        let meta = format!("Port :{port} · Tunnel: {t_state} · Uptime: {up_txt}");
        self.draw_text_clipped(self.font_mono, &meta, sum_r.x + pad, sum_r.y + sc.dp(26), p.ink_secondary, sum_r);

        // Safe wrapped URL display (shortened only if > 2 lines, never hides host/path meaning)
        let url_show = if pub_url.is_empty() {
            format!("http://127.0.0.1:{port}/mcp")
        } else {
            super::shorten_relay_url(pub_url)
        };
        self.draw_text_clipped(self.font_mono, &url_show, sum_r.x + pad, sum_r.y + sc.dp(44), p.accent, sum_r);

        // Real 12-sample MCP RPC latency sparkline (M-UI-04): fixed height even when < 2 samples
        let mut samples = self.mcp.recent_rpc_latencies_ms();
        if samples.len() < 2 {
            if let Some(logs) = mcp_st.get("tool_logs").and_then(|v| v.as_array()) {
                let fallback: Vec<u64> = logs
                    .iter()
                    .rev()
                    .take(12)
                    .filter_map(|e| e.get("duration_ms").and_then(|v| v.as_u64()))
                    .collect();
                if fallback.len() > samples.len() {
                    samples = fallback.into_iter().rev().collect();
                }
            }
        }
        if samples.is_empty() {
            if let Some(probe) = mcp_st.get("lastPublicProbeMs").and_then(|v| v.as_u64()) {
                samples.push(probe);
            }
        }
        let sp_x = sum_r.x + pad;
        let sp_y = sum_r.y + sc.dp(64);
        let sp_h = sc.dp(20);
        let bar_w = sc.dp(8);
        let bar_gap = sc.dp(3);
        let sp_end_x = sp_x + 12 * (bar_w + bar_gap) + sc.dp(8);
        if samples.len() < 2 {
            let empty_lbl = self.tr("Chưa có mẫu độ trễ", "No latency samples yet", "暂无延迟样本");
            self.draw_text_clipped(self.font_mono, empty_lbl, sp_x, sp_y + sc.dp(3), p.ink_muted, sum_r);
        } else {
            let max_v = samples.iter().copied().max().unwrap_or(1).max(1) as f32;
            let last_ms = samples.last().copied().unwrap_or(0);
            self.with_pm(|pm| {
                for (i, v) in samples.iter().take(12).enumerate() {
                    let bh = ((*v as f32 / max_v) * sp_h as f32).max(2.0);
                    let bx = (sp_x + i as i32 * (bar_w + bar_gap)) as f32;
                    let by = (sp_y + sp_h) as f32 - bh;
                    fill_rr(pm, (bx, by, bar_w as f32, bh), 1.5, p.accent);
                }
            });
            let lat_txt = format!("{last_ms} ms ({}/12)", samples.len().min(12));
            self.draw_text_clipped(self.font_mono, &lat_txt, sp_end_x, sp_y + sc.dp(3), p.ink_muted, sum_r);
        }
        y += sum_h + sc.dp(8);

        let rem = RectI::new(area.x, y, area.w, (area.y + area.h - y).max(sc.dp(120)));
        if !running {
            self.draw_mcp_empty_wizard(rem, mcp_st, p);
        } else {
            self.draw_mcp_left_col(rem, mcp_st, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StudioWindow;
    use serde_json::json;

    #[test]
    fn is_public_funnel_down_distinguishes_healthy_transient_and_down() {
        // Cold start (running, no fails, no error) -> not down
        assert!(!StudioWindow::is_public_funnel_down(&json!({
            "tunnel": { "state": "running" },
            "lastPublicProbeOk": false,
            "consecutivePublicFails": 0,
            "lastPublicProbeError": ""
        })));
        // Healthy -> not down
        assert!(!StudioWindow::is_public_funnel_down(&json!({
            "tunnel": { "state": "running" },
            "lastPublicProbeOk": true,
            "consecutivePublicFails": 0,
            "lastPublicProbeError": ""
        })));
        // Stopped -> not down
        assert!(!StudioWindow::is_public_funnel_down(&json!({
            "tunnel": { "state": "stopped" },
            "lastPublicProbeOk": false,
            "consecutivePublicFails": 3,
            "lastPublicProbeError": "timeout"
        })));
        // 1 transient fail without error -> not down
        assert!(!StudioWindow::is_public_funnel_down(&json!({
            "tunnel": { "state": "running" },
            "lastPublicProbeOk": false,
            "consecutivePublicFails": 1,
            "lastPublicProbeError": ""
        })));
        // 2 consecutive fails -> DOWN
        assert!(StudioWindow::is_public_funnel_down(&json!({
            "tunnel": { "state": "running" },
            "lastPublicProbeOk": false,
            "consecutivePublicFails": 2,
            "lastPublicProbeError": ""
        })));
        // Post-reset error -> DOWN
        assert!(StudioWindow::is_public_funnel_down(&json!({
            "tunnel": { "state": "running" },
            "lastPublicProbeOk": false,
            "consecutivePublicFails": 0,
            "lastPublicProbeError": "After reset: DoH unreachable"
        })));
        let msg = StudioWindow::format_public_funnel_down_msg("vi", "DoH: no public IPv4");
        assert!(msg.contains("Local MCP OK") && msg.contains("Public Funnel DOWN") && msg.contains("DoH: no public IPv4"));
    }
}
