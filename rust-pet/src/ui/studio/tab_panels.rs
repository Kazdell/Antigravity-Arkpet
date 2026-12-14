use std::time::Instant;

use crate::core::i18n::I18nStore;
use crate::core::settings::is_windows_startup_pointing_here;
use crate::platform::gfx::{
    draw_line, fill_circle, fill_rr, fill_rr_border, fill_rr_shadow, stroke_rr, stroke_top_rim,
    RectI,
};

use super::icons::{draw_icon, IconKind};
use super::layout::{compute_assistant, compute_companions, compute_quota, compute_shell, ShellLayout};
use super::theme::*;
use super::widgets::BtnTone;
use super::{HitCmd, StudioTab, StudioWindow};

impl StudioWindow {
    pub(super) fn render_canvas(&mut self) {
        self.canvas.fill(0);
        self.zones.clear();
        let (ww, wh) = (self.win_w, self.win_h);
        let shell = compute_shell(ww, wh);

        self.with_pm(|pm| {
            fill_rr(pm, (0.0, 0.0, ww as f32, wh as f32), 0.0, BG_CANVAS);
            fill_rr(pm, (shell.sidebar.x as f32, shell.sidebar.y as f32, shell.sidebar.w as f32, shell.sidebar.h as f32), 0.0, BG_RAIL);
            let rail_x = shell.sidebar.w as f32;
            draw_line(pm, (rail_x, 0.0), (rail_x, wh as f32), 1.0, HAIRLINE);
            draw_line(pm, (rail_x, shell.header.h as f32), (ww as f32, shell.header.h as f32), 1.0, HAIRLINE);
            stroke_rr(pm, (0.5, 0.5, ww as f32 - 1.0, wh as f32 - 1.0), 0.0, 1.0, BORDER_INSET);
        });

        self.draw_sidebar(&shell);
        self.draw_header(&shell);

        match self.tab {
            StudioTab::Catalog => self.draw_tab_catalog(shell.content),
            StudioTab::Assistant => self.draw_tab_assistant(shell.content),
            StudioTab::Companions => self.draw_tab_companions(shell.content),
            StudioTab::Quota => self.draw_tab_quota(shell.content),
            StudioTab::Settings => self.draw_tab_settings(shell.content),
        }

        if let Some((msg, ok, until)) = self.banner_msg.clone() {
            if Instant::now() < until {
                let bx = shell.content.x + 20;
                let by = wh - 46;
                let bw = shell.content.w - 40;
                let bg = if ok { [20, 48, 36, 244] } else { ERR_BG };
                let fg = if ok { OK_FG } else { ERR_FG };
                self.with_pm(|pm| {
                    fill_rr_shadow(pm, (bx as f32, by as f32, bw as f32, 32.0), 8.0, 110);
                    fill_rr(pm, (bx as f32, by as f32, bw as f32, 32.0), 8.0, bg);
                    stroke_top_rim(pm, (bx as f32, by as f32, bw as f32, 32.0), 8.0, TOP_RIM);
                });
                self.draw_text_clipped(self.font_small, &msg, bx + 14, by + 9, fg, RectI::new(bx, by, bw, 32));
            } else {
                self.banner_msg = None;
            }
        }

        self.surf.present_rgba(&self.canvas);
    }

    fn draw_header(&mut self, shell: &ShellLayout) {
        let title = match self.tab {
            StudioTab::Catalog => "Kho Nhân Vật",
            StudioTab::Assistant => "Trợ Lý & Gemini MCP",
            StudioTab::Companions => "Pet Phụ & Swarm",
            StudioTab::Quota => "Quota & Thống Kê",
            StudioTab::Settings => "Cài Đặt Desktop Pet",
        };
        self.draw_text(self.font_h1, title, shell.header.x + 18, 14, INK_PRIMARY);

        let (min_r, max_r, cls_r) = (shell.btn_min, shell.btn_max, shell.btn_close);
        let mh = min_r.contains(self.hover_pt.0, self.hover_pt.1);
        let xh = max_r.contains(self.hover_pt.0, self.hover_pt.1);
        let ch = cls_r.contains(self.hover_pt.0, self.hover_pt.1);
        let is_max = self.maximized;
        self.with_pm(|pm| {
            if mh { fill_rr(pm, (min_r.x as f32, min_r.y as f32, min_r.w as f32, min_r.h as f32), 7.0, BG_BTN_HOV); }
            if xh { fill_rr(pm, (max_r.x as f32, max_r.y as f32, max_r.w as f32, max_r.h as f32), 7.0, BG_BTN_HOV); }
            if ch { fill_rr(pm, (cls_r.x as f32, cls_r.y as f32, cls_r.w as f32, cls_r.h as f32), 7.0, [185, 28, 28, 230]); }
            draw_icon(pm, IconKind::Minimize, min_r.x as f32 + 15.0, min_r.y as f32 + 14.0, 13.0, INK_SECONDARY);
            draw_icon(pm, IconKind::Maximize(is_max), max_r.x as f32 + 15.0, max_r.y as f32 + 14.0, 13.0, INK_SECONDARY);
            draw_icon(pm, IconKind::Close, cls_r.x as f32 + 15.0, cls_r.y as f32 + 14.0, 13.0, if ch { INK_PRIMARY } else { INK_SECONDARY });
        });
        self.zone(min_r, HitCmd::Minimize);
        self.zone(max_r, HitCmd::ToggleMaximize);
        self.zone(cls_r, HitCmd::Close);
    }

    fn draw_sidebar(&mut self, shell: &ShellLayout) {
        let sw = shell.sidebar.w;
        self.with_pm(|pm| draw_icon(pm, IconKind::Sparkles, 24.0, 25.0, 15.0, ACCENT_SOFT_FG));
        self.draw_text(self.font_h1, "Pet Studio", 38, 16, INK_PRIMARY);
        self.draw_text(self.font_badge, "Antigravity ArkPet · Spine 3.8", 38, 36, INK_MUTED);

        self.draw_sidebar_active_card(sw);
        self.draw_sidebar_nav(sw);
        self.draw_sidebar_lang(sw);
    }

    fn draw_sidebar_active_card(&mut self, sw: i32) {
        let card = (12.0, 62.0, (sw - 24) as f32, 90.0);
        self.with_pm(|pm| {
            fill_rr(pm, card, 10.0, BG_CARD);
            stroke_top_rim(pm, card, 10.0, TOP_RIM);
        });
        let active_name = self.catalog.as_ref().and_then(|c| c.by_id.get(&self.settings.pet_id)).map(|v| v.name.clone())
            .unwrap_or_else(|| self.settings.pet_id.strip_prefix("ark:").unwrap_or(&self.settings.pet_id).to_string());
        let name_tr = self.truncate(self.font_h2, &active_name, sw - 46);
        self.draw_text(self.font_h2, &name_tr, 22, 71, INK_PRIMARY);

        let st_txt = if self.antigravity_open { "Online · Đồng bộ" } else { "Offline · Desktop" };
        let st_col = if self.antigravity_open { OK_FG } else { INK_MUTED };
        self.with_pm(|pm| fill_circle(pm, 26.0, 96.0, 3.2, st_col));
        self.draw_text(self.font_small, st_txt, 34, 90, st_col);

        let bw = (sw - 46) / 2;
        let vis_r = RectI::new(20, 116, bw, 26);
        let chat_r = RectI::new(20 + bw + 6, 116, bw, 26);
        self.draw_pill_btn(&vis_r, if self.pet_visible { "Ẩn Pet" } else { "Hiện Pet" }, BtnTone::Secondary, Some(IconKind::Eye(self.pet_visible)));
        self.draw_pill_btn(&chat_r, "Chat", BtnTone::Secondary, Some(IconKind::Chat));
        self.zone(vis_r, HitCmd::ToggleVisible);
        self.zone(chat_r, HitCmd::QuickChat);
    }

    fn draw_sidebar_nav(&mut self, sw: i32) {
        let total_ready = self.catalog.as_ref().map(|c| c.operator_groups.len() + c.boss_groups.len()).unwrap_or(0);
        let navs: [(StudioTab, IconKind, &str, String); 5] = [
            (StudioTab::Catalog, IconKind::Grid, "Kho Nhân Vật", format!("{total_ready}")),
            (StudioTab::Assistant, IconKind::Sparkles, "Trợ Lý & MCP", format!("{}", self.assistant.pending_count())),
            (StudioTab::Companions, IconKind::Users, "Pet Phụ & Swarm", format!("{}/3", self.settings.companion_pets.len())),
            (StudioTab::Quota, IconKind::Activity, "Quota & Thống Kê", self.metrics.quota_pct.map(|q| format!("{q:.0}%")).unwrap_or_else(|| "—".into())),
            (StudioTab::Settings, IconKind::Sliders, "Cài Đặt", String::new()),
        ];

        let mut ny = 172;
        for (tab, ico, lbl, badge) in navs {
            let r = RectI::new(12, ny, sw - 24, 36);
            let active = self.tab == tab;
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                if active {
                    fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 8.0, ACCENT_SOFT_BG);
                    fill_rr(pm, (r.x as f32 + 2.0, r.y as f32 + 8.0, 3.0, 20.0), 1.5, ACCENT_TOP);
                } else if hov {
                    fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 8.0, [255, 255, 255, 10]);
                }
                let icol = if active { ACCENT_SOFT_FG } else { INK_SECONDARY };
                draw_icon(pm, ico, r.x as f32 + 19.0, r.y as f32 + 18.0, 14.5, icol);
            });
            self.draw_text(self.font_body, lbl, r.x + 34, r.y + 10, if active { INK_PRIMARY } else { INK_SECONDARY });
            if !badge.is_empty() {
                let (bw, _) = self.measure(self.font_badge, &badge);
                self.draw_text(self.font_badge, &badge, r.x + r.w - bw - 10, r.y + 11, if active { ACCENT_SOFT_FG } else { INK_MUTED });
            }
            self.zone(r, HitCmd::Tab(tab));
            ny += 42;
        }
    }

    fn draw_sidebar_lang(&mut self, sw: i32) {
        let ly = self.win_h - 44;
        let track = RectI::new(12, ly, sw - 24, 30);
        self.with_pm(|pm| fill_rr(pm, (track.x as f32, track.y as f32, track.w as f32, track.h as f32), 8.0, BG_INSET));
        let lw = (track.w - 8) / 3;
        for (i, (code, lbl)) in [("vi", "VI"), ("en", "EN"), ("zh", "中文")].iter().enumerate() {
            let lr = RectI::new(track.x + 3 + i as i32 * (lw + 1), ly + 3, lw, 24);
            let active = I18nStore::normalize_lang(&self.settings.language) == *code;
            let hov = lr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (lr.x as f32, lr.y as f32, lr.w as f32, lr.h as f32), 6.0, if active { BG_CARD_SEL } else { BG_BTN_HOV }));
            }
            let (tw, th) = self.measure(self.font_small, lbl);
            self.draw_text(self.font_small, lbl, lr.x + (lr.w - tw) / 2, lr.y + (lr.h - th) / 2, if active { INK_PRIMARY } else { INK_SECONDARY });
            self.zone(lr, HitCmd::Lang((*code).to_string()));
        }
    }

    fn draw_tab_assistant(&mut self, content: RectI) {
        let l = compute_assistant(content);
        self.with_pm(|pm| {
            for card in [l.gemini_card, l.note_card, l.col_left, l.col_right] {
                fill_rr(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, BG_CARD);
                stroke_top_rim(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, HAIRLINE);
            }
            for ibox in [l.gemini_box, l.note_box] {
                fill_rr_border(pm, (ibox.x as f32, ibox.y as f32, ibox.w as f32, ibox.h as f32), 7.0, BG_INSET, BORDER_INSET);
            }
        });
        self.draw_text(self.font_h2, "Gửi nhanh sang Google Gemini App", l.gemini_card.x + 14, l.gemini_card.y + 10, INK_PRIMARY);
        if !self.edit_has_text(1) {
            self.draw_text_clipped(self.font_small, "Nhập câu hỏi / prompt muốn gửi sang Gemini...", l.gemini_box.x + 12, l.gemini_box.y + 8, INK_MUTED, l.gemini_box);
        }
        self.zone(l.gemini_box, HitCmd::FocusEdit(1));
        self.draw_pill_btn(&l.gemini_send, "Copy & Mở Gemini", BtnTone::PrimaryCta, None);
        self.draw_pill_btn(&l.gemini_open, "Mở Gemini App", BtnTone::Secondary, None);
        self.zone(l.gemini_send, HitCmd::GeminiHandoff);
        self.zone(l.gemini_open, HitCmd::OpenGemini);

        self.draw_text(self.font_h2, "Ghi chú hoặc Hẹn nhắc nhở (vd: 15m Nghỉ mắt · 18:30 Họp)", l.note_card.x + 14, l.note_card.y + 10, INK_PRIMARY);
        if !self.edit_has_text(2) {
            self.draw_text_clipped(self.font_small, "vd: 15m Nghỉ mắt · 18:30 Review code...", l.note_box.x + 12, l.note_box.y + 8, INK_MUTED, l.note_box);
        }
        self.zone(l.note_box, HitCmd::FocusEdit(2));
        self.draw_pill_btn(&l.note_add, "+ Lưu Ghi chú", BtnTone::Secondary, None);
        self.draw_pill_btn(&l.rem_add, "+ Hẹn Nhắc nhở", BtnTone::SoftActive, None);
        self.zone(l.note_add, HitCmd::AddNote);
        self.zone(l.rem_add, HitCmd::AddReminder);

        self.draw_assistant_left_col(l.col_left);
        self.draw_assistant_mcp_col(l.col_right);
    }

    fn draw_assistant_left_col(&mut self, col: RectI) {
        let notes = self.assistant.list_notes(12);
        let rems = self.assistant.list_reminders(false, 12);
        self.draw_text(self.font_h2, &format!("Nhắc nhở ({}) & Ghi chú ({})", rems.len(), notes.len()), col.x + 14, col.y + 12, INK_PRIMARY);

        let list_clip = RectI::new(col.x + 8, col.y + 38, col.w - 16, col.h - 46);
        let mut ly = list_clip.y - self.assist_scroll;
        for r in &rems {
            let rid = r.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = r.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if ly >= list_clip.y && ly + 28 <= list_clip.y + list_clip.h {
                self.with_pm(|pm| draw_icon(pm, IconKind::Clock, col.x as f32 + 21.0, ly as f32 + 14.0, 13.0, WARN_FG));
                let lbl = self.truncate(self.font_small, txt, col.w - 104);
                self.draw_text_clipped(self.font_small, &lbl, col.x + 34, ly + 7, WARN_FG, list_clip);
                let ok_r = RectI::new(col.x + col.w - 64, ly + 3, 24, 22);
                let dl_r = RectI::new(col.x + col.w - 36, ly + 3, 24, 22);
                self.draw_icon_btn(&ok_r, IconKind::Check, OK_FG);
                self.draw_icon_btn(&dl_r, IconKind::Trash, INK_MUTED);
                self.zone(ok_r, HitCmd::DoneRem(rid.clone()));
                self.zone(dl_r, HitCmd::DelRem(rid));
            }
            ly += 28;
        }
        for n in &notes {
            let nid = n.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let txt = n.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let pinned = n.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false);
            if ly >= list_clip.y && ly + 28 <= list_clip.y + list_clip.h {
                self.with_pm(|pm| draw_icon(pm, IconKind::Pin(pinned), col.x as f32 + 21.0, ly as f32 + 14.0, 12.5, if pinned { ACCENT_SOFT_FG } else { INK_MUTED }));
                let lbl = self.truncate(self.font_small, txt, col.w - 104);
                self.draw_text_clipped(self.font_small, &lbl, col.x + 34, ly + 7, INK_SECONDARY, list_clip);
                let pn_r = RectI::new(col.x + col.w - 64, ly + 3, 24, 22);
                let dl_r = RectI::new(col.x + col.w - 36, ly + 3, 24, 22);
                self.draw_icon_btn(&pn_r, IconKind::Pin(pinned), if pinned { ACCENT_SOFT_FG } else { INK_MUTED });
                self.draw_icon_btn(&dl_r, IconKind::Trash, INK_MUTED);
                self.zone(pn_r, HitCmd::PinNote(nid.clone()));
                self.zone(dl_r, HitCmd::DelNote(nid));
            }
            ly += 28;
        }
    }

    fn draw_assistant_mcp_col(&mut self, col: RectI) {
        let mcp_st = self.mcp.status_json();
        let running = self.mcp.is_running();
        let port = mcp_st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        let tool_count = mcp_st.get("toolCount").and_then(|v| v.as_u64()).unwrap_or(9);
        let call_count = mcp_st.get("callCount").and_then(|v| v.as_u64()).unwrap_or(0);
        let last_tool = mcp_st.get("lastTool").and_then(|v| v.as_str()).unwrap_or("");
        let passcode_set = mcp_st.get("passcodeConfigured").and_then(|v| v.as_bool()).unwrap_or(false);
        let oauth_n = self.assistant.oauth_connected_count();

        let tun = mcp_st.get("tunnel");
        let pref_prov = tun.and_then(|t| t.get("preferredProvider")).and_then(|v| v.as_str()).unwrap_or("tailscale");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let t_active = matches!(t_state, "running" | "starting");
        let t_mcp_url = tun.and_then(|t| t.get("mcpUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let t_err = tun.and_then(|t| t.get("error")).and_then(|v| v.as_str()).unwrap_or("");
        let enable_url = tun.and_then(|t| t.get("enableFunnelUrl")).and_then(|v| v.as_str()).unwrap_or("");
        let prov_info = tun.and_then(|t| t.get("providers")).and_then(|p| p.get(pref_prov));
        let prov_installed = prov_info.and_then(|p| p.get("installed")).and_then(|v| v.as_bool()).unwrap_or(false);
        let prov_logged_in = prov_info.and_then(|p| p.get("loggedIn")).and_then(|v| v.as_bool()).unwrap_or(false);

        let x0 = col.x + 14;
        let cw = (col.w - 28).max(160);
        let mut y = col.y + 12;

        self.draw_text(self.font_h2, "MCP Server & Kết nối AI", x0, y, INK_PRIMARY);
        let tel_lbl = format!("{tool_count} tools · {call_count} calls");
        let (tw, _) = self.measure(self.font_badge, &tel_lbl);
        self.draw_text_clipped(self.font_badge, &tel_lbl, col.x + col.w - tw - 14, y + 2, if running { OK_FG } else { INK_MUTED }, col);
        y += 22;

        let st_line = if running {
            format!("Đang chạy · http://127.0.0.1:{port}/mcp")
        } else {
            "Đang tắt · nhấn Bật MCP để nhận kết nối".to_string()
        };
        let st_tr = self.truncate(self.font_small, &st_line, cw - 16);
        self.with_pm(|pm| fill_circle(pm, x0 as f32 + 5.0, y as f32 + 7.0, 3.5, if running { OK_FG } else { INK_MUTED }));
        self.draw_text_clipped(self.font_small, &st_tr, x0 + 14, y, if running { OK_FG } else { INK_SECONDARY }, col);
        y += 18;

        let auth_kind = if passcode_set { "Passcode riêng" } else { "Bearer Token" };
        let oauth_line = format!("OAuth: {oauth_n} client · Auth: {auth_kind}");
        let oauth_max_w = if oauth_n > 0 { cw - 86 } else { cw };
        let oauth_tr = self.truncate(self.font_small, &oauth_line, oauth_max_w);
        self.draw_text_clipped(self.font_small, &oauth_tr, x0, y, INK_MUTED, col);
        if oauth_n > 0 {
            let b_rev = RectI::new(col.x + col.w - 92, y - 3, 78, 21);
            self.draw_pill_btn(&b_rev, "Thu hồi", BtnTone::Secondary, None);
            self.zone(b_rev, HitCmd::RevokeMcpOauth);
        }
        y += 22;

        let power_w = (cw * 54) / 100;
        let cfg_w = cw - power_w - 8;
        let b_mcp = RectI::new(x0, y, power_w, 30);
        let b_cfg = RectI::new(x0 + power_w + 8, y, cfg_w, 30);
        self.draw_pill_btn(
            &b_mcp,
            if running { "Đang chạy · Tắt" } else { "Bật MCP Server" },
            if running { BtnTone::SoftSuccess } else { BtnTone::PrimaryCta },
            None,
        );
        self.draw_pill_btn(&b_cfg, "Copy Config JSON", BtnTone::AccentOutline, Some(IconKind::Copy));
        self.zone(b_mcp, HitCmd::ToggleMcp);
        self.zone(b_cfg, HitCmd::CopyMcpConfig);
        y += 36;

        let bw3 = (cw - 12) / 3;
        let b_url = RectI::new(x0, y, bw3, 27);
        let b_tok = RectI::new(x0 + bw3 + 6, y, bw3, 27);
        let b_rot = RectI::new(x0 + (bw3 + 6) * 2, y, cw - (bw3 + 6) * 2, 27);
        let url_lbl = if !t_mcp_url.is_empty() { "Copy HTTPS" } else { "Copy URL" };
        self.draw_pill_btn(&b_url, url_lbl, BtnTone::Secondary, Some(IconKind::Copy));
        self.draw_pill_btn(&b_tok, "Copy Token", BtnTone::Secondary, Some(IconKind::Copy));
        self.draw_pill_btn(&b_rot, "Đổi Token", BtnTone::Secondary, None);
        self.zone(b_url, HitCmd::CopyMcpUrl);
        self.zone(b_tok, HitCmd::CopyMcpToken);
        self.zone(b_rot, HitCmd::RotateMcpToken);
        y += 35;

        self.with_pm(|pm| draw_line(pm, (x0 as f32, y as f32), ((x0 + cw) as f32, y as f32), 1.0, HAIRLINE));
        y += 8;

        self.draw_text_clipped(self.font_h2, "Public HTTPS Tunnel", x0, y + 2, INK_PRIMARY, col);
        let seg_w = 176.min((cw - 120).max(120));
        let seg_x = x0 + cw - seg_w;
        let seg_r = RectI::new(seg_x, y - 2, seg_w, 24);
        self.with_pm(|pm| fill_rr(pm, (seg_r.x as f32, seg_r.y as f32, seg_r.w as f32, seg_r.h as f32), 7.0, BG_INSET));
        let pw = (seg_w - 6) / 2;
        for (i, (pid, lbl)) in [("tailscale", "Tailscale"), ("cloudflared", "Cloudflare")].iter().enumerate() {
            let pr = RectI::new(seg_x + 2 + i as i32 * (pw + 2), seg_r.y + 2, pw, 20);
            let active = pref_prov == *pid;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), 5.0, if active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (ptw, pth) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, pr.x + (pr.w - ptw) / 2, pr.y + (pr.h - pth) / 2, if active { ACCENT_SOFT_FG } else { INK_SECONDARY }, col);
            self.zone(pr, HitCmd::SelectTunnelProvider(pid));
        }
        y += 27;

        let (prov_msg, prov_col) = if t_state == "running" {
            let desc = if pref_prov == "cloudflared" {
                "Cloudflare Quick Tunnel đang mở (URL tạm thời)"
            } else {
                "Tailscale Funnel đang mở (URL HTTPS cố định)"
            };
            (desc, OK_FG)
        } else if t_state == "starting" {
            ("Đang khởi tạo đường hầm HTTPS... vui lòng đợi", ACCENT_SOFT_FG)
        } else if pref_prov == "tailscale" {
            if !prov_installed {
                ("Chưa cài Tailscale · Hãy chuyển sang Cloudflare", WARN_FG)
            } else if !prov_logged_in {
                ("Tailscale chưa Sign in · Mở app Tailscale hoặc chọn Cloudflare", WARN_FG)
            } else {
                ("Tailscale đã đăng nhập · Sẵn sàng bật Funnel", INK_SECONDARY)
            }
        } else if !prov_installed {
            ("Chưa có cloudflared.exe · Cài cloudflared hoặc dùng Tailscale", WARN_FG)
        } else {
            ("Cloudflare sẵn sàng · Không cần tài khoản", INK_SECONDARY)
        };
        let prov_tr = self.truncate(self.font_small, prov_msg, cw);
        self.draw_text_clipped(self.font_small, &prov_tr, x0, y, prov_col, col);
        y += 19;

        if !enable_url.is_empty() {
            let half = (cw - 8) / 2;
            let b_retry = RectI::new(x0, y, half, 29);
            let b_link = RectI::new(x0 + half + 8, y, cw - half - 8, 29);
            self.draw_pill_btn(&b_retry, "Thử bật lại", BtnTone::Secondary, None);
            self.draw_pill_btn(&b_link, "Mở link bật Funnel", BtnTone::PrimaryCta, None);
            self.zone(b_retry, HitCmd::ToggleTunnel);
            self.zone(b_link, HitCmd::OpenExternalUrl(enable_url.to_string()));
        } else if t_active {
            let half = (cw - 8) / 2;
            let b_stop = RectI::new(x0, y, half, 29);
            let b_copy = RectI::new(x0 + half + 8, y, cw - half - 8, 29);
            self.draw_pill_btn(&b_stop, "Dừng Tunnel", BtnTone::SoftActive, None);
            self.draw_pill_btn(&b_copy, "Copy HTTPS URL", BtnTone::PrimaryCta, Some(IconKind::Copy));
            self.zone(b_stop, HitCmd::ToggleTunnel);
            self.zone(b_copy, HitCmd::CopyMcpUrl);
        } else {
            let b_tun = RectI::new(x0, y, cw, 29);
            self.draw_pill_btn(&b_tun, "Bật Public HTTPS Tunnel (Auto-bật MCP)", BtnTone::Secondary, None);
            self.zone(b_tun, HitCmd::ToggleTunnel);
        }
        y += 35;

        let (t_lbl, t_col) = if !t_mcp_url.is_empty() {
            (format!("HTTPS: {t_mcp_url}"), OK_FG)
        } else if !t_err.is_empty() {
            (format!("Lỗi: {t_err}"), ERR_FG)
        } else {
            ("Public URL: chưa kích hoạt (chỉ cần cho Gemini / Claude Web)".to_string(), INK_MUTED)
        };
        let t_tr = self.truncate(self.font_small, &t_lbl, cw);
        self.draw_text_clipped(self.font_small, &t_tr, x0, y, t_col, col);
        y += 22;

        let guide_h = (col.y + col.h - 10) - y;
        if guide_h >= 66 {
            let guide = RectI::new(x0, y, cw, guide_h);
            self.with_pm(|pm| fill_rr_border(pm, (guide.x as f32, guide.y as f32, guide.w as f32, guide.h as f32), 8.0, BG_INSET, BORDER_INSET));
            let gx = guide.x + 10;
            let gw = guide.w - 20;
            self.draw_text_clipped(self.font_badge, "HƯỚNG DẪN KẾT NỐI NHANH", gx, guide.y + 8, ACCENT_SOFT_FG, guide);
            let steps = [
                "1. IDE / Desktop: Bật MCP -> Copy Config JSON dán vào config.",
                "2. Web AI (Gemini/Claude): Bật Tunnel -> Copy HTTPS URL.",
                "3. Nếu hỏi OAuth Passcode: dán Bearer Token (Copy Token).",
            ];
            let mut sy = guide.y + 25;
            for line in steps {
                if sy + 16 > guide.y + guide.h - 6 { break; }
                let tr = self.truncate(self.font_small, line, gw);
                self.draw_text_clipped(self.font_small, &tr, gx, sy, INK_SECONDARY, guide);
                sy += 18;
            }
            if sy + 16 <= guide.y + guide.h - 4 {
                let foot = if !last_tool.is_empty() {
                    format!("Gần nhất: {last_tool} · {call_count} lượt gọi · OAuth 2.1 PKCE")
                } else {
                    "Streamable HTTP 2025-03-26 · OAuth 2.1 PKCE · 9 tools".to_string()
                };
                let ftr = self.truncate(self.font_badge, &foot, gw);
                self.draw_text_clipped(self.font_badge, &ftr, gx, sy + 2, INK_MUTED, guide);
            }
        }
    }

    fn draw_tab_companions(&mut self, content: RectI) {
        let l = compute_companions(content);
        self.draw_text(self.font_h2, "Nuôi tối đa 3 Pet phụ chạy cùng trên Desktop", l.action_row.x, l.action_row.y + 2, INK_SECONDARY);
        let b_add = RectI::new(l.action_row.x, l.action_row.y + 26, 178, 30);
        let b_clr = RectI::new(l.action_row.x + 188, l.action_row.y + 26, 118, 30);
        self.draw_pill_btn(&b_add, "+ Thả Pet ngẫu nhiên", BtnTone::PrimaryCta, None);
        self.draw_pill_btn(&b_clr, "Gỡ tất cả", BtnTone::Secondary, None);
        self.zone(b_add, HitCmd::AddRandCompanion);
        self.zone(b_clr, HitCmd::ClearCompanions);

        for (i, slot) in l.slots.iter().enumerate() {
            self.with_pm(|pm| {
                fill_rr(pm, (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32), 10.0, BG_CARD);
                stroke_top_rim(pm, (slot.x as f32, slot.y as f32, slot.w as f32, slot.h as f32), 10.0, HAIRLINE);
            });
            self.draw_text(self.font_badge, &format!("SLOT {}", i + 1), slot.x + 14, slot.y + 14, INK_MUTED);
            if let Some(pid) = self.settings.companion_pets.get(i).cloned() {
                let nm = self.catalog.as_ref().and_then(|c| c.by_id.get(&pid)).map(|v| v.name.clone()).unwrap_or_else(|| pid.clone());
                let tr = self.truncate(self.font_h2, &nm, slot.w - 28);
                self.draw_text(self.font_h2, &tr, slot.x + 14, slot.y + 44, INK_PRIMARY);
                let rem_r = RectI::new(slot.x + 14, slot.y + slot.h - 42, slot.w - 28, 28);
                self.draw_pill_btn(&rem_r, "Gỡ Pet này", BtnTone::Secondary, Some(IconKind::Trash));
                self.zone(rem_r, HitCmd::RemoveCompanion(pid));
            } else {
                self.draw_text(self.font_small, "Trống — chọn từ Kho", slot.x + 14, slot.y + 56, INK_MUTED);
            }
        }

        let sw = l.swarm_card;
        self.with_pm(|pm| {
            fill_rr(pm, (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32), 10.0, BG_CARD);
            stroke_top_rim(pm, (sw.x as f32, sw.y as f32, sw.w as f32, sw.h as f32), 10.0, HAIRLINE);
        });
        self.draw_text(self.font_h2, "Swarm Worker Companions tự động", sw.x + 16, sw.y + 16, INK_PRIMARY);
        self.draw_text(self.font_small, &format!("Hiện có {} Swarm workers đang chạy.", self.metrics.active_swarms.len()), sw.x + 16, sw.y + 44, INK_SECONDARY);
        let sw_r = RectI::new(sw.x + sw.w - 116, sw.y + 25, 100, 32);
        self.draw_pill_btn(&sw_r, if self.settings.swarm_companions { "Đang BẬT" } else { "Đang TẮT" }, if self.settings.swarm_companions { BtnTone::SoftActive } else { BtnTone::Secondary }, None);
        self.zone(sw_r, HitCmd::ToggleSwarmCompanions);
    }

    fn draw_tab_quota(&mut self, content: RectI) {
        let l = compute_quota(content);
        let meta = [
            (format!("Model Quota ({})", self.metrics.quota_label), self.metrics.quota_pct, [52, 211, 153, 240]),
            (format!("Context Window ({})", self.metrics.ctx_cap_label), self.metrics.ctx_pct, [96, 165, 250, 240]),
            ("Prompt Cache Hit".into(), self.metrics.cache_pct, [45, 212, 191, 240]),
        ];
        for (i, card) in l.cards.iter().enumerate() {
            let (title, pct_opt, col) = &meta[i];
            let frac = pct_opt.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;
            self.with_pm(|pm| {
                fill_rr(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, BG_CARD);
                stroke_top_rim(pm, (card.x as f32, card.y as f32, card.w as f32, card.h as f32), 10.0, HAIRLINE);
                fill_rr(pm, ((card.x + 14) as f32, (card.y + 82) as f32, (card.w - 28) as f32, 7.0), 3.5, BG_INSET);
                if frac > 0.01 {
                    fill_rr(pm, ((card.x + 14) as f32, (card.y + 82) as f32, ((card.w - 28) as f32 * frac).max(7.0), 7.0), 3.5, *col);
                }
            });
            self.draw_text(self.font_small, title, card.x + 14, card.y + 14, INK_SECONDARY);
            let val = pct_opt.map(|p| format!("{p:.0}%")).unwrap_or_else(|| "—".into());
            self.draw_text(self.font_h1, &val, card.x + 14, card.y + 42, INK_PRIMARY);
        }

        let hc = l.history_card;
        self.with_pm(|pm| {
            fill_rr(pm, (hc.x as f32, hc.y as f32, hc.w as f32, hc.h as f32), 10.0, BG_CARD);
            stroke_top_rim(pm, (hc.x as f32, hc.y as f32, hc.w as f32, hc.h as f32), 10.0, HAIRLINE);
        });
        let summary = format!("Lượt vỗ đầu: {}   ·   Nhắc nhở chờ: {}   ·   Swarm đang chạy: {}", self.settings.pet_count, self.assistant.pending_count(), self.metrics.active_swarms.len());
        self.draw_text(self.font_h2, &summary, hc.x + 16, hc.y + 16, INK_PRIMARY);
        self.draw_text(self.font_badge, "PHIÊN LÀM VIỆC GẦN ĐÂY", hc.x + 16, hc.y + 48, INK_MUTED);

        let conv_lines: Vec<String> = self.metrics.recent_conversations.iter().take(12).map(|c| format!("• {} ({} tok)", c.title, c.used)).collect();
        let mut cy = hc.y + 72;
        for line in conv_lines {
            if cy + 24 > hc.y + hc.h - 10 { break; }
            let tr = self.truncate(self.font_small, &line, hc.w - 36);
            self.draw_text_clipped(self.font_small, &tr, hc.x + 16, cy, INK_SECONDARY, hc);
            cy += 26;
        }
        if self.metrics.recent_conversations.is_empty() {
            self.draw_text(self.font_small, "Chưa có dữ liệu phiên từ Antigravity snapshot.", hc.x + 16, hc.y + 76, INK_MUTED);
        }
    }

    fn draw_settings_seg_row(&mut self, x0: i32, cw: i32, y: i32, clip: RectI, label: &str, items: &[(&str, bool, HitCmd)]) {
        if y + 36 <= clip.y || y >= clip.y + clip.h { return; }
        self.draw_text_clipped(self.font_h2, label, x0 + 12, y + 8, INK_PRIMARY, clip);
        let seg_w = 324;
        let sx = x0 + cw - seg_w - 8;
        if y >= clip.y && y + 32 <= clip.y + clip.h {
            self.with_pm(|pm| fill_rr(pm, (sx as f32, y as f32, seg_w as f32, 32.0), 8.0, BG_INSET));
            let iw = (seg_w - 8) / items.len() as i32;
            for (i, (lbl, active, cmd)) in items.iter().enumerate() {
                let r = RectI::new(sx + 3 + i as i32 * (iw + 1), y + 3, iw, 26);
                let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
                if *active || hov {
                    self.with_pm(|pm| fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 6.0, if *active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
                }
                let (tw, th) = self.measure(self.font_small, lbl);
                self.draw_text_clipped(self.font_small, lbl, r.x + (r.w - tw) / 2, r.y + (r.h - th) / 2, if *active { ACCENT_SOFT_FG } else { INK_SECONDARY }, clip);
                self.zone(r, cmd.clone());
            }
        }
    }

    fn draw_tab_settings(&mut self, content: RectI) {
        let clip = RectI::new(content.x + 18, content.y + 10, content.w - 36, content.h - 24);
        self.set_scroll = self.set_scroll.clamp(0, 360);
        let mut y = clip.y - self.set_scroll;

        self.with_pm(|pm| {
            fill_rr(pm, (clip.x as f32, clip.y as f32, clip.w as f32, clip.h as f32), 10.0, BG_CARD);
            stroke_top_rim(pm, (clip.x as f32, clip.y as f32, clip.w as f32, clip.h as f32), 10.0, HAIRLINE);
        });

        let (x0, cw) = (clip.x, clip.w);
        y += 12;

        let hud_st = self.settings.desktop_hud_style.as_str();
        self.draw_settings_seg_row(
            x0, cw, y, clip, "Kiểu số liệu Desktop HUD",
            &[
                ("Trên đầu", hud_st != "right" && hud_st != "off", HitCmd::SetHudStyle("top")),
                ("Bên phải", hud_st == "right", HitCmd::SetHudStyle("right")),
                ("Ẩn", hud_st == "off", HitCmd::SetHudStyle("off")),
            ],
        );
        y += 40;
        self.draw_settings_seg_row(
            x0, cw, y, clip, "Kích thước nhân vật",
            &[
                ("Nhỏ 128px", self.settings.desktop_size <= 136, HitCmd::SetSize(128)),
                ("Vừa 152px", self.settings.desktop_size > 136 && self.settings.desktop_size <= 168, HitCmd::SetSize(152)),
                ("Lớn 184px", self.settings.desktop_size > 168, HitCmd::SetSize(184)),
            ],
        );
        y += 40;
        let ap = &self.settings.pet_approval_mode;
        self.draw_settings_seg_row(
            x0, cw, y, clip, "Duyệt lệnh IDE trên Pet",
            &[
                ("Auto", ap.eq_ignore_ascii_case("auto"), HitCmd::SetApprovalMode("auto")),
                ("Risky", ap.eq_ignore_ascii_case("risky"), HitCmd::SetApprovalMode("risky")),
                ("All", ap.eq_ignore_ascii_case("all"), HitCmd::SetApprovalMode("all")),
                ("Off", ap.eq_ignore_ascii_case("off"), HitCmd::SetApprovalMode("off")),
            ],
        );
        y += 46;

        let toggles: [(&str, &str, bool); 16] = [
            ("alwaysOnTop", "Luôn nổi trên cùng (Always on Top)", self.settings.always_on_top),
            ("freeRoam", "Đi lại tự do (Free Roam)", self.settings.free_roam),
            ("windowPhysics", "Trọng lực & Đứng trên nóc cửa sổ", self.settings.window_physics),
            ("multiMonitor", "Đi xuyên đa màn hình", self.settings.multi_monitor),
            ("showShadow", "Bóng đổ chân thực", self.settings.show_shadow),
            ("autoHideFullscreen", "Tự ẩn khi mở Fullscreen thật", self.settings.auto_hide_fullscreen),
            ("ghostMode", "Ghost Mode (Xuyên chuột · Giữ Alt)", self.settings.ghost_mode),
            ("snapToTaskbar", "Bám mép thanh Taskbar", self.settings.snap_to_taskbar),
            ("hideMetricsOffline", "Ẩn số liệu khi đóng Antigravity", self.settings.hide_metrics_offline),
            ("soundAlert", "Âm báo nhẹ khi có nhắc nhở / duyệt", self.settings.sound_alert),
            ("wakeAntigravityOnChat", "Tự đánh thức Antigravity khi chat", self.settings.wake_antigravity_on_chat),
            ("showBubble", "Hiện bong bóng thoại của Pet", self.settings.show_bubble),
            ("showDesktopQuotaRing", "Hiện Model Quota (%) trên HUD", self.settings.show_desktop_quota_ring),
            ("showDesktopCtxRing", "Hiện Context Window trên HUD", self.settings.show_desktop_ctx_ring),
            ("showDesktopCacheRing", "Hiện Cache Hit (%) trên HUD", self.settings.show_desktop_cache_ring),
            ("staticIdle", "Đứng yên tiết kiệm CPU", self.settings.static_idle),
        ];

        for (key, lbl, val) in toggles {
            self.draw_toggle_row(RectI::new(x0 + 4, y, cw - 8, 32), clip, lbl, val, HitCmd::ToggleSetting(key));
            y += 33;
        }
        let val = is_windows_startup_pointing_here();
        self.draw_toggle_row(RectI::new(x0 + 4, y, cw - 8, 32), clip, "Chạy cùng Windows (Startup Rust Pet)", val, HitCmd::ToggleStartup);
    }

    fn draw_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        if r.y < clip.y + 4 || r.y + r.h > clip.y + clip.h - 4 { return; }
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            draw_line(pm, (r.x as f32 + 8.0, r.y as f32), ((r.x + r.w - 8) as f32, r.y as f32), 1.0, HAIRLINE);
            if hov {
                fill_rr(pm, (r.x as f32, r.y as f32 + 1.0, r.w as f32, r.h as f32 - 2.0), 6.0, [255, 255, 255, 10]);
            }
            let (sw_x, sw_y) = ((r.x + r.w - 46) as f32, (r.y + 8) as f32);
            fill_rr(pm, (sw_x, sw_y, 34.0, 16.0), 8.0, if val { TOGGLE_ON_BG } else { [46, 54, 72, 240] });
            fill_circle(pm, if val { sw_x + 26.0 } else { sw_x + 8.0 }, sw_y + 8.0, 5.5, INK_PRIMARY);
        });
        self.draw_text_clipped(self.font_body, label, r.x + 12, r.y + 7, INK_PRIMARY, clip);
        self.zone(r, cmd);
    }
}
