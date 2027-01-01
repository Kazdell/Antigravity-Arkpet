//! Defensive split (v0.8.17): Studio Sidebar chrome extracted from tab_panels.rs.

use crate::platform::gfx::{draw_divider_1px, fill_rr, fill_rr_border, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{DpiScale, RAD_CARD, RAD_CTRL};

use super::super::layout::ShellLayout;
use super::super::{HitCmd, StudioTab, StudioWindow};

#[derive(Debug, Clone, Copy)]
struct SidebarNavLayout {
    pet_card_y: i32,
    pet_card_h: i32,
    nav_start_y: i32,
    grp_hdr_h: i32,
    grp_gap: i32,
    item_h: i32,
    item_step: i32,
    #[cfg_attr(not(test), allow(dead_code))]
    nav_bottom: i32,
    footer_top: i32,
}

impl StudioWindow {
fn compute_sidebar_nav_layout(win_h: i32, dev_mode: bool, collapsed: bool, s: DpiScale) -> SidebarNavLayout {
    let usable_bottom = win_h - s.dp(super::super::STATUSBAR_H);
    let footer_h = if collapsed { s.dp(92) } else { s.dp(40) };
    let footer_top = usable_bottom - footer_h;
    let pet_card_y = s.dp(8);
    let pet_card_h = s.dp(if collapsed { 38 } else { 50 });
    let nav_start_y = pet_card_y + pet_card_h + s.dp(10);
    let grp_hdr_h = if collapsed { 0 } else { s.dp(16) };
    let grp_gap = s.dp(6);
    // U1.3: Compact mode guarantees 32-36dp hit target height.
    let item_h = s.dp(if collapsed { 34 } else { 29 });
    let item_step = s.dp(if collapsed { 36 } else { 31 });
    let group_counts: &[i32] = if dev_mode { &[2, 2, 3] } else { &[2, 2] };
    let mut ny = nav_start_y;
    for (gi, count) in group_counts.iter().enumerate() {
        if gi > 0 { ny += grp_gap; }
        ny += grp_hdr_h + count * item_step;
    }
    SidebarNavLayout { pet_card_y, pet_card_h, nav_start_y, grp_hdr_h, grp_gap, item_h, item_step, nav_bottom: ny, footer_top }
}

    pub(in crate::ui::studio) fn draw_sidebar(&mut self, shell: &ShellLayout) {
        let collapsed = self.is_sidebar_collapsed();
        let sw = shell.sidebar.w;
        let nav = Self::compute_sidebar_nav_layout(self.win_h, self.settings.is_dev_mode(), collapsed, self.dpi_scale);
        self.draw_sidebar_active_card(sw, collapsed, &nav);
        self.draw_sidebar_nav(sw, collapsed, &nav);
        self.draw_sidebar_footer(sw, collapsed, &nav);
    }

    pub(in crate::ui::studio) fn active_pet_and_outfit(&self) -> (String, String) {
        let av = self.catalog.as_ref().and_then(|c| c.by_id.get(&self.settings.pet_id));
        let pet_name = av
            .map(|v| v.name.clone())
            .unwrap_or_else(|| self.settings.pet_id.strip_prefix("ark:").unwrap_or(&self.settings.pet_id).to_string());
        let outfit = av
            .map(|v| if v.skin_label.is_empty() { v.name.clone() } else { v.skin_label.clone() })
            .unwrap_or_else(|| self.tr("Mặc định", "Default", "默认").to_string());
        (pet_name, outfit)
    }

    fn draw_sidebar_active_card(&mut self, sw: i32, collapsed: bool, nav: &SidebarNavLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let (active_name, outfit_name) = self.active_pet_and_outfit();
        let active_variant = self
            .catalog
            .as_ref()
            .and_then(|c| c.by_id.get(&self.settings.pet_id))
            .cloned();

        if collapsed {
            let av_side = s.dp(38);
            let av_r = RectI::new((sw - av_side) / 2, nav.pet_card_y + (nav.pet_card_h - av_side) / 2, av_side, av_side);
            let av_hov = av_r.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                fill_rr_border(pm, (av_r.x as f32, av_r.y as f32, av_r.w as f32, av_r.h as f32), s.dpf(RAD_CTRL), p.bg_base, if av_hov { p.accent } else { p.border_control });
            });
            self.blit_pet_avatar(&active_variant, &active_name, av_r);
            if av_hov {
                let bd = s.dp(14);
                let br = RectI::new(av_r.x + av_r.w - bd + s.dp(3), av_r.y + av_r.h - bd + s.dp(3), bd, bd);
                self.with_pm(|pm| {
                    fill_rr_border(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), bd as f32 * 0.5, p.accent, p.bg_mantle);
                });
                let (_, ch) = self.measure(self.font_badge, "›");
                self.draw_text_clipped(self.font_badge, "›", br.x + s.dp(4), br.y + (br.h - ch) / 2 - 1, p.ink_on_accent, br);
            }
            self.zone(av_r, HitCmd::ToggleSidebar);
            return;
        }

        let card_x = s.dp(10);
        let card_w = sw - s.dp(20);
        let card_y = nav.pet_card_y;
        let card_h = nav.pet_card_h;
        let surf = p.bg_surface(self.mica_active());
        self.with_pm(|pm| {
            fill_rr_border(pm, (card_x as f32, card_y as f32, card_w as f32, card_h as f32), s.dpf(RAD_CARD), surf, p.border_subtle);
        });

        let av_side = s.dp(36);
        let av_r = RectI::new(card_x + s.dp(8), card_y + (card_h - av_side) / 2, av_side, av_side);
        let av_hov = av_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            fill_rr_border(pm, (av_r.x as f32, av_r.y as f32, av_r.w as f32, av_r.h as f32), s.dpf(RAD_CTRL), p.bg_base, if av_hov { p.accent } else { p.border_control });
        });
        self.blit_pet_avatar(&active_variant, &active_name, av_r);
        if av_hov {
            let bd = s.dp(14);
            let br = RectI::new(av_r.x + av_r.w - bd + s.dp(3), av_r.y + av_r.h - bd + s.dp(3), bd, bd);
            self.with_pm(|pm| {
                fill_rr_border(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), bd as f32 * 0.5, p.accent, p.bg_mantle);
            });
            let (_, ch) = self.measure(self.font_badge, "‹");
            self.draw_text_clipped(self.font_badge, "‹", br.x + s.dp(4), br.y + (br.h - ch) / 2 - 1, p.ink_on_accent, br);
        }
        self.zone(av_r, HitCmd::ToggleSidebar);

        let eye_sz = s.dp(26);
        let eye_r = RectI::new(card_x + card_w - eye_sz - s.dp(6), card_y + (card_h - eye_sz) / 2, eye_sz, eye_sz);
        let ehov = eye_r.contains(self.hover_pt.0, self.hover_pt.1);
        let pet_vis = self.pet_visible;
        self.with_pm(|pm| {
            if ehov {
                fill_rr(pm, (eye_r.x as f32, eye_r.y as f32, eye_r.w as f32, eye_r.h as f32), s.dpf(RAD_CTRL), p.bg_surface0);
            }
            draw_icon(
                pm,
                IconKind::Eye(pet_vis),
                eye_r.x as f32 + eye_r.w as f32 * 0.5,
                eye_r.y as f32 + eye_r.h as f32 * 0.5,
                s.dpf(14.0),
                if pet_vis { p.ink_secondary } else { p.ink_muted },
            );
        });
        self.zone(eye_r, HitCmd::ToggleVisible);

        let meta_x = av_r.x + av_r.w + s.dp(8);
        let meta_w = (eye_r.x - meta_x - s.dp(4)).max(30);
        let name_tr = self.truncate(self.font_h2, &active_name, meta_w);
        self.draw_text_clipped(self.font_h2, &name_tr, meta_x, card_y + s.dp(9), p.ink_primary, RectI::new(meta_x, card_y, meta_w, s.dp(22)));

        let sub = if self.pet_visible {
            outfit_name
        } else {
            self.tr("Đang ẩn", "Hidden", "已隐藏").to_string()
        };
        let sub_tr = self.truncate(self.font_small, &sub, meta_w);
        self.draw_text_clipped(self.font_small, &sub_tr, meta_x, card_y + s.dp(29), p.ink_muted, RectI::new(meta_x, card_y + s.dp(26), meta_w, s.dp(20)));
    }

    fn blit_pet_avatar(
        &mut self,
        variant: &Option<std::sync::Arc<crate::engine::catalog::CatalogVariant>>,
        name: &str,
        av_r: RectI,
    ) {
        let inner = (av_r.w - 4).max(16) as usize;
        let thumb = variant.as_ref().and_then(|v| self.load_catalog_thumb(v, inner));
        if let Some(th) = thumb {
            let sw_img = inner;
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
                return;
            }
        }
        let p = self.palette();
        let init: String = name.chars().take(2).collect();
        let (iw, ih) = self.measure(self.font_mono, &init);
        self.draw_text_clipped(self.font_mono, &init, av_r.x + (av_r.w - iw) / 2, av_r.y + (av_r.h - ih) / 2, p.accent, av_r);
    }

    fn draw_sidebar_nav_item(
        &mut self,
        r: RectI,
        tab: StudioTab,
        ico: IconKind,
        lbl: &str,
        collapsed: bool,
    ) -> Option<(RectI, String)> {
        let s = self.dpi_scale;
        let p = self.palette();
        let active = self.tab == tab;
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let rad = s.dpf(RAD_CTRL);
        self.with_pm(|pm| {
            // U1.2 + DESIGN.md v2.2.1 (Zero Colored Borders/Stripes): elevated neutral surface0 on active.
            if active {
                fill_rr_border(
                    pm,
                    (r.x as f32, r.y as f32, r.w as f32, r.h as f32),
                    rad,
                    p.bg_surface0,
                    p.border_subtle,
                );
            } else if hov {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, p.hover_row_bg);
            }
            let ic_x = if collapsed { r.x as f32 + r.w as f32 * 0.5 } else { r.x as f32 + s.dpf(18.0) };
            let icol = if active { p.accent } else { p.ink_secondary };
            draw_icon(pm, ico, ic_x, r.y as f32 + r.h as f32 * 0.5, s.dpf(15.0), icol);
        });
        if !collapsed {
            let txt = self.truncate(self.font_body, lbl, r.w - s.dp(40));
            let (_, lh) = self.measure(self.font_body, &txt);
            self.draw_text_clipped(
                self.font_body,
                &txt,
                r.x + s.dp(34),
                r.y + ((r.h - lh) / 2).max(2),
                if active { p.ink_primary } else { p.ink_secondary },
                r,
            );
        }
        self.zone(r, HitCmd::Tab(tab));
        (collapsed && hov).then(|| (r, lbl.to_string()))
    }

    pub(in crate::ui::studio) fn draw_sidebar_compact_tooltip(&mut self, anchor: RectI, label: &str) {
        let s = self.dpi_scale;
        let p = self.palette();
        let (tw, th) = self.measure(self.font_small, label);
        let pad_x = s.dp(8);
        let w = tw + pad_x * 2;
        let h = (th + s.dp(8)).max(s.dp(24));
        let tx = (anchor.x + anchor.w + s.dp(8)).min((self.win_w - w - s.dp(8)).max(s.dp(4)));
        let ty = anchor.y + (anchor.h - h) / 2;
        let tr = RectI::new(tx, ty, w, h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (tr.x as f32, tr.y as f32, tr.w as f32, tr.h as f32), s.dpf(RAD_CTRL), p.bg_crust, p.border_control);
        });
        self.draw_text_clipped(self.font_small, label, tr.x + pad_x, tr.y + (tr.h - th) / 2, p.ink_primary, tr);
    }

    fn draw_sidebar_nav(&mut self, sw: i32, collapsed: bool, nav: &SidebarNavLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let dev_on = self.settings.is_dev_mode();
        let g1 = [
            (StudioTab::Catalog, IconKind::Grid, self.tr("Kho Nhân Vật", "Catalog", "角色库")),
            (StudioTab::Companions, IconKind::Users, self.tr("Đội Hình", "Companions", "队形")),
        ];
        let g2 = [
            (StudioTab::Assistant, IconKind::Bot, self.tr("Trợ Lý & Ghi Chú", "Assistant & Notes", "助手与笔记")),
            (StudioTab::System, IconKind::Activity, self.tr("Hệ Thống & RAM", "System & RAM", "系统与内存")),
        ];
        let g3 = [
            (StudioTab::Mcp, IconKind::Target, self.tr("MCP & Công Cụ", "MCP & Tools", "MCP 与工具")),
            (StudioTab::Workspaces, IconKind::FolderPlus, self.tr("Workspaces", "Workspaces", "工作区")),
            (StudioTab::Quota, IconKind::Code, self.tr("Quota & Bảo Vệ", "Quota & Guard", "配额与保护")),
        ];
        type NavItem<'a> = (StudioTab, IconKind, &'a str);
        let mut groups: Vec<(&str, &[NavItem<'_>])> = vec![
            (self.tr("ĐỒNG HÀNH", "COMPANIONS", "伙伴"), &g1),
            (self.tr("TIỆN ÍCH", "UTILITIES", "实用工具"), &g2),
        ];
        if dev_on {
            groups.push((self.tr("AI & DEV", "AI & DEV", "AI 与开发"), &g3));
        }

        let mut ny = nav.nav_start_y;
        let ix = if collapsed { s.dp(7) } else { s.dp(10) };
        let iw = (sw - ix * 2).max(s.dp(34));
        let mut tooltip: Option<(RectI, String)> = None;
        for (gi, (grp_lbl, items)) in groups.iter().enumerate() {
            if gi > 0 {
                if collapsed {
                    let dy = (ny + nav.grp_gap / 2) as f32;
                    self.with_pm(|pm| {
                        draw_divider_1px(pm, (s.dpf(14.0), dy), (sw as f32 - s.dpf(14.0), dy), p.border_subtle);
                    });
                }
                ny += nav.grp_gap;
            }
            if !collapsed {
                self.draw_text(self.font_badge, grp_lbl, s.dp(14), ny, p.ink_muted);
                ny += nav.grp_hdr_h;
            }
            for (tab, ico, lbl) in *items {
                if ny + nav.item_h > nav.footer_top - s.dp(4) {
                    break;
                }
                if let Some(tip) = self.draw_sidebar_nav_item(RectI::new(ix, ny, iw, nav.item_h), *tab, *ico, lbl, collapsed) {
                    tooltip = Some(tip);
                }
                ny += nav.item_step;
            }
        }
        self.overlay.sidebar_tooltip = tooltip;
    }

    fn draw_sidebar_footer(&mut self, sw: i32, collapsed: bool, nav: &SidebarNavLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let dev_on = self.settings.is_dev_mode();
        let div_y = (nav.footer_top - s.dp(5)) as f32;
        self.with_pm(|pm| {
            draw_divider_1px(pm, (s.dpf(10.0), div_y), (sw as f32 - s.dpf(10.0), div_y), p.border_subtle);
        });

        let (dev_r, lang_r, set_r) = if collapsed {
            let dw = s.dp(38);
            let dh = s.dp(22);
            let dr = RectI::new((sw - dw) / 2, nav.footer_top, dw, dh);
            let lr = RectI::new((sw - dw) / 2, dr.y + dr.h + s.dp(4), dw, dh);
            let sr = RectI::new(s.dp(8), lr.y + lr.h + s.dp(6), sw - s.dp(16), s.dp(30));
            (dr, lr, sr)
        } else {
            let dw = s.dp(38);
            let lw = s.dp(34);
            let dh = s.dp(22);
            let fy = nav.footer_top;
            let dr = RectI::new(s.dp(10), fy + (s.dp(30) - dh) / 2, dw, dh);
            let lr = RectI::new(dr.x + dr.w + s.dp(6), fy + (s.dp(30) - dh) / 2, lw, dh);
            let sx = lr.x + lr.w + s.dp(6);
            let sr = RectI::new(sx, fy, (sw - s.dp(10) - sx).max(s.dp(60)), s.dp(30));
            (dr, lr, sr)
        };

        // Monospace DEV chip 38x22dp
        let dhov = dev_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            let (bg, brd) = if dev_on {
                (if dhov { p.accent_hov } else { p.accent }, p.accent)
            } else {
                (if dhov { p.bg_surface0 } else { p.bg_base }, p.border_control)
            };
            fill_rr_border(pm, (dev_r.x as f32, dev_r.y as f32, dev_r.w as f32, dev_r.h as f32), s.dpf(4.0), bg, brd);
        });
        let (lw, lh) = self.measure(self.font_mono, "DEV");
        self.draw_text(
            self.font_mono,
            "DEV",
            dev_r.x + (dev_r.w - lw) / 2,
            dev_r.y + (dev_r.h - lh) / 2,
            if dev_on { p.ink_on_accent } else { p.ink_secondary },
        );
        self.zone(dev_r, HitCmd::ToggleDevMode);

        // Quick language switch chip (VI / EN / ZH)
        let cur_lang = self.lang_code();
        let lang_lbl = cur_lang.to_ascii_uppercase();
        let lhov = lang_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            let bg = if lhov { p.bg_surface0 } else { p.bg_base };
            fill_rr_border(pm, (lang_r.x as f32, lang_r.y as f32, lang_r.w as f32, lang_r.h as f32), s.dpf(4.0), bg, p.border_control);
        });
        let (lgw, lgh) = self.measure(self.font_mono, &lang_lbl);
        self.draw_text(
            self.font_mono,
            &lang_lbl,
            lang_r.x + (lang_r.w - lgw) / 2,
            lang_r.y + (lang_r.h - lgh) / 2,
            if lhov { p.ink_primary } else { p.ink_secondary },
        );
        self.zone(lang_r, HitCmd::Lang(Self::next_language_code(cur_lang).to_string()));

        // Settings button
        let set_active = self.tab == StudioTab::Settings;
        let shov = set_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            if set_active {
                fill_rr(pm, (set_r.x as f32, set_r.y as f32, set_r.w as f32, set_r.h as f32), s.dpf(RAD_CTRL), p.bg_surface0);
            } else if shov {
                fill_rr(pm, (set_r.x as f32, set_r.y as f32, set_r.w as f32, set_r.h as f32), s.dpf(RAD_CTRL), p.hover_row_bg);
            }
            let ic_x = if collapsed { set_r.x as f32 + set_r.w as f32 * 0.5 } else { set_r.x as f32 + s.dpf(14.0) };
            draw_icon(
                pm,
                IconKind::Sliders,
                ic_x,
                set_r.y as f32 + set_r.h as f32 * 0.5,
                s.dpf(14.5),
                if set_active { p.accent } else { p.ink_secondary },
            );
        });
        if !collapsed {
            let lbl = self.tr("Cài Đặt", "Settings", "设置");
            let (_, th) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(
                self.font_small,
                lbl,
                set_r.x + s.dp(28),
                set_r.y + (set_r.h - th) / 2,
                if set_active { p.ink_primary } else { p.ink_secondary },
                set_r,
            );
        }
        if collapsed && shov {
            let lbl = self.tr("Cài Đặt", "Settings", "设置");
            self.overlay.sidebar_tooltip = Some((set_r, lbl.to_string()));
        }
        self.zone(set_r, HitCmd::Tab(StudioTab::Settings));
    }

}

#[cfg(test)]
mod tests {
    use super::super::super::StudioWindow;
    use crate::ui::theme::DpiScale;

    #[test]
    fn sidebar_nav_fits_above_footer_at_960x620() {
        for dpi in [1.0_f32, 1.25] {
            let s = DpiScale(dpi);
            for dev_mode in [false, true] {
                for collapsed in [false, true] {
                    let lay = StudioWindow::compute_sidebar_nav_layout(620, dev_mode, collapsed, s);
                    assert!(lay.nav_bottom <= lay.footer_top - s.dp(8), "overflow dpi={dpi} dev={dev_mode} col={collapsed}");
                }
            }
        }
    }
}
