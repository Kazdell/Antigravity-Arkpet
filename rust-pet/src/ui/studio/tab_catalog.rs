use std::collections::HashSet;
use std::time::Instant;

use crate::platform::gfx::{
    fill_ambient_glow, fill_rr, fill_rr_border, stroke_rr, stroke_top_rim, RectI,
};

use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    ACCENT_RGB, ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, ACCENT_TOP, BG_BTN_HOV, BG_CARD,
    BG_CARD_HOV, BG_CARD_SEL, BG_INSET, BG_INSPECTOR, BORDER_INSET, HAIRLINE, INK_MUTED,
    INK_PRIMARY, INK_SECONDARY, OK_FG, WARN_FG,
};
use super::widgets::BtnTone;
use super::{CatFilter, CatalogArtMode, CatalogViewMode, HitCmd, ScrollTarget, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_tab_catalog(&mut self, _content: RectI) {
        let l = self.layouts().catalog;
        let sb = l.search_box;
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (sb.x as f32, sb.y as f32, sb.w as f32, sb.h as f32),
                8.0,
                BG_INSET,
                BORDER_INSET,
            );
            draw_icon(
                pm,
                IconKind::Search,
                sb.x as f32 + 17.0,
                sb.y as f32 + 17.0,
                14.0,
                INK_MUTED,
            );
        });
        if !self.edit_has_text(0) {
            let ph = self.tr(
                "Tìm Operator, Boss, skin Arknights...",
                "Search Arknights Operator, Boss, skin...",
                "搜索明日方舟干员、Boss、皮肤...",
            );
            self.draw_text_clipped(
                self.font_small,
                ph,
                sb.x + 36,
                sb.y + 10,
                INK_MUTED,
                sb,
            );
        }
        self.zone(sb, HitCmd::FocusEdit(0));

        let imp_lbl = self.tr("Import Spine", "Import Spine", "导入 Spine");
        self.draw_pill_btn(
            &l.import_btn,
            imp_lbl,
            BtnTone::AccentOutline,
            Some(IconKind::FolderPlus),
        );
        self.zone(l.import_btn, HitCmd::ImportSpine);

        self.draw_catalog_filters(l.filters_bar);
        self.draw_catalog_grid(l.grid_area);
        self.draw_catalog_inspector(l.inspector);
    }

    fn draw_filter_cat_pills(&mut self, bar: RectI) {
        let (n_ark, n_boss, n_ready) = self
            .catalog
            .as_ref()
            .map(|c| {
                let all_r = c
                    .operator_groups
                    .iter()
                    .chain(c.boss_groups.iter())
                    .filter(|g| g.any_baked)
                    .count();
                (c.operator_groups.len(), c.boss_groups.len(), all_r)
            })
            .unwrap_or((0, 0, 0));
        let n_fav = self
            .catalog
            .as_ref()
            .map(|c| self.settings.favorite_pets.iter().filter(|id| c.by_id.contains_key(*id)).count())
            .unwrap_or(0);

        let cats = [
            (CatFilter::Arknights, format!("{} ({n_ark})", self.tr("Arknights", "Operators", "干员"))),
            (CatFilter::Bosses, format!("{} ({n_boss})", self.tr("Bosses", "Bosses", "Boss"))),
            (CatFilter::Favorites, format!("{} ({n_fav})", self.tr("Yêu thích", "Favorites", "收藏"))),
            (CatFilter::Ready, format!("{} ({n_ready})", self.tr("Sẵn sàng", "Ready", "已就绪"))),
        ];
        let mut cx = bar.x;
        for (cf, lbl) in cats {
            let cw = self.measure(self.font_small, &lbl).0 + 20;
            if cx + cw > bar.x + bar.w {
                break;
            }
            let r = RectI::new(cx, bar.y, cw, 28);
            let tone = if self.cat_filter == cf { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&r, &lbl, tone, None);
            self.zone(r, HitCmd::CatFilter(cf));
            cx += cw + 6;
        }
    }

    fn draw_filter_rarity_pills(&mut self, bar: RectI) {
        let mut rx = bar.x;
        let ry = bar.y + 34;
        let all_lbl = self.tr("Tất cả ★", "All ★", "全部 ★");
        for (rv, lbl) in [(0, all_lbl), (6, "6★"), (5, "5★"), (4, "4★"), (3, "1-3★")] {
            let rw = self.measure(self.font_small, lbl).0 + 18;
            let r = RectI::new(rx, ry, rw, 26);
            let tone = if self.rarity_filter == rv { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&r, lbl, tone, None);
            self.zone(r, HitCmd::Rarity(rv));
            rx += rw + 6;
        }
    }

    fn draw_filter_view_pills(&mut self, bar: RectI) {
        let row3_y = bar.y + 66;
        let mut ax = bar.x;
        for (am, lbl) in [(CatalogArtMode::Model, "Model"), (CatalogArtMode::Portrait, "Portrait")] {
            let w = self.measure(self.font_badge, lbl).0 + 18;
            let r = RectI::new(ax, row3_y, w, 24);
            let tone = if self.cat_art_mode == am { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&r, lbl, tone, None);
            self.zone(r, HitCmd::CatArtMode(am));
            ax += w + 5;
        }

        let modes = [
            (CatalogViewMode::Cards, self.tr("Thẻ", "Cards", "卡片")),
            (CatalogViewMode::Gallery, self.tr("Lưới lớn", "Grid", "大图网格")),
            (CatalogViewMode::Showcase, self.tr("Xem mẫu", "Showcase", "预览展示")),
        ];
        let mode_widths: Vec<i32> = modes.iter().map(|(_, lbl)| self.measure(self.font_badge, lbl).0 + 18).collect();
        let total_mw: i32 = mode_widths.iter().sum::<i32>() + (modes.len() as i32 - 1) * 5;
        let mut vx = (bar.x + bar.w - total_mw).max(ax + 10);
        for ((vm, lbl), mw) in modes.into_iter().zip(mode_widths) {
            if vx + mw > bar.x + bar.w {
                break;
            }
            let r = RectI::new(vx, row3_y, mw, 24);
            let tone = if self.cat_view_mode == vm { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&r, lbl, tone, None);
            self.zone(r, HitCmd::CatViewMode(vm));
            vx += mw + 5;
        }
    }

    fn draw_catalog_filters(&mut self, bar: RectI) {
        self.draw_filter_cat_pills(bar);
        self.draw_filter_rarity_pills(bar);
        self.draw_filter_view_pills(bar);
    }

    fn catalog_grid_metrics(&self, area: RectI) -> (usize, i32, i32, bool) {
        let is_wide = area.w >= 720;
        match self.cat_view_mode {
            CatalogViewMode::Gallery => {
                let target_w = if is_wide { 194 } else { 152 };
                let cols = (area.w / target_w).clamp(2, 6) as usize;
                let card_h = if is_wide { 210 } else { 176 };
                let thumb = if is_wide { 116 } else { 88 };
                (cols, card_h, thumb, true)
            }
            CatalogViewMode::Cards | CatalogViewMode::Showcase => {
                let target_w = if is_wide { 280 } else { 226 };
                let cols = (area.w / target_w).clamp(1, 4) as usize;
                let card_h = if is_wide { 102 } else { 86 };
                let thumb = if is_wide { 68 } else { 54 };
                (cols, card_h, thumb, false)
            }
        }
    }

    fn draw_catalog_grid(&mut self, area: RectI) {
        let gap = 10;
        let (cols, card_h, thumb_side, is_gallery) = self.catalog_grid_metrics(area);

        let total_rows = self.filtered_groups.len().div_ceil(cols) as i32;
        let max_scroll = (total_rows * (card_h + gap) - area.h).max(0);
        self.grid_max_scroll = max_scroll;
        self.grid_scroll = self.grid_scroll.clamp(0, max_scroll);
        let grid_w = if max_scroll > 0 { (area.w - 14).max(160) } else { area.w };
        let card_w = ((grid_w - gap * (cols as i32 - 1)) / cols as i32).max(120);

        let favs: HashSet<String> = self.settings.favorite_pets.iter().cloned().collect();
        let count = self.filtered_groups.len();
        for idx in 0..count {
            let cy = area.y + (idx / cols) as i32 * (card_h + gap) - self.grid_scroll;
            if cy + card_h <= area.y || cy >= area.y + area.h {
                continue;
            }
            let cx = area.x + (idx % cols) as i32 * (card_w + gap);
            let card_r = RectI::new(cx, cy, card_w, card_h);
            if is_gallery {
                self.draw_catalog_gallery_card(idx, card_r, area, &favs, thumb_side);
            } else {
                self.draw_catalog_card(idx, card_r, area, &favs, thumb_side);
            }
        }
        self.draw_scrollbar(ScrollTarget::CatalogGrid, area, self.grid_scroll, max_scroll, area.h);
    }

    fn draw_card_frame(&mut self, card_r: RectI, clip: RectI, sel: bool, hov: bool) -> Option<(i32, i32)> {
        let bg = if sel { BG_CARD_SEL } else if hov { BG_CARD_HOV } else { BG_CARD };
        let fully_inside = card_r.y >= clip.y && card_r.y + card_r.h <= clip.y + clip.h;
        let draw_y = card_r.y.max(clip.y);
        let draw_h = (card_r.y + card_r.h).min(clip.y + clip.h) - draw_y;
        if draw_h <= 2 {
            return None;
        }
        self.with_pm(|pm| {
            fill_rr(
                pm,
                (card_r.x as f32, draw_y as f32, card_r.w as f32, draw_h as f32),
                if fully_inside { 10.0 } else { 4.0 },
                bg,
            );
            if sel && fully_inside {
                stroke_rr(
                    pm,
                    (card_r.x as f32 + 0.5, card_r.y as f32 + 0.5, card_r.w as f32 - 1.0, card_r.h as f32 - 1.0),
                    10.0,
                    1.0,
                    ACCENT_RING,
                );
                fill_rr(pm, (card_r.x as f32 + 2.0, card_r.y as f32 + 18.0, 3.0, (card_r.h - 36).max(24) as f32), 1.5, ACCENT_TOP);
            } else if fully_inside {
                stroke_top_rim(pm, (card_r.x as f32, card_r.y as f32, card_r.w as f32, card_r.h as f32), 10.0, HAIRLINE);
            }
        });
        Some((draw_y, draw_h))
    }

    fn draw_card_star_badge(&mut self, star_r: RectI, clip: RectI, is_fav: bool, first_id: &str) {
        if star_r.y < clip.y || star_r.y + star_r.h > clip.y + clip.h {
            return;
        }
        self.with_pm(|pm| {
            draw_icon(
                pm,
                IconKind::Star(is_fav),
                star_r.x as f32 + 11.0,
                star_r.y as f32 + 11.0,
                13.5,
                if is_fav { WARN_FG } else { INK_MUTED },
            )
        });
        self.zone(star_r, HitCmd::ToggleFav(first_id.to_string()));
    }

    fn draw_card_thumb_placeholder(&mut self, thumb_x: i32, thumb_y: i32, thumb_side: i32, clip: RectI) {
        let ty = thumb_y.max(clip.y);
        let th = ((thumb_y + thumb_side).min(clip.y + clip.h) - ty).max(0);
        if th > 2 {
            self.with_pm(|pm| fill_rr(pm, (thumb_x as f32, ty as f32, thumb_side as f32, th as f32), 8.0, BG_INSET));
        }
    }

    fn draw_catalog_card(&mut self, idx: usize, card_r: RectI, clip: RectI, favs: &HashSet<String>, thumb_side: i32) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let Some((draw_y, draw_h)) = self.draw_card_frame(card_r, clip, sel, hov) else {
            return;
        };
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);
        let thumb_x = cx + 12;
        let thumb_y = cy + (card_h - thumb_side) / 2;

        if let Some(v0) = g.variants.first() {
            if let Some(thumb) = self.load_catalog_thumb(v0, thumb_side as usize) {
                self.blit_rgba_clipped(&thumb, thumb_side as usize, thumb_side as usize, thumb_x, thumb_y, clip);
            } else {
                self.draw_card_thumb_placeholder(thumb_x, thumb_y, thumb_side, clip);
            }
            let is_fav = g.variants.iter().any(|v| favs.contains(&v.id));
            self.draw_card_star_badge(RectI::new(cx + card_w - 30, cy + 10, 22, 22), clip, is_fav, &v0.id);
        }

        let text_x = thumb_x + thumb_side + 12;
        let text_y = cy + (card_h - 42) / 2;
        let nm = self.truncate(self.font_h2, &g.name, (cx + card_w - 34 - text_x).max(40));
        self.draw_text_clipped(self.font_h2, &nm, text_x, text_y, INK_PRIMARY, clip);
        let dot_cy = text_y + 31;
        let dot_col = if g.any_baked { OK_FG } else { INK_MUTED };
        if dot_cy >= clip.y + 4 && dot_cy <= clip.y + clip.h - 4 {
            self.with_pm(|pm| crate::platform::gfx::fill_circle(pm, (text_x + 4) as f32, dot_cy as f32, 3.0, dot_col));
        }
        let meta = if g.any_baked {
            let unit = self.tr("skin", "skins", "套皮肤");
            format!("{}★ · {} {unit}", g.rarity, g.variants.len())
        } else {
            let unbaked = self.tr("Chưa tải", "Not baked", "未加载");
            format!("{}★ · {unbaked}", g.rarity)
        };
        let meta_col = if g.any_baked { INK_SECONDARY } else { INK_MUTED };
        self.draw_text_clipped(self.font_small, &meta, text_x + 12, text_y + 24, meta_col, clip);
        self.zone(RectI::new(cx, draw_y, card_w, draw_h), HitCmd::SelectGroup(idx));
    }

    fn draw_catalog_gallery_card(&mut self, idx: usize, card_r: RectI, clip: RectI, favs: &HashSet<String>, thumb_side: i32) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let Some((draw_y, draw_h)) = self.draw_card_frame(card_r, clip, sel, hov) else {
            return;
        };
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);
        let stage_h = (card_h - 58).max(90);
        let stage_r = RectI::new(cx + 10, cy + 10, card_w - 20, stage_h);
        let sty = stage_r.y.max(clip.y);
        let sth = ((stage_r.y + stage_r.h).min(clip.y + clip.h) - sty).max(0);
        if sth > 2 {
            self.with_pm(|pm| {
                fill_rr(pm, (stage_r.x as f32, sty as f32, stage_r.w as f32, sth as f32), 8.0, [11, 15, 22, 190]);
            });
        }

        if let Some(v0) = g.variants.first() {
            let thumb_x = stage_r.x + (stage_r.w - thumb_side) / 2;
            let thumb_y = stage_r.y + (stage_r.h - thumb_side) / 2;
            if let Some(thumb) = self.load_catalog_thumb(v0, thumb_side as usize) {
                self.blit_rgba_clipped(&thumb, thumb_side as usize, thumb_side as usize, thumb_x, thumb_y, clip);
            }
            let is_fav = g.variants.iter().any(|v| favs.contains(&v.id));
            self.draw_card_star_badge(RectI::new(cx + card_w - 30, cy + 12, 22, 22), clip, is_fav, &v0.id);
        }

        let nm = self.truncate(self.font_h2, &g.name, card_w - 20);
        let (nw, _) = self.measure(self.font_h2, &nm);
        self.draw_text_clipped(self.font_h2, &nm, cx + (card_w - nw) / 2, cy + stage_h + 16, INK_PRIMARY, clip);

        let meta = if g.any_baked {
            let unit = self.tr("skin", "skins", "套皮肤");
            format!("{}★ · {} {unit}", g.rarity, g.variants.len())
        } else {
            let unbaked = self.tr("Chưa tải", "Not baked", "未加载");
            format!("{}★ · {unbaked}", g.rarity)
        };
        let (mw, _) = self.measure(self.font_small, &meta);
        let dot_x = cx + (card_w - mw - 10) / 2;
        let dot_cy = cy + stage_h + 43;
        if dot_cy >= clip.y + 4 && dot_cy <= clip.y + clip.h - 4 {
            self.with_pm(|pm| crate::platform::gfx::fill_circle(pm, (dot_x + 3) as f32, dot_cy as f32, 2.8, if g.any_baked { OK_FG } else { INK_MUTED }));
        }
        self.draw_text_clipped(
            self.font_small,
            &meta,
            dot_x + 10,
            cy + stage_h + 36,
            if g.any_baked { INK_SECONDARY } else { INK_MUTED },
            clip,
        );

        self.zone(RectI::new(cx, draw_y, card_w, draw_h), HitCmd::SelectGroup(idx));
    }

    fn preview_box_rect(insp: RectI) -> (RectI, i32) {
        let preview_box_h = ((insp.w - 24).min((insp.h as f32 * 0.43) as i32)).clamp(168, 400);
        (RectI::new(insp.x + 12, insp.y + 12, insp.w - 24, preview_box_h), preview_box_h)
    }

    pub(super) fn draw_preview_box_only(&mut self, insp: RectI) -> RectI {
        let (box_r, preview_box_h) = Self::preview_box_rect(insp);
        self.with_pm(|pm| {
            fill_rr(pm, (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32), 10.0, BG_INSPECTOR);
            fill_ambient_glow(
                pm,
                (insp.x as f32 + insp.w as f32 * 0.5, insp.y as f32 + preview_box_h as f32 * 0.52),
                (preview_box_h as f32 * 0.95).max(175.0),
                (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                10.0,
                ACCENT_RGB,
                22,
            );
            fill_rr(pm, (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32), 10.0, [9, 12, 18, 210]);
        });
        self.render_inspector_preview_content(insp, preview_box_h, false);
        box_r
    }

    fn draw_catalog_inspector(&mut self, insp: RectI) {
        let (box_r, preview_box_h) = Self::preview_box_rect(insp);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (insp.x as f32, insp.y as f32, insp.w as f32, insp.h as f32),
                12.0,
                BG_INSPECTOR,
                HAIRLINE,
            );
            fill_ambient_glow(
                pm,
                (insp.x as f32 + insp.w as f32 * 0.5, insp.y as f32 + preview_box_h as f32 * 0.52),
                (preview_box_h as f32 * 0.95).max(175.0),
                (insp.x as f32 + 1.0, insp.y as f32 + 1.0, insp.w as f32 - 2.0, preview_box_h as f32 + 22.0),
                11.0,
                ACCENT_RGB,
                22,
            );
            fill_rr(
                pm,
                (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32),
                10.0,
                [9, 12, 18, 210],
            );
        });

        let title_y = self.draw_inspector_preview(insp, preview_box_h);
        if self.filtered_groups.get(self.selected_group_idx).is_some() {
            self.draw_inspector_variants(insp, title_y);
        }
    }

    fn step_preview_frame(&mut self, active_clip: &str, side: usize) -> bool {
        let Some(p) = &mut self.preview_player else {
            return false;
        };
        if !p.has_clip(active_clip) {
            return false;
        }
        let now = Instant::now();
        let dt = (now - self.last_preview_t).as_secs_f32().clamp(0.005, 0.05);
        self.last_preview_t = now;
        if !self.preview_zoom {
            p.step_and_render_rgba(active_clip, dt, self.preview_flip, side, side, &mut self.preview_rgba);
            return true;
        }
        let r_side = (side * 3) / 2;
        let mut big = std::mem::take(&mut self.preview_zoom_buf);
        p.step_and_render_rgba(active_clip, dt, self.preview_flip, r_side, r_side, &mut big);
        let ox = (r_side - side) / 2;
        let oy = (r_side - side) / 2;
        let need = side * side * 4;
        if self.preview_rgba.len() != need {
            self.preview_rgba.resize(need, 0);
        }
        for row in 0..side {
            let src_off = ((oy + row) * r_side + ox) * 4;
            let dst_off = row * side * 4;
            self.preview_rgba[dst_off..dst_off + side * 4]
                .copy_from_slice(&big[src_off..src_off + side * 4]);
        }
        self.preview_zoom_buf = big;
        true
    }

    fn draw_preview_wip_notice(&mut self, insp: RectI, preview_box_h: i32, active_clip: &str) {
        let clip_name = match active_clip {
            "grab" => "Grab",
            "fall" => "Fall",
            _ => active_clip,
        };
        let badge = self.tr("ĐANG PHÁT TRIỂN", "IN DEVELOPMENT", "开发中");
        let (bw, _) = self.measure(self.font_badge, badge);
        let pill_w = bw + 22;
        let pill_x = insp.x + (insp.w - pill_w) / 2;
        let mid_y = insp.y + 12 + preview_box_h / 2;
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (pill_x as f32, (mid_y - 34) as f32, pill_w as f32, 22.0),
                11.0,
                [250, 204, 21, 26],
                [250, 204, 21, 95],
            );
        });
        self.draw_text(self.font_badge, badge, pill_x + 11, mid_y - 30, WARN_FG);
        let title = match self.lang_code() {
            "en" => format!("{clip_name} animation in development"),
            "zh" => format!("{clip_name} 动作开发中"),
            _ => format!("Động tác {clip_name} đang phát triển"),
        };
        let (tw, _) = self.measure(self.font_h2, &title);
        self.draw_text(self.font_h2, &title, insp.x + (insp.w - tw) / 2, mid_y - 2, INK_PRIMARY);
        let sub_raw = self.tr(
            "Trang phục này chưa có dữ liệu động tác.",
            "No motion data for this outfit yet.",
            "该皮肤暂无此动作数据。",
        );
        let sub = self.truncate(self.font_small, sub_raw, insp.w - 40);
        let (sw, _) = self.measure(self.font_small, &sub);
        self.draw_text(self.font_small, &sub, insp.x + (insp.w - sw) / 2, mid_y + 22, INK_MUTED);
    }

    fn render_inspector_preview_content(&mut self, insp: RectI, preview_box_h: i32, register_zones: bool) {
        let side = (preview_box_h - 16).max(150) as usize;
        let active_clip = self.preview_clip;
        let clip_ready = self.preview_player.as_ref().is_some_and(|p| p.has_clip(active_clip));
        if self.step_preview_frame(active_clip, side) {
            let tmp_rgba = std::mem::take(&mut self.preview_rgba);
            let px = insp.x + (insp.w - side as i32) / 2;
            let py = insp.y + 12 + (preview_box_h - side as i32) / 2;
            self.blit_rgba_clipped(&tmp_rgba, side, side, px, py, insp);
            self.preview_rgba = tmp_rgba;

            let b_zoom = RectI::new(insp.x + insp.w - 60, insp.y + 18, 42, 22);
            let b_flip = RectI::new(insp.x + insp.w - 106, insp.y + 18, 42, 22);
            let flip_tone = if self.preview_flip { BtnTone::SoftActive } else { BtnTone::Secondary };
            let zoom_tone = if self.preview_zoom { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&b_flip, self.tr("Đảo", "Flip", "翻转"), flip_tone, None);
            self.draw_pill_btn(&b_zoom, if self.preview_zoom { "1.5x" } else { "1x" }, zoom_tone, None);
            if register_zones {
                self.zone(b_flip, HitCmd::TogglePreviewFlip);
                self.zone(b_zoom, HitCmd::TogglePreviewZoom);
            }
        } else if self.preview_player.is_some() && !clip_ready {
            self.draw_preview_wip_notice(insp, preview_box_h, active_clip);
        } else {
            let lbl = self.tr("Chưa tải cache xem trước", "Preview cache not loaded", "未加载预览缓存");
            let (lw, _) = self.measure(self.font_small, lbl);
            self.draw_text(self.font_small, lbl, insp.x + (insp.w - lw) / 2, insp.y + preview_box_h / 2, INK_MUTED);
        }
    }

    fn draw_inspector_preview(&mut self, insp: RectI, preview_box_h: i32) -> i32 {
        self.render_inspector_preview_content(insp, preview_box_h, true);
        let row1 = [("interact", "Interact"), ("move", "Move"), ("idle", "Relax"), ("sit", "Sit"), ("sleep", "Sleep")];
        let row2 = [("grab", "Grab"), ("fall", "Fall")];
        let seg_y = insp.y + 12 + preview_box_h + 8;
        let seg_w = insp.w - 24;
        self.with_pm(|pm| fill_rr(pm, ((insp.x + 12) as f32, seg_y as f32, seg_w as f32, 56.0), 8.0, BG_INSET));
        self.draw_preview_clip_row(&row1, insp.x + 15, seg_y + 3, insp.w - 30, 24, false);
        self.draw_preview_clip_row(&row2, insp.x + 15, seg_y + 29, insp.w - 30, 24, true);
        seg_y + 64
    }

    fn clip_row_label(&self, cl: &str, max_w: i32, show_wip_suffix: bool, clip_ready: bool) -> String {
        if !show_wip_suffix || clip_ready {
            return cl.to_string();
        }
        let full = match self.lang_code() {
            "en" => format!("{cl} · In Dev"),
            "zh" => format!("{cl} · 开发中"),
            _ => format!("{cl} · Đang phát triển"),
        };
        if self.measure(self.font_badge, &full).0 <= max_w {
            return full;
        }
        let short = match self.lang_code() {
            "en" => format!("{cl} (WIP)"),
            "zh" => format!("{cl} (开发中)"),
            _ => format!("{cl} (Đang PT)"),
        };
        if self.measure(self.font_badge, &short).0 <= max_w {
            short
        } else {
            cl.to_string()
        }
    }

    fn draw_preview_clip_row(
        &mut self,
        clips: &[(&'static str, &'static str)],
        x0: i32,
        y: i32,
        avail_w: i32,
        h: i32,
        show_wip_suffix: bool,
    ) {
        let count = clips.len().max(1) as i32;
        let pw = avail_w / count;
        let has_player = self.preview_player.is_some();
        for (i, (ck, cl)) in clips.iter().enumerate() {
            let pr = RectI::new(x0 + i as i32 * pw, y, pw - 2, h);
            let active = self.preview_clip == *ck;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            let clip_ready = !has_player || self.preview_player.as_ref().is_some_and(|p| p.has_clip(ck));
            if active || hov {
                let bg = match (active, clip_ready) {
                    (true, true) => ACCENT_SOFT_BG,
                    (true, false) => [250, 204, 21, 28],
                    (false, _) => BG_BTN_HOV,
                };
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), 6.0, bg));
            }
            let lbl = self.clip_row_label(cl, pr.w - 8, show_wip_suffix, clip_ready);
            let fg = match (active, clip_ready) {
                (true, true) => ACCENT_SOFT_FG,
                (true, false) => WARN_FG,
                (false, true) => INK_SECONDARY,
                (false, false) => INK_MUTED,
            };
            let (tw, th) = self.measure(self.font_badge, &lbl);
            self.draw_text(self.font_badge, &lbl, pr.x + (pr.w - tw) / 2, pr.y + (pr.h - th) / 2, fg);
            self.zone(pr, HitCmd::PreviewClip(ck));
        }
    }

    fn draw_variant_row(
        &mut self,
        vr: RectI,
        list_clip: RectI,
        id: &str,
        skin_label: &str,
        is_baked: bool,
    ) {
        let sel = id == self.selected_variant_id;
        let hov = vr.contains(self.hover_pt.0, self.hover_pt.1);
        let draw_y = vr.y.max(list_clip.y);
        let draw_h = (vr.y + vr.h).min(list_clip.y + list_clip.h) - draw_y;
        if draw_h <= 4 {
            return;
        }
        self.with_pm(|pm| {
            let bg = if sel { ACCENT_SOFT_BG } else if hov { BG_CARD_HOV } else { BG_CARD };
            fill_rr(pm, (vr.x as f32, draw_y as f32, vr.w as f32, draw_h as f32), 7.0, bg);
            if sel && vr.y >= list_clip.y && vr.y + vr.h <= list_clip.y + list_clip.h {
                stroke_rr(pm, (vr.x as f32 + 0.5, vr.y as f32 + 0.5, vr.w as f32 - 1.0, vr.h as f32 - 1.0), 7.0, 1.0, ACCENT_RING);
            }
        });
        let badge_txt = if is_baked {
            self.tr("Sẵn sàng", "Ready", "就绪")
        } else {
            self.tr("Chưa tải", "Not baked", "未加载")
        };
        let (bw, _) = self.measure(self.font_badge, badge_txt);
        let lbl = self.truncate(self.font_small, skin_label, vr.w - bw - 34);
        self.draw_text_clipped(self.font_small, &lbl, vr.x + 12, vr.y + 8, if sel { INK_PRIMARY } else { INK_SECONDARY }, list_clip);
        self.draw_text_clipped(self.font_badge, badge_txt, vr.x + vr.w - bw - 10, vr.y + 9, if is_baked { OK_FG } else { INK_MUTED }, list_clip);
        self.zone(RectI::new(vr.x, draw_y, vr.w, draw_h), HitCmd::SelectVariant(id.to_string()));
    }

    fn draw_inspector_variants(&mut self, insp: RectI, title_y: i32) {
        let Some(g) = self.filtered_groups.get(self.selected_group_idx).cloned() else {
            return;
        };
        let nm = self.truncate(self.font_h1, &g.name, insp.w - 28);
        self.draw_text(self.font_h1, &nm, insp.x + 14, title_y, INK_PRIMARY);
        let unit = self.tr("trang phục", "outfits", "套皮肤");
        let sub = format!("{}★ · {} · {} {unit}", g.rarity, g.series, g.variants.len());
        self.draw_text(self.font_small, &sub, insp.x + 14, title_y + 24, INK_SECONDARY);
        self.draw_text(self.font_badge, self.tr("TRANG PHỤC / DẠNG", "OUTFITS / FORMS", "皮肤 / 形态"), insp.x + 14, title_y + 48, INK_MUTED);

        let list_y0 = title_y + 68;
        let footer_top = insp.y + insp.h - 86;
        let list_h = (footer_top - list_y0 - 10).max(40);
        let list_clip = RectI::new(insp.x + 12, list_y0, insp.w - 24, list_h);
        let max_sk = ((g.variants.len() as i32 * 34) - list_h).max(0);
        self.skin_max_scroll = max_sk;
        self.skin_scroll = self.skin_scroll.clamp(0, max_sk);
        let item_w = if max_sk > 0 { insp.w - 40 } else { insp.w - 28 };

        for (vi, v) in g.variants.iter().enumerate() {
            let vy = list_y0 + vi as i32 * 34 - self.skin_scroll;
            if vy + 30 <= list_clip.y || vy >= list_clip.y + list_clip.h {
                continue;
            }
            self.draw_variant_row(RectI::new(insp.x + 14, vy, item_w, 30), list_clip, &v.id, &v.skin_label, v.is_baked);
        }
        self.draw_scrollbar(ScrollTarget::CatalogSkins, list_clip, self.skin_scroll, max_sk, list_clip.h);

        let cur_id = self.selected_variant_id.clone();
        let is_main = cur_id == self.settings.pet_id;
        let main_btn = RectI::new(insp.x + 14, insp.y + insp.h - 78, insp.w - 28, 34);
        let comp_btn = RectI::new(insp.x + 14, insp.y + insp.h - 38, insp.w - 28, 28);
        let cur_name = g.variants.iter().find(|v| v.id == cur_id).map(|v| v.name.clone()).unwrap_or_else(|| g.name.clone());
        let main_lbl = if is_main {
            self.tr("Đang là Pet chính", "Active Main Pet", "当前主宠")
        } else {
            self.tr("Chọn làm Pet chính", "Set as Main Pet", "设为主宠")
        };
        let comp_max = self.settings.swarm_max_companions.clamp(1, 5);
        let comp_cnt = self.settings.companion_pets.len();
        let comp_lbl = match self.lang_code() {
            "en" => format!("+ Add Companion ({comp_cnt}/{comp_max})"),
            "zh" => format!("+ 添加副宠 ({comp_cnt}/{comp_max})"),
            _ => format!("+ Thả làm Pet phụ ({comp_cnt}/{comp_max})"),
        };
        self.draw_pill_btn(
            &main_btn,
            main_lbl,
            if is_main { BtnTone::SoftSuccess } else { BtnTone::PrimaryCta },
            if is_main { Some(IconKind::Check) } else { None },
        );
        self.draw_pill_btn(
            &comp_btn,
            &comp_lbl,
            BtnTone::Secondary,
            None,
        );
        self.zone(main_btn, HitCmd::ApplyAsMain(cur_id.clone(), cur_name));
        self.zone(comp_btn, HitCmd::AddAsCompanion(cur_id));
    }
}
