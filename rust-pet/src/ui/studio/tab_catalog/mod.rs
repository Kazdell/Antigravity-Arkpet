use std::collections::HashSet;
use std::time::Instant;

use crate::core::persona::PersonaArchetype;
use crate::platform::gfx::{
    draw_prts_panel, fill_ambient_glow, fill_dot_matrix, fill_rr, fill_rr_border, fill_rr_shadow,
    stroke_focus_ring, stroke_prts_brackets, stroke_rr, RectI,
};

use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::particles::draw_reaction_particles;
use crate::ui::theme::{
    ACCENT_PRTS, ACCENT_RGB, ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_BTN_HOV, BG_CARD,
    BG_CARD_HOV, BG_CARD_SEL, BG_ELEVATED, BG_INSET, BG_SURFACE, BORDER_CONTROL,
    BORDER_INSET,
    BORDER_SUBTLE, FOCUS_RING, INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_FG, PRTS_CYAN,
    PRTS_CYAN_RING, PRTS_CYAN_SOFT, PRTS_DOT_MATRIX, RAD_CARD, RAD_CTRL, RARITY_4,
    RARITY_5, RARITY_6, RARITY_BOSS, RARITY_LOW, WARN_FG,
};
mod inspector;

use super::widgets::BtnTone;
use super::{CatFilter, CatalogArtMode, CatalogViewMode, HitCmd, ScrollTarget, StudioWindow};

const PERSONA_CYCLE: [Option<PersonaArchetype>; 10] = [
    None,
    Some(PersonaArchetype::GentleWarm),
    Some(PersonaArchetype::CheerfulEnergetic),
    Some(PersonaArchetype::CoolStoic),
    Some(PersonaArchetype::VeteranMature),
    Some(PersonaArchetype::FieryHotheaded),
    Some(PersonaArchetype::ScholarTactician),
    Some(PersonaArchetype::ShyReserved),
    Some(PersonaArchetype::BossImposing),
    Some(PersonaArchetype::MechanicalUnit),
];

fn is_boss_series(series: &str) -> bool {
    series.eq_ignore_ascii_case("ark-boss") || series.to_ascii_lowercase().contains("boss")
}

fn format_rarity_badge(series: &str, rarity: i32) -> String {
    if is_boss_series(series) {
        "★".to_string()
    } else {
        format!("{rarity}★")
    }
}

fn rarity_accent_color(series: &str, rarity: i32) -> [u8; 4] {
    if is_boss_series(series) {
        RARITY_BOSS
    } else if rarity >= 6 {
        RARITY_6
    } else if rarity == 5 {
        RARITY_5
    } else if rarity == 4 {
        RARITY_4
    } else {
        RARITY_LOW
    }
}

impl StudioWindow {
    pub(super) fn draw_tab_catalog(&mut self, _content: RectI) {
        let l = self.layouts().catalog;
        let sc = self.dpi_scale;
        let sb = l.search_box;
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (sb.x as f32, sb.y as f32, sb.w as f32, sb.h as f32),
                sc.dpf(RAD_CTRL),
                BG_INSET,
                BORDER_INSET,
            );
            draw_icon(
                pm,
                IconKind::Search,
                sb.x as f32 + sc.dpf(17.0),
                sb.y as f32 + sb.h as f32 * 0.5,
                sc.dpf(14.0),
                INK_MUTED,
            );
        });
        if self.focused_edit == Some(0) {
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
                INK_MUTED,
                sb,
            );
        }
        self.zone(sb, HitCmd::FocusEdit(0));
        if self.edit_has_text(0) {
            let clr_r = RectI::new(sb.x + sb.w - sc.dp(28), sb.y + (sb.h - sc.dp(22)) / 2, sc.dp(22), sc.dp(22));
            let hov = clr_r.contains(self.hover_pt.0, self.hover_pt.1);
            self.with_pm(|pm| {
                if hov {
                    fill_rr(
                        pm,
                        (clr_r.x as f32, clr_r.y as f32, clr_r.w as f32, clr_r.h as f32),
                        sc.dpf(RAD_CTRL),
                        BG_BTN_HOV,
                    );
                }
                draw_icon(
                    pm,
                    IconKind::Close,
                    clr_r.x as f32 + clr_r.w as f32 * 0.5,
                    clr_r.y as f32 + clr_r.h as f32 * 0.5,
                    sc.dpf(11.0),
                    if hov { INK_PRIMARY } else { INK_MUTED },
                );
            });
            self.zone(clr_r, HitCmd::ClearSearch);
        }

        let imp_hov = l.import_btn.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            let r = l.import_btn;
            fill_rr_border(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), if imp_hov { ACCENT_SOFT_BG } else { BG_CARD }, ACCENT_RING);
            draw_icon(pm, IconKind::FolderPlus, r.x as f32 + r.w as f32 * 0.5, r.y as f32 + r.h as f32 * 0.5, sc.dpf(15.0), ACCENT_SOFT_FG);
        });
        self.zone(l.import_btn, HitCmd::ImportSpine);

        self.draw_catalog_filters(l.filters_bar);
        self.draw_catalog_grid(l.grid_area);
        self.draw_catalog_inspector(l.inspector);
        self.draw_catalog_context_menu();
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

        let base_cats = [
            (CatFilter::Arknights, self.tr("Arknights", "Operators", "干员"), n_ark),
            (CatFilter::Bosses, self.tr("Bosses", "Bosses", "Boss"), n_boss),
            (CatFilter::Favorites, self.tr("Yêu thích", "Favorites", "收藏"), n_fav),
            (CatFilter::Ready, self.tr("Sẵn sàng", "Ready", "已就绪"), n_ready),
        ];
        let sc = self.dpi_scale;
        let art_items = [(CatalogArtMode::Model, "Model"), (CatalogArtMode::Portrait, "Portrait")];
        let art_widths: Vec<i32> = art_items.iter().map(|(_, l)| self.measure(self.font_badge, l).0 + sc.dp(16)).collect();
        let art_track_w: i32 = art_widths.iter().sum::<i32>() + sc.dp(8);
        let art_x0 = bar.x + bar.w - art_track_w;
        let avail_w = (art_x0 - bar.x - sc.dp(8)).max(0);
        let full_lbls: Vec<String> = base_cats.iter().map(|(_, b, n)| format!("{b} ({n})")).collect();
        let full_w: i32 = full_lbls.iter().map(|s| self.measure(self.font_small, s).0 + sc.dp(16)).sum::<i32>() + sc.dp(15);
        let show_counts = full_w <= avail_w;
        let (pad, gap) = if show_counts { (sc.dp(16), sc.dp(5)) } else {
            let short_w: i32 = base_cats.iter().map(|(_, b, _)| self.measure(self.font_small, b).0 + sc.dp(14)).sum::<i32>() + sc.dp(12);
            if short_w <= avail_w { (sc.dp(14), sc.dp(4)) } else { (sc.dp(10), sc.dp(3)) }
        };

        let mut cx = bar.x;
        for (i, (cf, base, _)) in base_cats.into_iter().enumerate() {
            let lbl = if show_counts { full_lbls[i].as_str() } else { base };
            let cw = self.measure(self.font_small, lbl).0 + pad;
            if cx + cw + sc.dp(4) > art_x0 { break; }
            let r = RectI::new(cx, bar.y, cw, sc.dp(26));
            let tone = if self.cat_filter == cf { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&r, lbl, tone, None);
            self.zone(r, HitCmd::CatFilter(cf));
            cx += cw + gap;
        }

        // Right-aligned Model / Portrait segmented switch on Row 1
        let track_r = RectI::new(art_x0, bar.y, art_track_w, sc.dp(26));
        self.with_pm(|pm| fill_rr_border(pm, (track_r.x as f32, track_r.y as f32, track_r.w as f32, track_r.h as f32), sc.dpf(RAD_CTRL), BG_INSET, BORDER_SUBTLE));
        let mut ax = art_x0 + sc.dp(3);
        for ((am, lbl), aw) in art_items.into_iter().zip(art_widths) {
            let r = RectI::new(ax, track_r.y + sc.dp(2), aw, sc.dp(22));
            let active = self.cat_art_mode == am;
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), if active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (tw, th) = self.measure(self.font_badge, lbl);
            self.draw_text(self.font_badge, lbl, r.x + (r.w - tw) / 2, r.y + (r.h - th) / 2, if active { ACCENT_SOFT_FG } else { INK_SECONDARY });
            self.zone(r, HitCmd::CatArtMode(am));
            ax += aw + sc.dp(2);
        }
    }

    fn draw_filter_row2_pills(&mut self, bar: RectI) {
        let sc = self.dpi_scale;
        let ry = bar.y + sc.dp(34);
        let rh = sc.dp(26);
        let mut rx = bar.x;
        let all_lbl = self.tr("Tất cả ★", "All ★", "全部 ★");
        for (rv, lbl) in [(0, all_lbl), (6, "6★"), (5, "5★"), (4, "4★"), (3, "1-3★")] {
            let rw = self.measure(self.font_badge, lbl).0 + sc.dp(16);
            let r = RectI::new(rx, ry, rw, rh);
            let tone = if self.rarity_filter == rv { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&r, lbl, tone, None);
            self.zone(r, HitCmd::Rarity(rv));
            rx += rw + sc.dp(4);
        }

        let lang = self.lang_code();
        let p_lbl = match self.persona_filter {
            None => self.tr("Tính cách: Tất cả", "Persona: All", "性格: 全部").to_string(),
            Some(arch) => arch.display_label(lang).to_string(),
        };
        let pw = (self.measure(self.font_badge, &p_lbl).0 + sc.dp(18)).min(sc.dp(156));
        let next_persona = {
            let cur_pos = PERSONA_CYCLE.iter().position(|p| *p == self.persona_filter).unwrap_or(0);
            PERSONA_CYCLE[(cur_pos + 1) % PERSONA_CYCLE.len()]
        };
        let pr = RectI::new(rx + sc.dp(2), ry, pw, rh);
        let p_tone = if self.persona_filter.is_some() { BtnTone::SoftActive } else { BtnTone::Secondary };

        let modes = [
            (CatalogViewMode::Cards, self.tr("Thẻ", "Cards", "卡片")),
            (CatalogViewMode::Gallery, self.tr("Lưới lớn", "Grid", "大图")),
            (CatalogViewMode::Showcase, self.tr("Xem mẫu", "Show", "预览")),
        ];
        let mode_widths: Vec<i32> = modes.iter().map(|(_, l)| self.measure(self.font_badge, l).0 + sc.dp(16)).collect();
        let track_w: i32 = mode_widths.iter().sum::<i32>() + ((modes.len() as i32 - 1) * sc.dp(2)) + sc.dp(6);
        let mut right_x = bar.x + bar.w - track_w;

        if pr.x + pr.w + sc.dp(6) <= right_x {
            self.draw_pill_btn(&pr, &p_lbl, p_tone, None);
            self.zone(pr, HitCmd::PersonaFilter(next_persona));
        } else {
            right_x = right_x.max(rx + sc.dp(6));
        }

        let track_r = RectI::new(right_x, ry, bar.x + bar.w - right_x, rh);
        self.with_pm(|pm| fill_rr_border(pm, (track_r.x as f32, track_r.y as f32, track_r.w as f32, track_r.h as f32), sc.dpf(RAD_CTRL), BG_INSET, BORDER_SUBTLE));
        let mut mx = right_x + sc.dp(3);
        for ((vm, lbl), mw) in modes.into_iter().zip(mode_widths) {
            if mx + mw > bar.x + bar.w - 2 {
                break;
            }
            let r = RectI::new(mx, ry + 2, mw, rh - 4);
            let active = self.cat_view_mode == vm;
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), if active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (tw, th) = self.measure(self.font_badge, lbl);
            self.draw_text(self.font_badge, lbl, r.x + (r.w - tw) / 2, r.y + (r.h - th) / 2, if active { ACCENT_SOFT_FG } else { INK_SECONDARY });
            self.zone(r, HitCmd::CatViewMode(vm));
            mx += mw + sc.dp(2);
        }
    }

    fn draw_catalog_filters(&mut self, bar: RectI) {
        self.draw_filter_cat_pills(bar);
        self.draw_filter_row2_pills(bar);
    }

    pub(super) fn catalog_top_strip_height(&self) -> i32 {
        if self.picking_companion_slot.is_some() {
            self.dpi_scale.dp(44)
        } else if !self.settings.recent_pets.is_empty() {
            self.dpi_scale.dp(42)
        } else {
            0
        }
    }

    pub(super) fn catalog_grid_metrics(&self, area: RectI) -> (usize, i32, i32, bool) {
        let sc = self.dpi_scale;
        let is_wide = area.w >= sc.dp(720);
        match self.cat_view_mode {
            CatalogViewMode::Gallery => {
                let target_w = sc.dp(if is_wide { 194 } else { 152 });
                let cols = (area.w / target_w).clamp(2, 6) as usize;
                let card_h = sc.dp(if is_wide { 210 } else { 176 });
                let thumb = sc.dp(if is_wide { 116 } else { 88 });
                (cols, card_h, thumb, true)
            }
            CatalogViewMode::Cards | CatalogViewMode::Showcase => {
                let target_w = sc.dp(if is_wide { 280 } else { 226 });
                let cols = (area.w / target_w).clamp(1, 4) as usize;
                let card_h = sc.dp(if is_wide { 102 } else { 86 });
                let thumb = sc.dp(if is_wide { 68 } else { 54 });
                (cols, card_h, thumb, false)
            }
        }
    }

    fn draw_catalog_top_strip(&mut self, area: RectI) -> RectI {
        let strip_h = self.catalog_top_strip_height();
        if strip_h <= 0 {
            return area;
        }
        let sc = self.dpi_scale;
        if let Some(slot) = self.picking_companion_slot {
            let br = RectI::new(area.x, area.y, area.w, strip_h - sc.dp(8));
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (br.x as f32, br.y as f32, br.w as f32, br.h as f32),
                    sc.dpf(RAD_CTRL),
                    ACCENT_SOFT_BG,
                    ACCENT_RING,
                );
            });
            let txt = match self.lang_code() {
                "en" => format!("Picking Pet for Slot {} — Click a card to assign or Esc to cancel", slot + 1),
                "zh" => format!("正在为槽位 {} 选择宠物 — 点击卡片指定或按 Esc 取消", slot + 1),
                _ => format!("Đang chọn Pet cho Slot {} — Click thẻ để gán hoặc Esc để hủy", slot + 1),
            };
            let (_, th) = self.measure(self.font_small, &txt);
            self.draw_text_clipped(self.font_small, &txt, br.x + sc.dp(12), br.y + (br.h - th) / 2, ACCENT_SOFT_FG, br);
        } else if !self.settings.recent_pets.is_empty() {
            let row_h = strip_h - sc.dp(8);
            let lbl = self.tr("Gần đây", "Recent", "最近");
            let (lw, lh) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, area.x, area.y + (row_h - lh) / 2, INK_MUTED, area);
            let mut rx = area.x + lw + sc.dp(8);
            let thumb_px = sc.dp(22);
            let recent_ids: Vec<String> = self.settings.recent_pets.iter().take(6).cloned().collect();
            for pid in recent_ids {
                let Some(v) = self.catalog.as_ref().and_then(|c| c.by_id.get(&pid).cloned()) else {
                    continue;
                };
                let full_nm = if !v.is_default && !v.skin_label.is_empty() {
                    format!("{} · {}", v.name, v.skin_label)
                } else {
                    v.name.clone()
                };
                let short_nm = self.truncate(self.font_badge, &full_nm, sc.dp(110));
                let (snw, snh) = self.measure(self.font_badge, &short_nm);
                let pill_w = sc.dp(34) + snw;
                if rx + pill_w > area.x + area.w - sc.dp(4) {
                    break;
                }
                let pr = RectI::new(rx, area.y, pill_w, row_h);
                let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
                let active = self.settings.pet_id == v.id;
                self.with_pm(|pm| {
                    let bg = if active { PRTS_CYAN_SOFT } else if hov { BG_CARD_HOV } else { BG_CARD };
                    fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), bg);
                    if active {
                        stroke_rr(pm, (pr.x as f32 + 0.5, pr.y as f32 + 0.5, pr.w as f32 - 1.0, pr.h as f32 - 1.0), sc.dpf(RAD_CTRL), 1.0, PRTS_CYAN);
                    }
                });
                if let Some(thumb) = self.load_catalog_thumb(&v, thumb_px as usize) {
                    self.blit_rgba_clipped(&thumb, thumb_px as usize, thumb_px as usize, pr.x + sc.dp(5), pr.y + (pr.h - thumb_px) / 2, pr);
                }
                self.draw_text_clipped(self.font_badge, &short_nm, pr.x + sc.dp(30), pr.y + (pr.h - snh) / 2, INK_PRIMARY, pr);
                self.zone(pr, HitCmd::ApplyAsMain(v.id, v.name));
                rx += pill_w + sc.dp(6);
            }
        }
        RectI::new(area.x, area.y + strip_h, area.w, (area.h - strip_h).max(sc.dp(40)))
    }

    fn draw_catalog_grid(&mut self, area: RectI) {
        let cards_area = self.draw_catalog_top_strip(area);
        let gap = self.dpi_scale.dp(10);
        let (cols, card_h, thumb_side, is_gallery) = self.catalog_grid_metrics(cards_area);

        let total_rows = self.filtered_groups.len().div_ceil(cols) as i32;
        let bottom_pad = self.dpi_scale.dp(10);
        let max_scroll = if total_rows > 0 { (total_rows * (card_h + gap) - gap + bottom_pad - cards_area.h).max(0) } else { 0 };
        self.grid_max_scroll = max_scroll;
        self.grid_scroll = self.grid_scroll.clamp(0, max_scroll);
        let grid_w = if max_scroll > 0 { (cards_area.w - self.dpi_scale.dp(14)).max(160) } else { cards_area.w };
        let card_w = ((grid_w - gap * (cols as i32 - 1)) / cols as i32).max(120);

        let favs: HashSet<String> = self.settings.favorite_pets.iter().cloned().collect();
        let count = self.filtered_groups.len();
        for idx in 0..count {
            let cy = cards_area.y + (idx / cols) as i32 * (card_h + gap) - self.grid_scroll;
            if cy + card_h <= cards_area.y || cy >= cards_area.y + cards_area.h {
                continue;
            }
            let cx = cards_area.x + (idx % cols) as i32 * (card_w + gap);
            let card_r = RectI::new(cx, cy, card_w, card_h);
            if is_gallery {
                self.draw_catalog_gallery_card(idx, card_r, cards_area, &favs, thumb_side);
            } else {
                self.draw_catalog_card(idx, card_r, cards_area, &favs, thumb_side);
            }
        }
        self.draw_scrollbar(ScrollTarget::CatalogGrid, cards_area, self.grid_scroll, max_scroll, cards_area.h);
    }

    fn draw_card_frame(
        &mut self,
        idx: usize,
        card_r: RectI,
        clip: RectI,
        sel: bool,
        hov: bool,
    ) -> Option<(i32, i32)> {
        let bg = if sel { BG_CARD_SEL } else if hov { BG_CARD_HOV } else { BG_CARD };
        let fully_inside = card_r.y >= clip.y && card_r.y + card_r.h <= clip.y + clip.h;
        let draw_y = card_r.y.max(clip.y);
        let draw_h = (card_r.y + card_r.h).min(clip.y + clip.h) - draw_y;
        if draw_h <= 2 {
            return None;
        }
        let kb_focus = self.keyboard_card_focus && sel;
        let flashing = self.flash_card_until.is_some_and(|(fidx, until)| fidx == idx && Instant::now() < until);
        let scale = self.dpi_scale;
        self.with_pm(|pm| {
            let rf = (card_r.x as f32, draw_y as f32, card_r.w as f32, draw_h as f32);
            let full_rf = (card_r.x as f32 + 0.5, card_r.y as f32 + 0.5, card_r.w as f32 - 1.0, card_r.h as f32 - 1.0);
            let rc = scale.dpf(RAD_CARD);
            fill_rr(pm, rf, rc, bg);
            if flashing && fully_inside {
                stroke_rr(pm, full_rf, rc, 2.0, WARN_FG);
            } else if kb_focus && fully_inside {
                stroke_focus_ring(pm, full_rf, rc, scale);
            } else if sel && fully_inside {
                stroke_rr(pm, full_rf, rc, 1.5, ACCENT_PRTS);
            } else if hov && fully_inside {
                stroke_rr(pm, full_rf, rc, 1.0, BORDER_CONTROL);
            } else if fully_inside {
                stroke_rr(pm, full_rf, rc, 1.0, BORDER_SUBTLE);
            }
        });
        Some((draw_y, draw_h))
    }

    fn draw_card_star_badge(&mut self, star_r: RectI, clip: RectI, is_fav: bool, first_id: &str) {
        if star_r.y < clip.y || star_r.y + star_r.h > clip.y + clip.h {
            return;
        }
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            draw_icon(
                pm,
                IconKind::Star(is_fav),
                star_r.x as f32 + star_r.w as f32 * 0.5,
                star_r.y as f32 + star_r.h as f32 * 0.5,
                sc.dpf(13.5),
                if is_fav { WARN_FG } else { INK_MUTED },
            )
        });
        self.zone(star_r, HitCmd::ToggleFav(first_id.to_string()));
    }

    fn draw_card_thumb_placeholder(&mut self, thumb_x: i32, thumb_y: i32, thumb_side: i32, clip: RectI) {
        let ty = thumb_y.max(clip.y);
        let th = ((thumb_y + thumb_side).min(clip.y + clip.h) - ty).max(0);
        let rad = self.dpi_scale.dpf(RAD_CTRL);
        if th > 2 {
            self.with_pm(|pm| fill_rr(pm, (thumb_x as f32, ty as f32, thumb_side as f32, th as f32), rad, BG_INSET));
        }
    }

    fn draw_catalog_card(&mut self, idx: usize, card_r: RectI, clip: RectI, favs: &HashSet<String>, thumb_side: i32) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let rcol = rarity_accent_color(&g.series, g.rarity);
        let Some((draw_y, draw_h)) = self.draw_card_frame(idx, card_r, clip, sel, hov) else {
            return;
        };
        let sc = self.dpi_scale;
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);
        let thumb_x = cx + sc.dp(12);
        let thumb_y = cy + (card_h - thumb_side) / 2;

        if let Some(v0) = g.variants.first() {
            if let Some(thumb) = self.load_catalog_thumb(v0, thumb_side as usize) {
                self.blit_rgba_clipped(&thumb, thumb_side as usize, thumb_side as usize, thumb_x, thumb_y, clip);
            } else {
                self.draw_card_thumb_placeholder(thumb_x, thumb_y, thumb_side, clip);
            }
            let is_fav = g.variants.iter().any(|v| favs.contains(&v.id));
            self.draw_card_star_badge(RectI::new(cx + card_w - sc.dp(30), cy + sc.dp(10), sc.dp(22), sc.dp(22)), clip, is_fav, &v0.id);
        }

        let text_x = thumb_x + thumb_side + sc.dp(12);
        let name_w = (cx + card_w - sc.dp(34) - text_x).max(40);
        let name_font = if self.measure(self.font_h2, &g.name).0 > name_w { self.font_small } else { self.font_h2 };
        let text_y = cy + (card_h - sc.dp(42)) / 2;
        let nm = self.truncate(name_font, &g.name, name_w);
        self.draw_text_clipped(name_font, &nm, text_x, text_y, INK_PRIMARY, clip);
        let star_str = format_rarity_badge(&g.series, g.rarity);
        let (sw, _) = self.measure(self.font_small, &star_str);
        self.draw_text_clipped(self.font_small, &star_str, text_x, text_y + sc.dp(24), rcol, clip);
        let meta = if g.any_baked {
            let unit = self.tr("skin", "skins", "套皮肤");
            format!("· {} {unit}", g.variants.len())
        } else {
            let unbaked = self.tr("Chưa tải", "Not baked", "未加载");
            format!("· {unbaked}")
        };
        let meta_col = if g.any_baked { INK_SECONDARY } else { INK_MUTED };
        self.draw_text_clipped(self.font_small, &meta, text_x + sw + sc.dp(5), text_y + sc.dp(24), meta_col, clip);
        if draw_y + draw_h >= cy + card_h - sc.dp(4) {
            self.with_pm(|pm| {
                fill_rr(
                    pm,
                    (cx as f32 + 1.0, (cy + card_h - sc.dp(3)) as f32, (card_w - 2).max(20) as f32, sc.dpf(3.0)),
                    0.0,
                    rcol,
                );
            });
        }
        let click_cmd = match (self.picking_companion_slot, g.variants.first()) {
            (Some(slot), Some(v0)) => HitCmd::AssignCompanionSlot(slot, v0.id.clone()),
            _ => HitCmd::SelectGroup(idx),
        };
        self.zone(RectI::new(cx, draw_y, card_w, draw_h), click_cmd);
    }

    fn draw_catalog_gallery_card(&mut self, idx: usize, card_r: RectI, clip: RectI, favs: &HashSet<String>, thumb_side: i32) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let rcol = rarity_accent_color(&g.series, g.rarity);
        let Some((draw_y, draw_h)) = self.draw_card_frame(idx, card_r, clip, sel, hov) else {
            return;
        };
        let sc = self.dpi_scale;
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);
        let stage_h = (card_h - sc.dp(62)).max(sc.dp(82));
        let stage_r = RectI::new(cx + sc.dp(10), cy + sc.dp(8), card_w - sc.dp(20), stage_h);
        let sty = stage_r.y.max(clip.y);
        let sth = ((stage_r.y + stage_r.h).min(clip.y + clip.h) - sty).max(0);
        if sth > 2 {
            self.with_pm(|pm| {
                fill_rr(pm, (stage_r.x as f32, sty as f32, stage_r.w as f32, sth as f32), sc.dpf(RAD_CTRL), BG_INSET);
                if sth > 18 {
                    fill_dot_matrix(pm, (stage_r.x as f32, sty as f32, stage_r.w as f32, sth as f32), 14.0, 1.0, PRTS_DOT_MATRIX);
                }
            });
        }

        if let Some(v0) = g.variants.first() {
            let thumb_x = stage_r.x + (stage_r.w - thumb_side) / 2;
            let thumb_y = stage_r.y + (stage_r.h - thumb_side) / 2;
            if let Some(thumb) = self.load_catalog_thumb(v0, thumb_side as usize) {
                self.blit_rgba_clipped(&thumb, thumb_side as usize, thumb_side as usize, thumb_x, thumb_y, clip);
            }
            let is_fav = g.variants.iter().any(|v| favs.contains(&v.id));
            self.draw_card_star_badge(RectI::new(cx + card_w - sc.dp(28), cy + sc.dp(10), sc.dp(22), sc.dp(22)), clip, is_fav, &v0.id);
        }

        let nm_w = card_w - sc.dp(20);
        let nm_font = if self.measure(self.font_h2, &g.name).0 > nm_w { self.font_small } else { self.font_h2 };
        let nm = self.truncate(nm_font, &g.name, nm_w);
        let (nw, _) = self.measure(nm_font, &nm);
        self.draw_text_clipped(nm_font, &nm, cx + (card_w - nw) / 2, cy + stage_h + sc.dp(14), INK_PRIMARY, clip);

        let star_str = format_rarity_badge(&g.series, g.rarity);
        let meta_tail = if g.any_baked {
            let unit = self.tr("skin", "skins", "套皮肤");
            format!(" · {} {unit}", g.variants.len())
        } else {
            let unbaked = self.tr("Chưa tải", "Not baked", "未加载");
            format!(" · {unbaked}")
        };
        let (sw, _) = self.measure(self.font_small, &star_str);
        let (mw, _) = self.measure(self.font_small, &meta_tail);
        let start_x = cx + (card_w - sw - mw) / 2;
        self.draw_text_clipped(self.font_small, &star_str, start_x, cy + stage_h + sc.dp(34), rcol, clip);
        self.draw_text_clipped(
            self.font_small,
            &meta_tail,
            start_x + sw,
            cy + stage_h + sc.dp(34),
            if g.any_baked { INK_SECONDARY } else { INK_MUTED },
            clip,
        );
        if draw_y + draw_h >= cy + card_h - sc.dp(4) {
            self.with_pm(|pm| {
                fill_rr(
                    pm,
                    (cx as f32 + 1.0, (cy + card_h - sc.dp(3)) as f32, (card_w - 2).max(20) as f32, sc.dpf(3.0)),
                    0.0,
                    rcol,
                );
            });
        }

        let click_cmd = match (self.picking_companion_slot, g.variants.first()) {
            (Some(slot), Some(v0)) => HitCmd::AssignCompanionSlot(slot, v0.id.clone()),
            _ => HitCmd::SelectGroup(idx),
        };
        self.zone(RectI::new(cx, draw_y, card_w, draw_h), click_cmd);
    }


    fn draw_catalog_context_menu(&mut self) {
        let Some((mx, my, vid, gidx)) = self.ctx_menu.clone() else {
            return;
        };
        let Some(g) = self.filtered_groups.get(gidx).cloned() else {
            return;
        };
        let pet_name = g
            .variants
            .iter()
            .find(|v| v.id == vid)
            .map(|v| v.name.clone())
            .unwrap_or_else(|| g.name.clone());
        let is_fav = self.settings.favorite_pets.iter().any(|id| id == &vid);

        let menu_w = self.dpi_scale.dp(192);
        let row_h = self.dpi_scale.dp(32);
        let pad = self.dpi_scale.dp(6);
        let menu_h = row_h * 3 + pad * 2;
        let x = mx.clamp(self.dpi_scale.dp(8), (self.win_w - menu_w - self.dpi_scale.dp(8)).max(self.dpi_scale.dp(8)));
        let y = my.clamp(self.dpi_scale.dp(8), (self.win_h - menu_h - self.dpi_scale.dp(8)).max(self.dpi_scale.dp(8)));
        let sc = self.dpi_scale;

        self.with_pm(|pm| {
            fill_rr_shadow(pm, (x as f32, y as f32, menu_w as f32, menu_h as f32), sc.dpf(RAD_CARD), 110);
            fill_rr_border(pm, (x as f32, y as f32, menu_w as f32, menu_h as f32), sc.dpf(RAD_CARD), BG_CARD, FOCUS_RING);
        });

        let items = [
            (
                self.tr("Đặt làm Pet chính", "Set as Main Pet", "设为主宠"),
                HitCmd::ApplyAsMain(vid.clone(), pet_name),
            ),
            (
                self.tr("Thả vào Pet phụ", "Add as Companion", "添加为副宠"),
                HitCmd::AddAsCompanion(vid.clone()),
            ),
            (
                if is_fav {
                    self.tr("Bỏ Yêu thích", "Remove Favorite", "取消收藏")
                } else {
                    self.tr("Lưu Yêu thích", "Save Favorite", "收藏")
                },
                HitCmd::ToggleFav(vid),
            ),
        ];

        for (i, (lbl, cmd)) in items.into_iter().enumerate() {
            let rr = RectI::new(x + pad, y + pad + i as i32 * row_h, menu_w - pad * 2, row_h);
            let hov = rr.contains(self.hover_pt.0, self.hover_pt.1);
            if hov {
                self.with_pm(|pm| {
                    fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), BG_CARD_HOV);
                });
            }
            let (_, lh) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(
                self.font_small,
                lbl,
                rr.x + sc.dp(10),
                rr.y + (rr.h - lh) / 2,
                if hov { INK_PRIMARY } else { INK_SECONDARY },
                rr,
            );
            self.zone(rr, cmd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_boss_rarity_badge_drops_number_and_uses_red_accent() {
        assert_eq!(format_rarity_badge("ark-boss", 4), "★");
        assert_eq!(rarity_accent_color("ark-boss", 4), RARITY_BOSS);
        assert_eq!(format_rarity_badge("ark-op", 6), "6★");
        assert_eq!(rarity_accent_color("ark-op", 6), RARITY_6);
    }
}
