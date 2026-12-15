use std::time::Instant;

use crate::core::i18n::I18nStore;
use crate::platform::gfx::{
    draw_line, fill_circle, fill_rr, fill_rr_shadow, stroke_rr, stroke_top_rim, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    ACCENT_SOFT_BG, ACCENT_SOFT_FG, ACCENT_TOP, BG_BTN_HOV, BG_CANVAS, BG_CARD, BG_CARD_SEL,
    BG_INSET, BG_RAIL, BORDER_INSET, ERR_BG, ERR_FG, HAIRLINE, INK_MUTED, INK_PRIMARY,
    INK_SECONDARY, OK_FG, TOGGLE_ON_BG, TOP_RIM,
};

use super::layout::ShellLayout;
use super::widgets::BtnTone;
use super::{HitCmd, StudioTab, StudioWindow};

impl StudioWindow {
    pub(super) fn render_canvas(&mut self) {
        self.canvas.fill(0);
        self.zones.clear();
        self.scrollbar_tracks.clear();
        let (ww, wh) = (self.win_w, self.win_h);
        let shell = self.layouts().shell;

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
            StudioTab::Workspaces => self.draw_tab_workspaces(shell.content),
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

    pub(super) fn render_preview_only(&mut self) -> RectI {
        let l = self.layouts().catalog;
        let box_r = self.draw_preview_box_only(l.inspector);
        self.surf.present_rgba_rect(&self.canvas, box_r);
        box_r
    }

    fn draw_header(&mut self, shell: &ShellLayout) {
        let title = match self.tab {
            StudioTab::Catalog => self.tr("Kho Nhân Vật", "Character Catalog", "角色库"),
            StudioTab::Assistant => self.tr("Trợ Lý & Gemini MCP", "Assistant & Gemini MCP", "助手与 Gemini MCP"),
            StudioTab::Workspaces => self.tr("Workspaces & Quyền MCP", "Workspaces & MCP Permissions", "工作区与 MCP 权限"),
            StudioTab::Companions => self.tr("Pet Phụ & Swarm", "Companions & Swarm", "副宠与 Swarm"),
            StudioTab::Quota => self.tr("Quota & Thống Kê", "Quota & Usage Stats", "配额与统计"),
            StudioTab::Settings => self.tr("Cài Đặt Desktop Pet", "Desktop Pet Settings", "桌面宠物设置"),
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
        self.with_pm(|pm| draw_icon(pm, IconKind::Paw, 24.0, 25.0, 15.0, ACCENT_SOFT_FG));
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

        let st_txt = if self.antigravity_open {
            self.tr("Online · Đồng bộ", "Online · Synced", "在线 · 已同步")
        } else {
            self.tr("Offline · Desktop", "Offline · Desktop", "离线 · 仅桌面")
        };
        let st_col = if self.antigravity_open { OK_FG } else { INK_MUTED };
        self.with_pm(|pm| fill_circle(pm, 26.0, 96.0, 3.2, st_col));
        self.draw_text(self.font_small, st_txt, 34, 90, st_col);

        let bw = (sw - 46) / 2;
        let vis_r = RectI::new(20, 116, bw, 26);
        let chat_r = RectI::new(20 + bw + 6, 116, bw, 26);
        let vis_lbl = if self.pet_visible {
            self.tr("Ẩn Pet", "Hide Pet", "隐藏")
        } else {
            self.tr("Hiện Pet", "Show Pet", "显示")
        };
        let chat_lbl = self.tr("Chat", "Chat", "聊天");
        self.draw_pill_btn(&vis_r, vis_lbl, BtnTone::Secondary, Some(IconKind::Eye(self.pet_visible)));
        self.draw_pill_btn(&chat_r, chat_lbl, BtnTone::Secondary, Some(IconKind::Chat));
        self.zone(vis_r, HitCmd::ToggleVisible);
        self.zone(chat_r, HitCmd::QuickChat);
    }

    fn draw_sidebar_nav_item(
        &mut self,
        r: RectI,
        tab: StudioTab,
        ico: IconKind,
        lbl: &str,
        badge: &str,
    ) {
        let active = self.tab == tab;
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            if active {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 8.0, ACCENT_SOFT_BG);
                fill_rr(pm, (r.x as f32 + 2.0, r.y as f32 + 7.0, 3.0, 20.0), 1.5, ACCENT_TOP);
            } else if hov {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 8.0, [255, 255, 255, 10]);
            }
            let icol = if active { ACCENT_SOFT_FG } else { INK_SECONDARY };
            draw_icon(pm, ico, r.x as f32 + 19.0, r.y as f32 + 17.0, 14.5, icol);
        });
        self.draw_text(self.font_body, lbl, r.x + 34, r.y + 9, if active { INK_PRIMARY } else { INK_SECONDARY });
        if !badge.is_empty() {
            let (bw, _) = self.measure(self.font_badge, badge);
            self.draw_text(self.font_badge, badge, r.x + r.w - bw - 10, r.y + 10, if active { ACCENT_SOFT_FG } else { INK_MUTED });
        }
        self.zone(r, HitCmd::Tab(tab));
    }

    fn draw_sidebar_nav(&mut self, sw: i32) {
        let total_ready = self.catalog.as_ref().map(|c| c.operator_groups.len() + c.boss_groups.len()).unwrap_or(0);
        let ws_count = self.assistant.list_workspaces().len();
        let navs: [(StudioTab, IconKind, &str, String); 6] = [
            (StudioTab::Catalog, IconKind::Grid, self.tr("Kho Nhân Vật", "Catalog", "角色库"), format!("{total_ready}")),
            (StudioTab::Assistant, IconKind::Bot, self.tr("Trợ Lý & MCP", "Assistant & MCP", "助手与 MCP"), format!("{}", self.assistant.pending_count())),
            (StudioTab::Workspaces, IconKind::FolderPlus, self.tr("Workspaces", "Workspaces", "工作区"), format!("{ws_count}")),
            (StudioTab::Companions, IconKind::Users, self.tr("Pet Phụ & Swarm", "Swarm Pets", "副宠与 Swarm"), format!("{}/{}", self.settings.companion_pets.len(), self.settings.swarm_max_companions.clamp(1, 5))),
            (StudioTab::Quota, IconKind::Activity, self.tr("Quota & Thống Kê", "Quota & Stats", "配额与统计"), self.metrics.quota_pct.map(|q| format!("{q:.0}%")).unwrap_or_else(|| "—".into())),
            (StudioTab::Settings, IconKind::Sliders, self.tr("Cài Đặt", "Settings", "设置"), String::new()),
        ];

        let mut ny = 166;
        for (tab, ico, lbl, badge) in navs {
            self.draw_sidebar_nav_item(RectI::new(12, ny, sw - 24, 34), tab, ico, lbl, &badge);
            ny += 40;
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

    pub(super) fn draw_settings_seg_compact(&mut self, row: RectI, clip: RectI, label: &str, seg_w: i32, items: &[(&str, bool, HitCmd)]) {
        let (x0, y, cw) = (row.x, row.y, row.w);
        if y < clip.y + 2 || y + 30 > clip.y + clip.h - 2 { return; }
        let sw = seg_w.min((cw - 140).max(160));
        let lbl_tr = self.truncate(self.font_small, label, (cw - sw - 28).max(90));
        self.draw_text_clipped(self.font_small, &lbl_tr, x0 + 14, y + 7, INK_PRIMARY, clip);
        let sx = x0 + cw - sw - 12;
        self.with_pm(|pm| fill_rr(pm, (sx as f32, y as f32, sw as f32, 28.0), 7.0, BG_INSET));
        let iw = (sw - 6) / items.len().max(1) as i32;
        for (i, (lbl, active, cmd)) in items.iter().enumerate() {
            let r = RectI::new(sx + 2 + i as i32 * (iw + 1), y + 2, iw, 24);
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if *active || hov {
                self.with_pm(|pm| fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 5.0, if *active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (tw, th) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, r.x + (r.w - tw) / 2, r.y + (r.h - th) / 2, if *active { ACCENT_SOFT_FG } else { INK_SECONDARY }, clip);
            self.zone(r, cmd.clone());
        }
    }

    fn draw_toggle_row_styled(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd, clean: bool) {
        let pad = if clean { 2 } else { 4 };
        if r.y < clip.y + pad || r.y + r.h > clip.y + clip.h - pad {
            return;
        }
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            if !clean {
                draw_line(pm, (r.x as f32 + 8.0, r.y as f32), ((r.x + r.w - 8) as f32, r.y as f32), 1.0, HAIRLINE);
            }
            if hov {
                let (hy, hh, rad) = if clean { (r.y as f32, r.h as f32, 7.0) } else { (r.y as f32 + 1.0, r.h as f32 - 2.0, 6.0) };
                fill_rr(pm, (r.x as f32, hy, r.w as f32, hh), rad, [255, 255, 255, 10]);
            }
            let (sw_x, sw_y, sw_w, knob_r, on_dx) = if clean {
                ((r.x + r.w - 44) as f32, (r.y + 7) as f32, 32.0, 5.2, 24.0)
            } else {
                ((r.x + r.w - 46) as f32, (r.y + 8) as f32, 34.0, 5.5, 26.0)
            };
            fill_rr(pm, (sw_x, sw_y, sw_w, 16.0), 8.0, if val { TOGGLE_ON_BG } else { [46, 54, 72, 240] });
            fill_circle(pm, if val { sw_x + on_dx } else { sw_x + 8.0 }, sw_y + 8.0, knob_r, INK_PRIMARY);
        });
        if clean {
            let lbl = self.truncate(self.font_small, label, (r.w - 64).max(80));
            self.draw_text_clipped(self.font_small, &lbl, r.x + 10, r.y + 7, INK_PRIMARY, clip);
        } else {
            self.draw_text_clipped(self.font_body, label, r.x + 12, r.y + 7, INK_PRIMARY, clip);
        }
        self.zone(r, cmd);
    }

    pub(super) fn draw_clean_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        self.draw_toggle_row_styled(r, clip, label, val, cmd, true);
    }

    pub(super) fn draw_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        self.draw_toggle_row_styled(r, clip, label, val, cmd, false);
    }
}
