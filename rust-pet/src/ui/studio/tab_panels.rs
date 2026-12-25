use std::time::Instant;

use crate::core::i18n::I18nStore;
use crate::platform::gfx::{
    draw_divider_1px, draw_prts_panel, fill_circle, fill_rr, fill_rr_border, stroke_rr,
    stroke_top_rim, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    bg_canvas, bg_rail, bg_surface, ACCENT_PRTS, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_BTN_HOV,
    BG_ELEVATED, BG_INSET, BORDER_CONTROL, BORDER_INSET, BORDER_SUBTLE, DANGER_BORDER, ERR_BG,
    ERR_FG, HAIRLINE, HOVER_ROW_BG, INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_FG, PRTS_CYAN,
    PRTS_CYAN_SOFT, RAD_CARD, RAD_CTRL, STATUS_OK_BORDER, SUCCESS_BANNER_BG, TOGGLE_ON_BG,
    TOP_RIM,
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

        let mica = self.mica_active();
        let c_rail = bg_rail(mica);
        let c_canvas = bg_canvas(mica);
        self.with_pm(|pm| {
            let rail_x = shell.sidebar.w as f32;
            fill_rr(pm, (0.0, 0.0, rail_x, wh as f32), 0.0, c_rail);
            fill_rr(pm, (rail_x, 0.0, (ww as f32 - rail_x).max(0.0), wh as f32), 0.0, c_canvas);
            draw_divider_1px(pm, (rail_x, 0.0), (rail_x, wh as f32), BORDER_SUBTLE);
            draw_divider_1px(pm, (rail_x, shell.header.h as f32), (ww as f32, shell.header.h as f32), BORDER_SUBTLE);
            stroke_rr(pm, (0.5, 0.5, ww as f32 - 1.0, wh as f32 - 1.0), 0.0, 1.0, BORDER_INSET);
        });

        self.draw_sidebar(&shell);
        self.draw_header(&shell);

        match self.tab {
            StudioTab::Catalog => self.draw_tab_catalog(shell.content),
            StudioTab::Assistant => self.draw_tab_assistant(shell.content),
            StudioTab::Mcp => self.draw_tab_mcp(shell.content),
            StudioTab::Workspaces => self.draw_tab_workspaces(shell.content),
            StudioTab::Companions => self.draw_tab_companions(shell.content),
            StudioTab::Quota => self.draw_tab_quota(shell.content),
            StudioTab::Settings => self.draw_tab_settings(shell.content),
        }

        if let Some((msg, ok, until)) = self.banner_msg.clone() {
            if Instant::now() < until {
                let s = self.dpi_scale;
                let bx = shell.content.x + s.dp(20);
                let bh = s.dp(32);
                let by = wh - s.dp(46);
                let bw = shell.content.w - s.dp(40);
                let bg = if ok { SUCCESS_BANNER_BG } else { ERR_BG };
                let bbrd = if ok { STATUS_OK_BORDER } else { DANGER_BORDER };
                let fg = if ok { OK_FG } else { ERR_FG };
                self.with_pm(|pm| {
                    fill_rr_border(pm, (bx as f32, by as f32, bw as f32, bh as f32), s.dpf(RAD_CTRL), bg, bbrd);
                });
                self.draw_text_clipped(self.font_small, &msg, bx + s.dp(14), by + s.dp(8), fg, RectI::new(bx, by, bw, bh));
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
        let s = self.dpi_scale;
        let (title, prts_tag) = match self.tab {
            StudioTab::Catalog => (
                self.tr("Kho Nhân Vật", "Character Catalog", "角色库"),
                "PRTS // OPERATOR_INDEX",
            ),
            StudioTab::Assistant => (
                self.tr("Trợ Lý & Ghi Chú", "Assistant & Notes", "助手与笔记"),
                "PRTS // PERSONAL_OPS",
            ),
            StudioTab::Mcp => (
                self.tr("MCP & Điều Khiển Desktop", "MCP & Desktop Control", "MCP 与桌面控制"),
                "PRTS // NEURAL_LINK",
            ),
            StudioTab::Workspaces => (
                self.tr("Workspaces & Quyền MCP", "Workspaces & MCP Permissions", "工作区与 MCP 权限"),
                "PRTS // ACCESS_CTRL",
            ),
            StudioTab::Companions => (
                self.tr("Pet Phụ & Swarm", "Companions & Swarm", "副宠与 Swarm"),
                "PRTS // SQUAD_DEPLOY",
            ),
            StudioTab::Quota => (
                self.tr("Quota & Thống Kê", "Quota & Usage Stats", "配额与统计"),
                "PRTS // TELEMETRY",
            ),
            StudioTab::Settings => (
                self.tr("Cài Đặt Desktop Pet", "Desktop Pet Settings", "桌面宠物设置"),
                "PRTS // SYSTEM_CFG",
            ),
        };
        let tx = shell.header.x + s.dp(18);
        self.draw_text(self.font_h1, title, tx, s.dp(14), INK_PRIMARY);
        let (tw, _) = self.measure(self.font_h1, title);
        let tag_x = tx + tw + s.dp(10);
        let (tag_w, tag_h) = self.measure(self.font_mono, prts_tag);
        let tag_r = RectI::new(tag_x, s.dp(15), tag_w + s.dp(14), tag_h + s.dp(6));
        if tag_r.x + tag_r.w + s.dp(16) < shell.btn_min.x {
            self.with_pm(|pm| {
                fill_rr(pm, (tag_r.x as f32, tag_r.y as f32, tag_r.w as f32, tag_r.h as f32), s.dpf(4.0), PRTS_CYAN_SOFT);
            });
            self.draw_text(self.font_mono, prts_tag, tag_r.x + s.dp(7), tag_r.y + s.dp(3), PRTS_CYAN);
        }

        let (min_r, max_r, cls_r) = (shell.btn_min, shell.btn_max, shell.btn_close);
        let total_ready = self
            .catalog
            .as_ref()
            .map(|c| c.operator_groups.len() + c.boss_groups.len())
            .unwrap_or(0);
        let search_prompt = format!(
            "{} ({total_ready})...",
            self.tr("Tìm nhân vật", "Search catalog", "搜索角色")
        );
        let kbd_lbl = "Ctrl+K";
        let (kw, kh) = self.measure(self.font_mono, kbd_lbl);
        let desired_w = s.dp(248);
        let avail_w = (min_r.x - (tag_r.x + tag_r.w + s.dp(28))).max(0);
        let trigger_w = desired_w.min(avail_w);
        if trigger_w >= kw + s.dp(90) {
            let trig_h = s.dp(28);
            let trig_r = RectI::new(min_r.x - trigger_w - s.dp(12), s.dp(9), trigger_w, trig_h);
            let thov = trig_r.contains(self.hover_pt.0, self.hover_pt.1);
            let trad = s.dpf(RAD_CTRL);
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (trig_r.x as f32, trig_r.y as f32, trig_r.w as f32, trig_r.h as f32),
                    trad,
                    if thov { BG_ELEVATED } else { BG_INSET },
                    if thov { BORDER_CONTROL } else { BORDER_SUBTLE },
                );
                draw_icon(
                    pm,
                    IconKind::Search,
                    trig_r.x as f32 + s.dpf(14.0),
                    trig_r.y as f32 + trig_r.h as f32 * 0.5,
                    s.dpf(12.5),
                    INK_MUTED,
                );
            });
            let kchip_w = kw + s.dp(10);
            let kchip_h = kh + s.dp(4);
            let kchip_r = RectI::new(
                trig_r.x + trig_r.w - kchip_w - s.dp(5),
                trig_r.y + (trig_r.h - kchip_h) / 2,
                kchip_w,
                kchip_h,
            );
            let kchip_bg = bg_surface(self.mica_active());
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (kchip_r.x as f32, kchip_r.y as f32, kchip_r.w as f32, kchip_r.h as f32),
                    s.dpf(2.5),
                    kchip_bg,
                    BORDER_SUBTLE,
                );
            });
            self.draw_text(
                self.font_mono,
                kbd_lbl,
                kchip_r.x + s.dp(5),
                kchip_r.y + s.dp(2),
                INK_SECONDARY,
            );
            let p_trunc = self.truncate(
                self.font_small,
                &search_prompt,
                (kchip_r.x - trig_r.x - s.dp(32)).max(40),
            );
            let (_, ph) = self.measure(self.font_small, &p_trunc);
            self.draw_text_clipped(
                self.font_small,
                &p_trunc,
                trig_r.x + s.dp(26),
                trig_r.y + (trig_r.h - ph) / 2,
                INK_MUTED,
                trig_r,
            );
            self.zone(trig_r, HitCmd::FocusEdit(0));
        } else {
            let kbd_r = RectI::new(min_r.x - kw - s.dp(22), min_r.y + s.dp(3), kw + s.dp(12), kh + s.dp(6));
            if kbd_r.x > tag_r.x + tag_r.w + s.dp(10) {
                self.with_pm(|pm| {
                    fill_rr_border(pm, (kbd_r.x as f32, kbd_r.y as f32, kbd_r.w as f32, kbd_r.h as f32), s.dpf(RAD_CTRL), BG_INSET, BORDER_SUBTLE);
                });
                self.draw_text(self.font_mono, kbd_lbl, kbd_r.x + s.dp(6), kbd_r.y + s.dp(3), INK_MUTED);
                self.zone(kbd_r, HitCmd::FocusEdit(0));
            }
        }
        let mh = min_r.contains(self.hover_pt.0, self.hover_pt.1);
        let xh = max_r.contains(self.hover_pt.0, self.hover_pt.1);
        let ch = cls_r.contains(self.hover_pt.0, self.hover_pt.1);
        let is_max = self.maximized;
        let rad = s.dpf(RAD_CTRL);
        let ico_sz = s.dpf(13.0);
        self.with_pm(|pm| {
            if mh { fill_rr(pm, (min_r.x as f32, min_r.y as f32, min_r.w as f32, min_r.h as f32), rad, BG_BTN_HOV); }
            if xh { fill_rr(pm, (max_r.x as f32, max_r.y as f32, max_r.w as f32, max_r.h as f32), rad, BG_BTN_HOV); }
            if ch { fill_rr(pm, (cls_r.x as f32, cls_r.y as f32, cls_r.w as f32, cls_r.h as f32), rad, ERR_BG); }
            draw_icon(pm, IconKind::Minimize, min_r.x as f32 + min_r.w as f32 * 0.5, min_r.y as f32 + min_r.h as f32 * 0.5, ico_sz, INK_SECONDARY);
            draw_icon(pm, IconKind::Maximize(is_max), max_r.x as f32 + max_r.w as f32 * 0.5, max_r.y as f32 + max_r.h as f32 * 0.5, ico_sz, INK_SECONDARY);
            draw_icon(pm, IconKind::Close, cls_r.x as f32 + cls_r.w as f32 * 0.5, cls_r.y as f32 + cls_r.h as f32 * 0.5, ico_sz, if ch { INK_PRIMARY } else { INK_SECONDARY });
        });
        self.zone(min_r, HitCmd::Minimize);
        self.zone(max_r, HitCmd::ToggleMaximize);
        self.zone(cls_r, HitCmd::Close);
    }

    fn draw_sidebar(&mut self, shell: &ShellLayout) {
        let s = self.dpi_scale;
        let sw = shell.sidebar.w;
        self.with_pm(|pm| draw_icon(pm, IconKind::Paw, s.dpf(24.0), s.dpf(25.0), s.dpf(15.0), ACCENT_SOFT_FG));
        self.draw_text(self.font_h1, "Pet Studio", s.dp(38), s.dp(15), INK_PRIMARY);
        self.draw_text(self.font_badge, "Antigravity ArkPet · Spine 3.8", s.dp(38), s.dp(36), INK_MUTED);

        self.draw_sidebar_active_card(sw);
        self.draw_sidebar_nav(sw);
        self.draw_sidebar_lang(sw);
    }

    fn draw_sidebar_active_card(&mut self, sw: i32) {
        let s = self.dpi_scale;
        let card_x = s.dp(10);
        let card_y = s.dp(60);
        let card_w = sw - s.dp(20);
        let card_h = s.dp(98);
        let card = (card_x as f32, card_y as f32, card_w as f32, card_h as f32);
        let rad = s.dpf(RAD_CARD);
        let surf = bg_surface(self.mica_active());
        self.with_pm(|pm| {
            draw_prts_panel(pm, card, rad, s, surf, BORDER_SUBTLE, ACCENT_PRTS);
        });

        let av_side = s.dp(40);
        let av_r = RectI::new(card_x + s.dp(10), card_y + s.dp(9), av_side, av_side);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (av_r.x as f32, av_r.y as f32, av_r.w as f32, av_r.h as f32),
                s.dpf(RAD_CTRL),
                BG_INSET,
                BORDER_CONTROL,
            );
        });

        let active_variant = self
            .catalog
            .as_ref()
            .and_then(|c| c.by_id.get(&self.settings.pet_id))
            .cloned();
        let active_name = active_variant
            .as_ref()
            .map(|v| v.name.clone())
            .unwrap_or_else(|| self.settings.pet_id.strip_prefix("ark:").unwrap_or(&self.settings.pet_id).to_string());

        let inner_av = (av_side - 4).max(16) as usize;
        let av_thumb = active_variant
            .as_ref()
            .and_then(|v| self.load_catalog_thumb(v, inner_av));
        if let Some(th) = av_thumb {
            let sw_img = inner_av;
            let sh_img = th.len() / (sw_img * 4).max(1);
            if sw_img > 0 && sh_img > 0 && th.len() >= sw_img * sh_img * 4 {
                self.blit_rgba_clipped(
                    &th,
                    sw_img,
                    sh_img,
                    av_r.x + (av_r.w - sw_img as i32) / 2,
                    av_r.y + (av_r.h - sh_img as i32) / 2,
                    RectI::new(av_r.x + 1, av_r.y + 1, av_r.w - 2, av_r.h - 2),
                );
            }
        } else {
            let init: String = active_name.chars().take(2).collect();
            let (iw, ih) = self.measure(self.font_mono, &init);
            self.draw_text_clipped(
                self.font_mono,
                &init,
                av_r.x + (av_r.w - iw) / 2,
                av_r.y + (av_r.h - ih) / 2,
                ACCENT_PRTS,
                av_r,
            );
        }

        let meta_x = av_r.x + av_r.w + s.dp(9);
        let meta_w = (card_x + card_w - meta_x - s.dp(8)).max(40);
        let name_tr = self.truncate(self.font_h2, &active_name, meta_w);
        self.draw_text_clipped(self.font_h2, &name_tr, meta_x, card_y + s.dp(11), INK_PRIMARY, RectI::new(meta_x, card_y, meta_w, s.dp(24)));

        let st_txt = if self.antigravity_open {
            self.tr("Online · Đồng bộ", "Online · Synced", "在线 · 已同步")
        } else {
            self.tr("Offline · Desktop", "Offline · Desktop", "离线 · 仅桌面")
        };
        let st_col = if self.antigravity_open { OK_FG } else { INK_MUTED };
        self.with_pm(|pm| fill_circle(pm, meta_x as f32 + s.dpf(4.0), card_y as f32 + s.dpf(38.0), s.dpf(3.0), st_col));
        let st_tr = self.truncate(self.font_small, st_txt, (meta_w - s.dp(12)).max(24));
        self.draw_text_clipped(self.font_small, &st_tr, meta_x + s.dp(11), card_y + s.dp(31), st_col, RectI::new(meta_x, card_y + s.dp(28), meta_w, s.dp(20)));

        let gap = s.dp(6);
        let bw = (card_w - s.dp(20) - gap) / 2;
        let by = card_y + s.dp(60);
        let bh = s.dp(27);
        let vis_r = RectI::new(card_x + s.dp(10), by, bw, bh);
        let chat_r = RectI::new(card_x + s.dp(10) + bw + gap, by, bw, bh);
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
        let s = self.dpi_scale;
        let active = self.tab == tab;
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let rad = s.dpf(RAD_CTRL);
        let hf = if !active && hov {
            self.anim.hover_factor(&r)
        } else {
            0.0
        };
        self.with_pm(|pm| {
            if active {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, PRTS_CYAN_SOFT);
            } else if hov {
                let mut hc = HOVER_ROW_BG;
                hc[3] = (hc[3] as f32 * hf).round().clamp(0.0, 255.0) as u8;
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, hc);
            }
            let icol = if active { PRTS_CYAN } else { INK_SECONDARY };
            draw_icon(pm, ico, r.x as f32 + s.dpf(18.0), r.y as f32 + r.h as f32 * 0.5, s.dpf(14.5), icol);
        });
        let (_, lh) = self.measure(self.font_body, lbl);
        self.draw_text(self.font_body, lbl, r.x + s.dp(34), r.y + ((r.h - lh) / 2).max(2), if active { INK_PRIMARY } else { INK_SECONDARY });
        if !badge.is_empty() {
            let (bw, bh) = self.measure(self.font_mono, badge);
            self.draw_text(self.font_mono, badge, r.x + r.w - bw - s.dp(10), r.y + ((r.h - bh) / 2).max(2), if active { ACCENT_SOFT_FG } else { INK_MUTED });
        }
        self.zone(r, HitCmd::Tab(tab));
    }

    pub(in crate::ui::studio) fn sidebar_tab_y(&self, target: StudioTab) -> f32 {
        let s = self.dpi_scale;
        let ny0 = s.dp(168);
        let item_step = s.dp(34);
        let grp_hdr_h = s.dp(17);
        let grp_gap = s.dp(8);
        let g1_y = ny0 + grp_hdr_h;
        let g2_y = g1_y + 2 * item_step + grp_gap + grp_hdr_h;
        let y = match target {
            StudioTab::Catalog => g1_y,
            StudioTab::Companions => g1_y + item_step,
            StudioTab::Quota => g2_y,
            StudioTab::Assistant => g2_y + item_step,
            StudioTab::Mcp => g2_y + 2 * item_step,
            StudioTab::Workspaces => g2_y + 3 * item_step,
            StudioTab::Settings => g2_y + 4 * item_step,
        };
        y as f32
    }

    fn draw_sidebar_nav(&mut self, sw: i32) {
        let s = self.dpi_scale;
        let total_ready = self.catalog.as_ref().map(|c| c.operator_groups.len() + c.boss_groups.len()).unwrap_or(0);
        let ws_count = self.assistant.list_workspaces().len();
        let g1 = [
            (StudioTab::Catalog, IconKind::Grid, self.tr("Kho Nhân Vật", "Catalog", "角色库"), format!("{total_ready}")),
            (StudioTab::Companions, IconKind::Users, self.tr("Pet Phụ & Swarm", "Swarm Pets", "副宠与 Swarm"), format!("{}/{}", self.settings.companion_pets.len(), self.settings.swarm_max_companions.clamp(1, 5))),
        ];
        let mcp_badge = if self.desktop_session_active() {
            "RUN".to_string()
        } else if self.mcp.is_running() {
            "ON".to_string()
        } else {
            "OFF".to_string()
        };
        let g2 = [
            (StudioTab::Quota, IconKind::Activity, self.tr("Quota & Thống Kê", "Quota & Stats", "配额与统计"), self.metrics.quota_pct.map(|q| format!("{q:.0}%")).unwrap_or_else(|| "—".into())),
            (StudioTab::Assistant, IconKind::Bot, self.tr("Trợ Lý & Ghi Chú", "Assistant & Notes", "助手与笔记"), format!("{}", self.assistant.pending_count())),
            (StudioTab::Mcp, IconKind::Target, self.tr("MCP & Điều Khiển", "MCP & Desktop", "MCP 与控制"), mcp_badge),
            (StudioTab::Workspaces, IconKind::FolderPlus, self.tr("Workspaces", "Workspaces", "工作区"), format!("{ws_count}")),
            (StudioTab::Settings, IconKind::Sliders, self.tr("Cài Đặt", "Settings", "设置"), String::new()),
        ];
        let groups = [
            (self.tr("ĐỒNG HÀNH", "COMPANIONS", "伙伴系统"), g1.as_slice()),
            (self.tr("TRỢ LÝ & HỆ THỐNG", "ASSISTANT & SYSTEM", "助手与系统"), g2.as_slice()),
        ];

        let mut ny = s.dp(168);
        let item_h = s.dp(31);
        let item_step = s.dp(34);
        let grp_hdr_h = s.dp(17);
        let grp_gap = s.dp(8);
        for (gi, (grp_lbl, items)) in groups.iter().enumerate() {
            if gi > 0 {
                ny += grp_gap;
            }
            self.draw_text(self.font_badge, grp_lbl, s.dp(14), ny, INK_MUTED);
            ny += grp_hdr_h;
            for (tab, ico, lbl, badge) in *items {
                self.draw_sidebar_nav_item(RectI::new(s.dp(10), ny, sw - s.dp(20), item_h), *tab, *ico, lbl, badge);
                ny += item_step;
            }
        }
        let target_y = self.sidebar_tab_y(self.tab);
        let ind_y = self.anim.tab_indicator_y(target_y);
        self.with_pm(|pm| {
            fill_rr(
                pm,
                (s.dpf(12.0), ind_y + s.dpf(6.0), s.dpf(3.0), item_h as f32 - s.dpf(12.0)),
                s.dpf(1.5),
                PRTS_CYAN,
            );
        });
    }

    fn draw_sidebar_lang(&mut self, sw: i32) {
        let s = self.dpi_scale;
        let ly = self.win_h - s.dp(38);
        let track = RectI::new(s.dp(10), ly, sw - s.dp(20), s.dp(26));
        let surf = bg_surface(self.mica_active());
        self.with_pm(|pm| {
            draw_divider_1px(pm, (track.x as f32, ly as f32 - s.dpf(7.0)), ((track.x + track.w) as f32, ly as f32 - s.dpf(7.0)), BORDER_SUBTLE);
            fill_rr_border(pm, (track.x as f32, track.y as f32, track.w as f32, track.h as f32), s.dpf(RAD_CTRL), surf, BORDER_SUBTLE);
        });
        let lw = (track.w - s.dp(6)) / 3;
        for (i, (code, lbl)) in [("vi", "VI"), ("en", "EN"), ("zh", "中文")].iter().enumerate() {
            let lr = RectI::new(track.x + s.dp(2) + i as i32 * (lw + 1), ly + s.dp(2), lw, s.dp(22));
            let active = I18nStore::normalize_lang(&self.settings.language) == *code;
            let hov = lr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| {
                    fill_rr(
                        pm,
                        (lr.x as f32, lr.y as f32, lr.w as f32, lr.h as f32),
                        s.dpf(RAD_CTRL),
                        if active { ACCENT_SOFT_BG } else { BG_BTN_HOV },
                    );
                });
            }
            let (tw, th) = self.measure(self.font_small, lbl);
            self.draw_text(
                self.font_small,
                lbl,
                lr.x + (lr.w - tw) / 2,
                lr.y + (lr.h - th) / 2,
                if active { ACCENT_PRTS } else { INK_SECONDARY },
            );
            self.zone(lr, HitCmd::Lang((*code).to_string()));
        }
    }

    pub(super) fn draw_settings_seg_compact(&mut self, row: RectI, clip: RectI, label: &str, seg_w: i32, items: &[(&str, bool, HitCmd)]) {
        let sc = self.dpi_scale;
        let (x0, y, cw) = (row.x, row.y, row.w);
        if y < clip.y + sc.dp(2) || y + row.h > clip.y + clip.h - sc.dp(2) { return; }
        let seg_h = row.h.min(sc.dp(26)).max(sc.dp(22));
        let seg_y = y + (row.h - seg_h) / 2;
        let sw = seg_w.min((cw - sc.dp(140)).max(sc.dp(150)));
        let (_, lh) = self.measure(self.font_small, label);
        let lbl_tr = self.truncate(self.font_small, label, (cw - sw - sc.dp(28)).max(sc.dp(90)));
        self.draw_text_clipped(self.font_small, &lbl_tr, x0 + sc.dp(14), y + (row.h - lh) / 2, INK_PRIMARY, clip);
        let sx = x0 + cw - sw - sc.dp(12);
        self.with_pm(|pm| fill_rr(pm, (sx as f32, seg_y as f32, sw as f32, seg_h as f32), sc.dpf(RAD_CTRL), BG_INSET));
        let iw = (sw - sc.dp(6)) / items.len().max(1) as i32;
        for (i, (lbl, active, cmd)) in items.iter().enumerate() {
            let r = RectI::new(sx + sc.dp(2) + i as i32 * (iw + sc.dp(1)), seg_y + sc.dp(2), iw, seg_h - sc.dp(4));
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if *active || hov {
                self.with_pm(|pm| {
                    let rf = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                    let rr = sc.dpf(RAD_CTRL);
                    fill_rr(pm, rf, rr, BG_BTN_HOV);
                    if *active {
                        stroke_top_rim(pm, rf, rr, TOP_RIM);
                    }
                });
            }
            let (tw, th) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, r.x + (r.w - tw) / 2, r.y + (r.h - th) / 2, if *active { INK_PRIMARY } else { INK_SECONDARY }, clip);
            self.zone(r, cmd.clone());
        }
    }

    fn draw_toggle_row_styled(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd, clean: bool) {
        let sc = self.dpi_scale;
        let pad = if clean { sc.dp(2) } else { sc.dp(4) };
        if r.y < clip.y + pad || r.y + r.h > clip.y + clip.h - pad {
            return;
        }
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let sw_w = sc.dp(34);
        let sw_h = sc.dp(18);
        let sw_x = (r.x + r.w - sw_w - sc.dp(12)) as f32;
        let sw_y = (r.y + (r.h - sw_h) / 2) as f32;
        let rad = sw_h as f32 * 0.5;
        let knob_r = sc.dpf(6.0);
        let slide_t = self.anim.toggle_progress(label, val);
        self.ensure_anim_timer();
        let hf = self.anim.hover_factor(&r);
        self.with_pm(|pm| {
            if !clean {
                draw_divider_1px(pm, (r.x as f32 + sc.dpf(8.0), r.y as f32), ((r.x + r.w - sc.dp(8)) as f32, r.y as f32), HAIRLINE);
            }
            if hov {
                let mut hc = HOVER_ROW_BG;
                hc[3] = (hc[3] as f32 * hf).round().clamp(0.0, 255.0) as u8;
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), hc);
            }
            let rect = (sw_x, sw_y, sw_w as f32, sw_h as f32);
            let track_col = super::anim::lerp_rgba(BG_ELEVATED, TOGGLE_ON_BG, slide_t);
            fill_rr(pm, rect, rad, track_col);
            stroke_top_rim(pm, rect, rad, TOP_RIM);
            let knob_cx = sw_x + rad + (sw_w as f32 - 2.0 * rad) * slide_t;
            let knob_col = super::anim::lerp_rgba(INK_SECONDARY, INK_PRIMARY, slide_t);
            fill_circle(pm, knob_cx, sw_y + rad + 1.0, knob_r, [0, 0, 0, 72]);
            fill_circle(pm, knob_cx, sw_y + rad, knob_r, knob_col);
        });
        let font = if clean { self.font_small } else { self.font_body };
        let (_, th) = self.measure(font, label);
        let lx = r.x + if clean { sc.dp(10) } else { sc.dp(12) };
        let lbl = self.truncate(font, label, (r.w - sw_w - sc.dp(40)).max(sc.dp(80)));
        self.draw_text_clipped(font, &lbl, lx, r.y + (r.h - th) / 2, INK_PRIMARY, clip);
        self.zone(r, cmd);
    }

    pub(super) fn draw_clean_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        self.draw_toggle_row_styled(r, clip, label, val, cmd, true);
    }

    pub(super) fn draw_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        self.draw_toggle_row_styled(r, clip, label, val, cmd, false);
    }
}
