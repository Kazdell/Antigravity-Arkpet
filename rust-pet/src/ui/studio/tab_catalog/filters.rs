use crate::platform::gfx::{fill_rr, fill_rr_border, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::RAD_CTRL;

use super::super::widgets::BtnTone;
use super::super::{CatFilter, CatalogViewMode, HitCmd, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_catalog_search_and_import(&mut self, sb: RectI, import_btn: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let focused = self.focused_edit == Some(0);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (sb.x as f32, sb.y as f32, sb.w as f32, sb.h as f32),
                sc.dpf(RAD_CTRL),
                p.bg_base,
                if focused { p.border_control } else { p.border_subtle },
            );
            draw_icon(
                pm,
                IconKind::Search,
                sb.x as f32 + sc.dpf(17.0),
                sb.y as f32 + sb.h as f32 * 0.5,
                sc.dpf(14.0),
                p.ink_muted,
            );
        });
        if focused {
            self.draw_focus_outline(sb, sc.dpf(RAD_CTRL));
        }
        if !self.edit_has_text(0) {
            let ph = self.tr(
                "Tìm Operator, Boss, skin Arknights...",
                "Search Arknights Operator, Boss, skin...",
                "搜索明日方舟干员、Boss、皮肤...",
            );
            let (_, ph_h) = self.measure(self.font_small, ph);
            self.draw_text_clipped(
                self.font_small,
                ph,
                sb.x + sc.dp(36),
                sb.y + (sb.h - ph_h) / 2,
                p.ink_muted,
                sb,
            );
        }
        self.zone(sb, HitCmd::FocusEdit(0));
        if self.edit_has_text(0) {
            let clr_r = RectI::new(
                sb.x + sb.w - sc.dp(28),
                sb.y + (sb.h - sc.dp(22)) / 2,
                sc.dp(22),
                sc.dp(22),
            );
            let hov = clr_r.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                if hov {
                    fill_rr(
                        pm,
                        (clr_r.x as f32, clr_r.y as f32, clr_r.w as f32, clr_r.h as f32),
                        sc.dpf(RAD_CTRL),
                        p.bg_surface1,
                    );
                }
                draw_icon(
                    pm,
                    IconKind::Close,
                    clr_r.x as f32 + clr_r.w as f32 * 0.5,
                    clr_r.y as f32 + clr_r.h as f32 * 0.5,
                    sc.dpf(11.0),
                    if hov { p.ink_primary } else { p.ink_muted },
                );
            });
            self.zone(clr_r, HitCmd::ClearSearch);
        }

        let imp_hov = import_btn.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (
                    import_btn.x as f32,
                    import_btn.y as f32,
                    import_btn.w as f32,
                    import_btn.h as f32,
                ),
                sc.dpf(RAD_CTRL),
                if imp_hov { p.accent_soft_bg } else { p.bg_surface0 },
                if imp_hov { p.accent_ring } else { p.border_control },
            );
            draw_icon(
                pm,
                IconKind::FolderPlus,
                import_btn.x as f32 + import_btn.w as f32 * 0.5,
                import_btn.y as f32 + import_btn.h as f32 * 0.5,
                sc.dpf(15.0),
                if imp_hov { p.accent_soft_fg } else { p.ink_secondary },
            );
        });
        self.zone(import_btn, HitCmd::ImportSpine);
    }

    pub(super) fn draw_catalog_filters(&mut self, bar: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let chip_h = sc.dp(26);
        let cy = bar.y + sc.dp(4);
        let gap = sc.dp(5);

        let modes = [
            (CatalogViewMode::Cards, self.tr("Thẻ", "Cards", "卡片")),
            (CatalogViewMode::Gallery, self.tr("Lưới", "Grid", "网格")),
        ];
        let mode_widths: Vec<i32> = modes
            .iter()
            .map(|(_, lbl)| self.measure(self.font_badge, lbl).0 + sc.dp(14))
            .collect();
        let track_w = mode_widths.iter().sum::<i32>() + sc.dp(8);
        let show_modes = bar.w >= sc.dp(500);
        let max_chip_x = if show_modes {
            bar.x + bar.w - track_w - sc.dp(8)
        } else {
            bar.x + bar.w
        };

        let is_all = self.cat_filter == CatFilter::Arknights && self.rarity_filter == 0;
        let all_cmd = if self.cat_filter == CatFilter::Arknights && self.rarity_filter != 0 {
            HitCmd::Rarity(0)
        } else {
            HitCmd::CatFilter(CatFilter::Arknights)
        };
        let chips = [
            (self.tr("Tất cả", "All", "全部"), is_all, all_cmd),
            (
                self.tr("Yêu thích", "Favorites", "收藏"),
                self.cat_filter == CatFilter::Favorites,
                HitCmd::CatFilter(CatFilter::Favorites),
            ),
            (
                self.tr("Sẵn sàng", "Ready", "已就绪"),
                self.cat_filter == CatFilter::Ready,
                HitCmd::CatFilter(CatFilter::Ready),
            ),
            (
                "6★",
                self.rarity_filter == 6,
                HitCmd::Rarity(if self.rarity_filter == 6 { 0 } else { 6 }),
            ),
            (
                "5★",
                self.rarity_filter == 5,
                HitCmd::Rarity(if self.rarity_filter == 5 { 0 } else { 5 }),
            ),
            (
                "Boss",
                self.cat_filter == CatFilter::Bosses,
                HitCmd::CatFilter(CatFilter::Bosses),
            ),
        ];

        let mut cx = bar.x;
        for (lbl, active, cmd) in chips {
            cx = self.draw_filter_chip(cx, cy, chip_h, max_chip_x, gap, lbl, active, cmd);
        }

        if show_modes {
            let track_x = bar.x + bar.w - track_w;
            let track_r = RectI::new(track_x, cy, track_w, chip_h);
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (track_r.x as f32, track_r.y as f32, track_r.w as f32, track_r.h as f32),
                    sc.dpf(RAD_CTRL),
                    p.bg_base,
                    p.border_subtle,
                );
            });
            let mut mx = track_x + sc.dp(3);
            for ((vm, lbl), mw) in modes.into_iter().zip(mode_widths) {
                let r = RectI::new(mx, cy + sc.dp(2), mw, chip_h - sc.dp(4));
                let active = self.cat_view_mode == vm
                    || (vm == CatalogViewMode::Gallery
                        && self.cat_view_mode != CatalogViewMode::Cards);
                let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
                if active || hov {
                    self.with_pm(|pm| {
                        fill_rr(
                            pm,
                            (r.x as f32, r.y as f32, r.w as f32, r.h as f32),
                            sc.dpf(RAD_CTRL),
                            if active { p.accent_soft_bg } else { p.bg_surface1 },
                        );
                    });
                }
                let (tw, th) = self.measure(self.font_badge, lbl);
                self.draw_text(
                    self.font_badge,
                    lbl,
                    r.x + (r.w - tw) / 2,
                    r.y + (r.h - th) / 2,
                    if active { p.accent_soft_fg } else { p.ink_secondary },
                );
                self.zone(r, HitCmd::CatViewMode(vm));
                mx += mw + sc.dp(2);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_filter_chip(
        &mut self,
        x: i32,
        y: i32,
        h: i32,
        max_x: i32,
        gap: i32,
        label: &str,
        active: bool,
        cmd: HitCmd,
    ) -> i32 {
        let sc = self.dpi_scale;
        let w = self.measure(self.font_badge, label).0 + sc.dp(16);
        if x + w > max_x {
            return x;
        }
        let r = RectI::new(x, y, w, h);
        let tone = if active { BtnTone::SoftActive } else { BtnTone::Secondary };
        self.draw_pill_btn(&r, label, tone, None);
        self.zone(r, cmd);
        x + w + gap
    }
}
