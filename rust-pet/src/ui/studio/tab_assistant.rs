use crate::platform::gfx::{draw_line, fill_circle, fill_rr, fill_rr_border, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{
    ACCENT_SOFT_FG, BG_BTN_HOV, BG_CARD, BG_INSET, BORDER_INSET, ERR_FG, HAIRLINE, INK_MUTED,
    INK_PRIMARY, INK_SECONDARY, OK_FG, WARN_FG,
};

use super::widgets::BtnTone;
use super::{HitCmd, ScrollTarget, StudioTab, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_tab_assistant(&mut self, _content: RectI) {
        let l = self.layouts().assistant;
        self.with_pm(|pm| {
            for card in [l.gemini_card, l.note_card, l.col_left, l.col_right] {
                fill_rr(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, BG_CARD);
                crate::platform::gfx::stroke_top_rim(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, HAIRLINE);
            }
            for ibox in [l.gemini_box, l.note_box] {
                fill_rr_border(pm, (ibox.x as f32, ibox.y as f32, ibox.w as f32, ibox.h as f32), 7.0, BG_INSET, BORDER_INSET);
            }
        });
        self.draw_text(self.font_h2, self.tr("Gửi nhanh sang Google Gemini App", "Quick Send to Google Gemini App", "快速发送至 Google Gemini App"), l.gemini_card.x + 14, l.gemini_card.y + 10, INK_PRIMARY);
        if !self.edit_has_text(1) {
            let ph = self.tr("Nhập câu hỏi / prompt muốn gửi sang Gemini...", "Enter question / prompt for Gemini...", "输入要发送给 Gemini 的问题或提示词...");
            self.draw_text_clipped(self.font_small, ph, l.gemini_box.x + 12, l.gemini_box.y + 8, INK_MUTED, l.gemini_box);
        }
        self.zone(l.gemini_box, HitCmd::FocusEdit(1));
        self.draw_pill_btn(&l.gemini_send, self.tr("Copy & Mở Gemini", "Copy & Open Gemini", "复制并打开 Gemini"), BtnTone::PrimaryCta, None);
        self.draw_pill_btn(&l.gemini_open, self.tr("Mở Gemini App", "Open Gemini App", "打开 Gemini App"), BtnTone::Secondary, None);
        self.zone(l.gemini_send, HitCmd::GeminiHandoff);
        self.zone(l.gemini_open, HitCmd::OpenGemini);

        self.draw_text(self.font_h2, self.tr("Ghi chú hoặc Hẹn nhắc nhở (vd: 15m Nghỉ mắt · 18:30 Họp)", "Notes or Reminders (e.g. 15m Break · 18:30 Meeting)", "笔记或定时提醒（例如 15m 休息 · 18:30 开会）"), l.note_card.x + 14, l.note_card.y + 10, INK_PRIMARY);
        if !self.edit_has_text(2) {
            let ph = self.tr("vd: 15m Nghỉ mắt · 18:30 Review code...", "e.g. 15m Break · 18:30 Code review...", "例：15m 休息 · 18:30 代码审查...");
            self.draw_text_clipped(self.font_small, ph, l.note_box.x + 12, l.note_box.y + 8, INK_MUTED, l.note_box);
        }
        self.zone(l.note_box, HitCmd::FocusEdit(2));
        self.draw_pill_btn(&l.note_add, self.tr("+ Lưu Ghi chú", "+ Save Note", "+ 保存笔记"), BtnTone::Secondary, None);
        self.draw_pill_btn(&l.rem_add, self.tr("+ Hẹn Nhắc nhở", "+ Set Reminder", "+ 添加提醒"), BtnTone::SoftActive, None);
        self.zone(l.note_add, HitCmd::AddNote);
        self.zone(l.rem_add, HitCmd::AddReminder);

        self.draw_assistant_left_col(l.col_left);
        self.draw_assistant_mcp_col(l.col_right);
    }

    fn draw_assistant_reminders(
        &mut self,
        col: RectI,
        list_clip: RectI,
        rems: &[serde_json::Value],
        row_right_pad: i32,
        ly: &mut i32,
    ) {
        for r in rems {
            let rid = r.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = r.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if *ly >= list_clip.y && *ly + 28 <= list_clip.y + list_clip.h {
                self.with_pm(|pm| crate::ui::icons::draw_icon(pm, IconKind::Clock, col.x as f32 + 21.0, *ly as f32 + 14.0, 13.0, WARN_FG));
                let lbl = self.truncate(self.font_small, txt, col.w - 104 - row_right_pad);
                self.draw_text_clipped(self.font_small, &lbl, col.x + 34, *ly + 7, WARN_FG, list_clip);
                let ok_r = RectI::new(col.x + col.w - 64 - row_right_pad, *ly + 3, 24, 22);
                let dl_r = RectI::new(col.x + col.w - 36 - row_right_pad, *ly + 3, 24, 22);
                self.draw_icon_btn(&ok_r, IconKind::Check, OK_FG);
                self.draw_icon_btn(&dl_r, IconKind::Trash, INK_MUTED);
                self.zone(ok_r, HitCmd::DoneRem(rid.clone()));
                self.zone(dl_r, HitCmd::DelRem(rid));
            }
            *ly += 28;
        }
    }

    fn draw_assistant_notes(
        &mut self,
        col: RectI,
        list_clip: RectI,
        notes: &[serde_json::Value],
        row_right_pad: i32,
        ly: &mut i32,
    ) {
        for n in notes {
            let nid = n.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = n.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let pinned = n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
            if *ly >= list_clip.y && *ly + 28 <= list_clip.y + list_clip.h {
                self.with_pm(|pm| crate::ui::icons::draw_icon(pm, IconKind::Pin(pinned), col.x as f32 + 21.0, *ly as f32 + 14.0, 12.5, if pinned { ACCENT_SOFT_FG } else { INK_MUTED }));
                let lbl = self.truncate(self.font_small, txt, col.w - 104 - row_right_pad);
                self.draw_text_clipped(self.font_small, &lbl, col.x + 34, *ly + 7, INK_SECONDARY, list_clip);
                let pn_r = RectI::new(col.x + col.w - 64 - row_right_pad, *ly + 3, 24, 22);
                let dl_r = RectI::new(col.x + col.w - 36 - row_right_pad, *ly + 3, 24, 22);
                self.draw_icon_btn(&pn_r, IconKind::Pin(pinned), if pinned { ACCENT_SOFT_FG } else { INK_MUTED });
                self.draw_icon_btn(&dl_r, IconKind::Trash, INK_MUTED);
                self.zone(pn_r, HitCmd::PinNote(nid.clone()));
                self.zone(dl_r, HitCmd::DelNote(nid));
            }
            *ly += 28;
        }
    }

    fn draw_assistant_bridge(&mut self, col: RectI, bridge_h: i32) {
        let bridge_tasks: Vec<_> = self
            .assistant
            .list_bridge_tasks(None, None, 12)
            .into_iter()
            .filter(|t| t.status != "closed")
            .collect();
        let b_top = col.y + col.h - bridge_h;
        self.with_pm(|pm| {
            draw_line(
                pm,
                (col.x as f32 + 12.0, b_top as f32),
                ((col.x + col.w - 12) as f32, b_top as f32),
                1.0,
                HAIRLINE,
            );
        });
        let hdr = format!("Bridge Relay (Antigravity <-> Gemini) · {}", bridge_tasks.len());
        self.draw_text(self.font_h2, &hdr, col.x + 14, b_top + 8, INK_PRIMARY);
        if bridge_tasks.is_empty() {
            self.draw_text(self.font_small, self.tr("Chưa có Bridge Task nào.", "No Bridge Tasks yet.", "暂无 Bridge 任务。"), col.x + 14, b_top + 36, INK_MUTED);
            return;
        }
        let row_clip = RectI::new(col.x + 8, b_top + 30, col.w - 148, bridge_h - 36);
        let copy_lbl = self.tr("Copy cho Gemini", "Copy Prompt", "复制给 Gemini");
        for (idx, t) in bridge_tasks.iter().take(3).enumerate() {
            let ry = b_top + 32 + (idx as i32) * 36;
            let (tag, col_fg) = if t.status == "replied" {
                (self.tr("[ĐÃ TRẢ LỜI]", "[REPLIED]", "[已回复]"), OK_FG)
            } else {
                (self.tr("[CHỜ]", "[PENDING]", "[等待中]"), WARN_FG)
            };
            let summary = if t.status == "replied" && !t.reply.is_empty() {
                format!("{tag} {} · {}", t.title, t.reply)
            } else {
                format!("{tag} {}", t.title)
            };
            let lbl = self.truncate(self.font_small, &summary, col.w - 158);
            self.draw_text_clipped(self.font_small, &lbl, col.x + 14, ry + 6, col_fg, row_clip);

            let copy_r = RectI::new(col.x + col.w - 134, ry + 2, 98, 24);
            let cls_r = RectI::new(col.x + col.w - 32, ry + 2, 22, 24);
            self.draw_pill_btn(&copy_r, copy_lbl, BtnTone::Secondary, None);
            self.draw_icon_btn(&cls_r, IconKind::Close, INK_MUTED);
            self.zone(copy_r, HitCmd::CopyBridgeTask(t.id.clone()));
            self.zone(cls_r, HitCmd::CloseBridgeTask(t.id.clone()));
        }
    }

    fn draw_assistant_left_col(&mut self, col: RectI) {
        let notes = self.assistant.list_notes(12);
        let rems = self.assistant.list_reminders(false, 12);
        let hdr = match self.lang_code() {
            "en" => format!("Reminders ({}) & Notes ({})", rems.len(), notes.len()),
            "zh" => format!("提醒 ({}) 与 笔记 ({})", rems.len(), notes.len()),
            _ => format!("Nhắc nhở ({}) & Ghi chú ({})", rems.len(), notes.len()),
        };
        self.draw_text(self.font_h2, &hdr, col.x + 14, col.y + 12, INK_PRIMARY);

        let show_bridge = col.h >= 240;
        let bridge_h = if show_bridge { 148 } else { 0 };
        let list_h = (col.h - 46 - bridge_h).max(36);
        let list_clip = RectI::new(col.x + 8, col.y + 38, col.w - 16, list_h);
        let total_items_h = ((rems.len() + notes.len()) as i32) * 28;
        self.assist_max_scroll = (total_items_h - list_clip.h).max(0);
        self.assist_scroll = self.assist_scroll.clamp(0, self.assist_max_scroll);
        let row_right_pad = if self.assist_max_scroll > 0 { 12 } else { 0 };
        let mut ly = list_clip.y - self.assist_scroll;
        self.draw_assistant_reminders(col, list_clip, &rems, row_right_pad, &mut ly);
        self.draw_assistant_notes(col, list_clip, &notes, row_right_pad, &mut ly);
        self.draw_scrollbar(ScrollTarget::Assistant, list_clip, self.assist_scroll, self.assist_max_scroll, list_clip.h);

        if show_bridge {
            self.draw_assistant_bridge(col, bridge_h);
        }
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
        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(9);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let passcode_set = mcp_st.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false);
        let oauth_n = self.assistant.oauth_connected_count();

        self.draw_text(self.font_h2, self.tr("MCP Server & Kết nối AI", "MCP Server & AI Connections", "MCP 服务器与 AI 连接"), x0, *y, INK_PRIMARY);
        let tel_lbl = format!("{tool_count} tools · {call_count} calls");
        let (tw, _) = self.measure(self.font_badge, &tel_lbl);
        self.draw_text_clipped(self.font_badge, &tel_lbl, col.x + col.w - tw - 14, *y + 2, if running { OK_FG } else { INK_MUTED }, col);
        *y += 22;

        let st_line = if running {
            match self.lang_code() {
                "en" => format!("Running · http://127.0.0.1:{port}/mcp"),
                "zh" => format!("运行中 · http://127.0.0.1:{port}/mcp"),
                _ => format!("Đang chạy · http://127.0.0.1:{port}/mcp"),
            }
        } else {
            self.tr("Đang tắt · nhấn Bật MCP để nhận kết nối", "Stopped · click Start MCP Server to connect", "已停止 · 点击开启 MCP 服务器以连接").to_string()
        };
        let st_tr = self.truncate(self.font_small, &st_line, cw - 16);
        self.with_pm(|pm| fill_circle(pm, x0 as f32 + 5.0, *y as f32 + 7.0, 3.5, if running { OK_FG } else { INK_MUTED }));
        self.draw_text_clipped(self.font_small, &st_tr, x0 + 14, *y, if running { OK_FG } else { INK_SECONDARY }, col);
        *y += 18;

        let auth_kind = if passcode_set {
            self.tr("Passcode riêng", "Custom Passcode", "自定义口令")
        } else {
            "Bearer Token"
        };
        let oauth_line = format!("OAuth: {oauth_n} client · Auth: {auth_kind}");
        let oauth_max_w = if oauth_n > 0 { cw - 86 } else { cw };
        let oauth_tr = self.truncate(self.font_small, &oauth_line, oauth_max_w);
        self.draw_text_clipped(self.font_small, &oauth_tr, x0, *y, INK_MUTED, col);
        if oauth_n > 0 {
            let b_rev = RectI::new(col.x + col.w - 92, *y - 3, 78, 21);
            self.draw_pill_btn(&b_rev, self.tr("Thu hồi", "Revoke", "撤销"), BtnTone::Secondary, None);
            self.zone(b_rev, HitCmd::RevokeMcpOauth);
        }
        *y += 22;

        let power_w = (cw * 54) / 100;
        let b_mcp = RectI::new(x0, *y, power_w, 30);
        let b_cfg = RectI::new(x0 + power_w + 8, *y, cw - power_w - 8, 30);
        let mcp_btn_lbl = if running {
            self.tr("Đang chạy · Tắt", "Running · Stop", "运行中 · 停止")
        } else {
            self.tr("Bật MCP Server", "Start MCP Server", "开启 MCP 服务器")
        };
        self.draw_pill_btn(
            &b_mcp,
            mcp_btn_lbl,
            if running { BtnTone::SoftSuccess } else { BtnTone::PrimaryCta },
            None,
        );
        self.draw_pill_btn(&b_cfg, self.tr("Copy Config JSON", "Copy Config JSON", "复制配置 JSON"), BtnTone::AccentOutline, Some(IconKind::Copy));
        self.zone(b_mcp, HitCmd::ToggleMcp);
        self.zone(b_cfg, HitCmd::CopyMcpConfig);
        *y += 36;

        let bw3 = (cw - 12) / 3;
        let b_url = RectI::new(x0, *y, bw3, 27);
        let b_tok = RectI::new(x0 + bw3 + 6, *y, bw3, 27);
        let b_rot = RectI::new(x0 + (bw3 + 6) * 2, *y, cw - (bw3 + 6) * 2, 27);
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
        *y += 35;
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

        self.draw_text_clipped(self.font_h2, "Public HTTPS Tunnel", x0, *y + 2, INK_PRIMARY, col);
        let seg_w = 176.min((cw - 120).max(120));
        let seg_x = x0 + cw - seg_w;
        let seg_r = RectI::new(seg_x, *y - 2, seg_w, 24);
        self.with_pm(|pm| fill_rr(pm, (seg_r.x as f32, seg_r.y as f32, seg_r.w as f32, seg_r.h as f32), 7.0, BG_INSET));
        let pw = (seg_w - 6) / 2;
        for (i, (pid, lbl)) in [("tailscale", "Tailscale"), ("cloudflared", "Cloudflare")].iter().enumerate() {
            let pr = RectI::new(seg_x + 2 + i as i32 * (pw + 2), seg_r.y + 2, pw, 20);
            let active = pref_prov == *pid;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), 5.0, if active { crate::ui::theme::ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (ptw, pth) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, pr.x + (pr.w - ptw) / 2, pr.y + (pr.h - pth) / 2, if active { ACCENT_SOFT_FG } else { INK_SECONDARY }, col);
            self.zone(pr, HitCmd::SelectTunnelProvider(pid));
        }
        *y += 27;

        let (prov_msg, prov_col) = Self::tunnel_provider_status(&self.settings.language, pref_prov, t_state, prov_installed, prov_logged_in);
        let prov_tr = self.truncate(self.font_small, prov_msg, cw);
        self.draw_text_clipped(self.font_small, &prov_tr, x0, *y, prov_col, col);
        *y += 19;

        if !enable_url.is_empty() {
            let half = (cw - 8) / 2;
            let b_retry = RectI::new(x0, *y, half, 29);
            let b_link = RectI::new(x0 + half + 8, *y, cw - half - 8, 29);
            self.draw_pill_btn(&b_retry, self.tr("Thử bật lại", "Retry", "重试"), BtnTone::Secondary, None);
            self.draw_pill_btn(&b_link, self.tr("Mở link bật Funnel", "Enable Funnel Link", "打开 Funnel 启用链接"), BtnTone::PrimaryCta, None);
            self.zone(b_retry, HitCmd::ToggleTunnel);
            self.zone(b_link, HitCmd::OpenExternalUrl(enable_url.to_string()));
        } else if t_active {
            let half = (cw - 8) / 2;
            let b_stop = RectI::new(x0, *y, half, 29);
            let b_copy = RectI::new(x0 + half + 8, *y, cw - half - 8, 29);
            self.draw_pill_btn(&b_stop, self.tr("Dừng Tunnel", "Stop Tunnel", "停止隧道"), BtnTone::SoftActive, None);
            self.draw_pill_btn(&b_copy, self.tr("Copy HTTPS URL", "Copy HTTPS URL", "复制 HTTPS 地址"), BtnTone::PrimaryCta, Some(IconKind::Copy));
            self.zone(b_stop, HitCmd::ToggleTunnel);
            self.zone(b_copy, HitCmd::CopyMcpUrl);
        } else {
            let b_tun = RectI::new(x0, *y, cw, 29);
            self.draw_pill_btn(&b_tun, self.tr("Bật Public HTTPS Tunnel (Auto-bật MCP)", "Start Public HTTPS Tunnel (Auto-start MCP)", "开启公网 HTTPS 隧道（自动启动 MCP）"), BtnTone::Secondary, None);
            self.zone(b_tun, HitCmd::ToggleTunnel);
        }
        *y += 35;

        let (t_lbl, t_col) = if !t_mcp_url.is_empty() {
            (format!("HTTPS: {t_mcp_url}"), OK_FG)
        } else if !t_err.is_empty() {
            let err_prefix = self.tr("Lỗi", "Error", "错误");
            (format!("{err_prefix}: {t_err}"), ERR_FG)
        } else {
            (self.tr(
                "Public URL: chưa kích hoạt (chỉ cần cho Gemini / Claude Web)",
                "Public URL: inactive (only needed for Gemini / Claude Web)",
                "公网 URL：未启用（仅 Gemini / Claude Web 需要）",
            ).to_string(), INK_MUTED)
        };
        let t_tr = self.truncate(self.font_small, &t_lbl, cw);
        self.draw_text_clipped(self.font_small, &t_tr, x0, *y, t_col, col);
        *y += 22;
    }

    fn draw_mcp_guide_box(
        &mut self,
        guide: RectI,
        mcp_st: &serde_json::Value,
        tool_count: u64,
        call_count: u64,
        last_tool: &str,
    ) {
        if guide.h < 66 {
            return;
        }
        self.with_pm(|pm| fill_rr_border(pm, (guide.x as f32, guide.y as f32, guide.w as f32, guide.h as f32), 8.0, BG_INSET, BORDER_INSET));
        let gx = guide.x + 10;
        let gw = guide.w - 20;
        self.draw_text_clipped(self.font_badge, self.tr("HƯỚNG DẪN KẾT NỐI NHANH", "QUICK CONNECTION GUIDE", "快速连接指南"), gx, guide.y + 8, ACCENT_SOFT_FG, guide);
        let steps = [
            self.tr("1. IDE / Desktop: Bật MCP -> Copy Config JSON dán vào config.", "1. IDE / Desktop: Start MCP -> Copy Config JSON into config.", "1. IDE / 桌面端：开启 MCP -> 复制配置 JSON 粘贴到配置。"),
            self.tr("2. Web AI (Gemini/Claude): Bật Tunnel -> Copy HTTPS URL.", "2. Web AI (Gemini/Claude): Start Tunnel -> Copy HTTPS URL.", "2. 网页 AI (Gemini/Claude)：开启隧道 -> 复制 HTTPS URL。"),
            self.tr("3. Nếu hỏi OAuth Passcode: dán Bearer Token (Copy Token).", "3. If asked for OAuth Passcode: paste Bearer Token (Copy Token).", "3. 若提示 OAuth 口令：粘贴 Bearer Token（复制令牌）。"),
        ];
        let mut sy = guide.y + 25;
        for line in steps {
            if sy + 16 > guide.y + guide.h - 6 {
                break;
            }
            let tr = self.truncate(self.font_small, line, gw);
            self.draw_text_clipped(self.font_small, &tr, gx, sy, INK_SECONDARY, guide);
            sy += 18;
        }
        let diags = crate::core::diagnostic_logs();
        if !diags.is_empty() && sy + 30 <= guide.y + guide.h - 18 {
            self.draw_text_clipped(
                self.font_badge,
                &format!("DIAGNOSTICS ({})", diags.len()),
                gx,
                sy + 2,
                WARN_FG,
                guide,
            );
            sy += 16;
            for entry in diags.iter().rev().take(5) {
                if sy + 15 > guide.y + guide.h - 18 {
                    break;
                }
                let tr = self.truncate(self.font_badge, entry, gw);
                self.draw_text_clipped(self.font_badge, &tr, gx, sy, ERR_FG, guide);
                sy += 14;
            }
        }
        if sy + 16 <= guide.y + guide.h - 4 {
            let max_chats = mcp_st.get("maxConcurrentChats").and_then(|v| v.as_u64()).unwrap_or(5);
            let max_cmds = mcp_st.get("maxCmdsPerChatPerMin").and_then(|v| v.as_u64()).unwrap_or(36);
            let max_global = mcp_st.get("maxGlobalCmdsPerMin").and_then(|v| v.as_u64()).unwrap_or(150);
            let latest_batch = self
                .mcp
                .tool_logs()
                .into_iter()
                .rev()
                .find(|e| e.tool == "mcp_batch")
                .map(|e| format!("Batch [{}]: {}", e.ts, e.target));
            let foot = if let Some(batch_line) = latest_batch {
                format!("{batch_line} · {call_count} calls · {tool_count} tools")
            } else if !last_tool.is_empty() {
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
            };
            let ftr = self.truncate(self.font_badge, &foot, gw);
            self.draw_text_clipped(self.font_badge, &ftr, gx, sy + 2, INK_MUTED, guide);
        }
    }

    fn draw_assistant_mcp_col(&mut self, col: RectI) {
        let mcp_st = self.mcp.status_json();
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(9);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let last_tool = mcp_st.get("lastTool").and_then(|v| v.as_str()).unwrap_or("");
        let tun = mcp_st.get("tunnel");
        let has_tunnel_url = !tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("").is_empty();

        let x0 = col.x + 14;
        let cw = (col.w - 28).max(160);
        let mut y = col.y + 12;

        self.draw_mcp_server_section(col, x0, cw, &mut y, &mcp_st, has_tunnel_url);
        self.with_pm(|pm| draw_line(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), 1.0, HAIRLINE));
        y += 8;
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
        let thin_w = 134.min((cw * 40) / 100);
        let ws_w = (cw - thin_w - 6).max(120);
        let ws_r = RectI::new(x0, y, ws_w, 22);
        let thin_r = RectI::new(x0 + ws_w + 6, y, cw - ws_w - 6, 22);
        let ws_tr = self.truncate(self.font_badge, &ws_lbl, ws_w - 28);
        self.draw_pill_btn(&ws_r, &ws_tr, ws_tone, Some(IconKind::FolderPlus));
        let thin_lbl = if compact_on {
            self.tr("Thin Schema: 3", "Thin Schema: 3", "精简模式: 3")
        } else {
            self.tr("Full Schema", "Full Schema", "完整模式")
        };
        self.draw_pill_btn(
            &thin_r,
            thin_lbl,
            if compact_on { BtnTone::SoftActive } else { BtnTone::Secondary },
            None,
        );
        self.zone(ws_r, HitCmd::Tab(StudioTab::Workspaces));
        self.zone(thin_r, HitCmd::ToggleMcpCompact);
        y += 26;

        let guide = RectI::new(x0, y, cw, (col.y + col.h - 10) - y);
        self.draw_mcp_guide_box(guide, &mcp_st, tool_count, call_count, last_tool);
    }
}
