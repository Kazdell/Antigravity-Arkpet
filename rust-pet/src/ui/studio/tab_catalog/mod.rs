use std::time::Instant;

use crate::engine::catalog::CatalogGroup;
use crate::platform::gfx::{fill_rr, fill_rr_border, fill_rr_shadow, stroke_rr, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{DpiScale, ThemePalette, RAD_CARD, RAD_CTRL};

mod filters;
mod inspector;
pub(in crate::ui::studio) use inspector::cycle_outfit_index;

use super::{HitCmd, ScrollTarget, StudioWindow};

fn is_boss_series(series: &str) -> bool {
    series.eq_ignore_ascii_case("ark-boss") || series.to_ascii_lowercase().contains("boss")
}

fn format_rarity_badge(series: &str, rarity: i32) -> &'static str {
    if is_boss_series(series) {
        "★"
    } else {
        match rarity {
            6 => "6★",
            5 => "5★",
            4 => "4★",
            3 => "3★",
            2 => "2★",
            1 => "1★",
            _ => "★",
        }
    }
}

fn rarity_accent_color(p: &ThemePalette, series: &str, rarity: i32) -> [u8; 4] {
    if is_boss_series(series) {
        p.rarity_boss
    } else if rarity >= 6 {
        p.rarity_6
    } else if rarity == 5 {
        p.rarity_5
    } else if rarity == 4 {
        p.rarity_4
    } else {
        p.rarity_low
    }
}

fn grid_card_width(area_w: i32, cols: usize, gap: i32, has_scroll: bool, sc: DpiScale) -> (i32, i32) {
    let cols_i = cols.max(1) as i32;
    let scroll_pad = if has_scroll { sc.dp(14) } else { 0 };
    let grid_w = (area_w - scroll_pad).max(cols_i);
    let avail = (grid_w - gap * (cols_i - 1)).max(cols_i);
    (grid_w, (avail / cols_i).max(1))
}

impl StudioWindow {
    pub(super) fn draw_tab_catalog(&mut self, _content: RectI) {
        let l = self.layouts().catalog;
        self.draw_catalog_search_and_import(l.search_box, l.import_btn);
        self.draw_catalog_filters(l.filters_bar);
        self.draw_catalog_grid(l.grid_area);
        self.draw_catalog_inspector(l.inspector);

    }

    fn group_status_pill(&self, g: &CatalogGroup) -> Option<(&'static str, bool)> {
        if g.variants.iter().any(|v| v.id == self.settings.pet_id) {
            return Some((self.tr("Chính", "Main", "主宠"), true));
        }
        if g.variants
            .iter()
            .any(|v| self.settings.companion_pets.iter().any(|cid| cid == &v.id))
        {
            return Some((self.tr("Đội", "Squad", "小队"), false));
        }
        None
    }

    fn group_faction_label(&self, g: &CatalogGroup) -> &'static str {
        if g.is_custom {
            self.tr("Tùy chỉnh", "Custom", "自定义")
        } else if is_boss_series(&g.series) {
            "Boss"
        } else {
            "Operator"
        }
    }

    fn draw_catalog_top_strip(&mut self, area: RectI) -> RectI {
        let strip_h = self.catalog_top_strip_height();
        if strip_h <= 0 {
            return area;
        }
        let sc = self.dpi_scale;
        let p = self.palette();
        if let Some(slot) = self.picking_companion_slot {
            let br = RectI::new(area.x, area.y, area.w, strip_h - sc.dp(8));
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (br.x as f32, br.y as f32, br.w as f32, br.h as f32),
                    sc.dpf(RAD_CTRL),
                    p.accent_soft_bg,
                    p.accent_ring,
                );
            });
            let txt = match self.lang_code() {
                "en" => format!("Picking Pet for Slot {} — Click a card to assign or Esc to cancel", slot + 1),
                "zh" => format!("正在为槽位 {} 选择宠物 — 点击卡片指定或按 Esc 取消", slot + 1),
                _ => format!("Đang chọn Pet cho Slot {} — Click thẻ để gán hoặc Esc để hủy", slot + 1),
            };
            let (_, th) = self.measure(self.font_small, &txt);
            self.draw_text_clipped(
                self.font_small,
                &txt,
                br.x + sc.dp(12),
                br.y + (br.h - th) / 2,
                p.accent_soft_fg,
                br,
            );
        } else if !self.settings.recent_pets.is_empty() {
            let row_h = strip_h - sc.dp(8);
            let lbl = self.tr("Gần đây", "Recent", "最近");
            let (lw, lh) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, area.x, area.y + (row_h - lh) / 2, p.ink_muted, area);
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
                    let bg = if active { p.accent_soft_bg } else if hov { p.bg_surface1 } else { p.bg_mantle };
                    let brd = if active { p.accent } else { p.border_subtle };
                    fill_rr_border(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), bg, brd);
                });
                if let Some(thumb) = self.load_catalog_thumb(&v, thumb_px as usize) {
                    self.blit_rgba_clipped(&thumb, thumb_px as usize, thumb_px as usize, pr.x + sc.dp(5), pr.y + (pr.h - thumb_px) / 2, pr);
                }
                self.draw_text_clipped(self.font_badge, &short_nm, pr.x + sc.dp(30), pr.y + (pr.h - snh) / 2, p.ink_primary, pr);
                self.zone(pr, HitCmd::ApplyAsMain(v.id.clone(), v.name.clone()));
                rx += pill_w + sc.dp(6);
            }
        }
        RectI::new(area.x, area.y + strip_h, area.w, (area.h - strip_h).max(sc.dp(40)))
    }

    fn draw_catalog_grid(&mut self, area: RectI) {
        let cards_area = self.draw_catalog_top_strip(area);
        let sc = self.dpi_scale;
        let gap = sc.dp(10);
        let (cols, card_h, thumb_side, is_gallery) = self.catalog_grid_metrics(cards_area);

        let total_rows = self.filtered_groups.len().div_ceil(cols) as i32;
        let bottom_pad = sc.dp(10);
        let max_scroll = if total_rows > 0 {
            (total_rows * (card_h + gap) - gap + bottom_pad - cards_area.h).max(0)
        } else {
            0
        };
        self.grid_max_scroll = max_scroll;
        self.grid_scroll = self.grid_scroll.clamp(0, max_scroll);
        let (_, card_w) = grid_card_width(cards_area.w, cols, gap, max_scroll > 0, sc);

        let p = self.palette();
        let stride = (card_h + gap).max(1);
        let first_row = (self.grid_scroll / stride).max(0) as usize;
        let last_row = ((self.grid_scroll + cards_area.h + stride - 1) / stride).max(0) as usize;
        let start_idx = (first_row * cols).min(self.filtered_groups.len());
        let end_idx = (last_row * cols).min(self.filtered_groups.len());
        for idx in start_idx..end_idx {
            let cy = cards_area.y + (idx / cols) as i32 * stride - self.grid_scroll;
            if cy + card_h <= cards_area.y || cy >= cards_area.y + cards_area.h {
                continue;
            }
            let cx = cards_area.x + (idx % cols) as i32 * (card_w + gap);
            let card_r = RectI::new(cx, cy, card_w, card_h);
            if is_gallery {
                self.draw_catalog_gallery_card(idx, card_r, cards_area, p, thumb_side);
            } else {
                self.draw_catalog_card(idx, card_r, cards_area, p, thumb_side);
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
        let p = self.palette();
        let bg = if sel { p.bg_surface0 } else if hov { p.bg_surface1 } else { p.bg_mantle };
        let fully_inside = card_r.y >= clip.y && card_r.y + card_r.h <= clip.y + clip.h;
        let draw_y = card_r.y.max(clip.y);
        let draw_h = (card_r.y + card_r.h).min(clip.y + clip.h) - draw_y;
        if draw_h <= 2 {
            return None;
        }
        let kb_focus = self.keyboard_card_focus && sel;
        let flashing = self.flash_card_until.is_some_and(|(fidx, until)| fidx == idx && Instant::now() < until);
        let sc = self.dpi_scale;
        self.with_pm(|pm| {
            let rf = (card_r.x as f32, draw_y as f32, card_r.w as f32, draw_h as f32);
            let full_rf = (card_r.x as f32 + 0.5, card_r.y as f32 + 0.5, card_r.w as f32 - 1.0, card_r.h as f32 - 1.0);
            let rc = sc.dpf(RAD_CARD);
            fill_rr(pm, rf, rc, bg);
            if !fully_inside {
                return;
            }
            let (bw, col) = if flashing {
                (2.0, p.status_warn)
            } else if kb_focus {
                (2.0, p.focus_ring)
            } else if sel {
                (1.5, p.accent)
            } else if hov {
                (1.0, p.border_control)
            } else {
                (1.0, p.border_subtle)
            };
            stroke_rr(pm, full_rf, rc, bw, col);
        });
        Some((draw_y, draw_h))
    }

    fn draw_card_star_badge(&mut self, star_r: RectI, clip: RectI, is_fav: bool, first_id: &str) {
        if star_r.y < clip.y || star_r.y + star_r.h > clip.y + clip.h {
            return;
        }
        let sc = self.dpi_scale;
        let p = self.palette();
        self.with_pm(|pm| {
            draw_icon(
                pm,
                IconKind::Star(is_fav),
                star_r.x as f32 + star_r.w as f32 * 0.5,
                star_r.y as f32 + star_r.h as f32 * 0.5,
                sc.dpf(13.0),
                if is_fav { p.status_warn } else { p.ink_muted },
            );
        });
        self.zone(star_r, HitCmd::ToggleFav(first_id.to_string()));
    }

    fn draw_status_pill(&mut self, x: i32, y: i32, label: &str, is_main: bool, clip: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let (tw, th) = self.measure(self.font_badge, label);
        let pr = RectI::new(x, y, tw + sc.dp(10), sc.dp(18));
        if pr.y < clip.y || pr.y + pr.h > clip.y + clip.h {
            return;
        }
        let (bg, brd, fg) = if is_main {
            (p.accent_soft_bg, p.accent_ring, p.accent_soft_fg)
        } else {
            (p.ok_soft_bg, p.border_subtle, p.status_ok)
        };
        self.with_pm(|pm| {
            fill_rr_border(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), bg, brd);
        });
        self.draw_text_clipped(self.font_badge, label, pr.x + sc.dp(5), pr.y + (pr.h - th) / 2, fg, clip);
    }

    fn draw_card_thumb_placeholder(&mut self, x: i32, y: i32, side: i32, clip: RectI) {
        let ty = y.max(clip.y);
        let th = ((y + side).min(clip.y + clip.h) - ty).max(0);
        if th > 2 {
            let rad = self.dpi_scale.dpf(RAD_CTRL);
            let bg = self.palette().bg_base;
            self.with_pm(|pm| fill_rr(pm, (x as f32, ty as f32, side as f32, th as f32), rad, bg));
        }
    }

    fn card_click_cmd(&self, idx: usize, g: &CatalogGroup) -> HitCmd {
        match (self.picking_companion_slot, g.variants.first()) {
            (Some(slot), Some(v0)) => HitCmd::AssignCompanionSlot(slot, v0.id.clone()),
            _ => HitCmd::SelectGroup(idx),
        }
    }

    fn is_group_fav(&self, g: &CatalogGroup) -> bool {
        !self.settings.favorite_pets.is_empty()
            && g.variants.iter().any(|v| self.settings.favorite_pets.iter().any(|f| f == &v.id))
    }

    fn draw_catalog_card(&mut self, idx: usize, card_r: RectI, clip: RectI, p: ThemePalette, thumb_side: i32) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let Some((draw_y, draw_h)) = self.draw_card_frame(idx, card_r, clip, sel, hov) else {
            return;
        };
        let sc = self.dpi_scale;
        let rcol = rarity_accent_color(&p, &g.series, g.rarity);
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);
        let thumb_x = cx + sc.dp(10);
        let thumb_y = cy + (card_h - thumb_side) / 2;

        if let Some(v0) = g.variants.first() {
            if thumb_y + thumb_side > clip.y && thumb_y < clip.y + clip.h {
                if let Some(thumb) = self.load_catalog_thumb(v0, thumb_side as usize) {
                    self.blit_rgba_clipped(&thumb, thumb_side as usize, thumb_side as usize, thumb_x, thumb_y, clip);
                } else {
                    self.draw_card_thumb_placeholder(thumb_x, thumb_y, thumb_side, clip);
                }
            }
            let is_fav = self.is_group_fav(&g);
            self.draw_card_star_badge(RectI::new(cx + card_w - sc.dp(28), cy + sc.dp(8), sc.dp(22), sc.dp(22)), clip, is_fav, &v0.id);
        }

        let text_x = thumb_x + thumb_side + sc.dp(10);
        let text_w = (cx + card_w - sc.dp(30) - text_x).max(40);
        let text_y = cy + (card_h - sc.dp(44)) / 2;
        let line_h = sc.dp(20);
        if text_y + line_h > clip.y && text_y < clip.y + clip.h {
            let (w_h2, _) = self.measure(self.font_h2, &g.name);
            if w_h2 <= text_w {
                self.draw_text_clipped(self.font_h2, &g.name, text_x, text_y, p.ink_primary, clip);
            } else {
                let nm = self.truncate(self.font_small, &g.name, text_w);
                self.draw_text_clipped(self.font_small, &nm, text_x, text_y, p.ink_primary, clip);
            }
        }

        let meta_y = text_y + sc.dp(22);
        if meta_y + line_h > clip.y && meta_y < clip.y + clip.h {
            let star_str = format_rarity_badge(&g.series, g.rarity);
            let (sw, _) = self.measure(self.font_badge, star_str);
            self.draw_text_clipped(self.font_badge, star_str, text_x, meta_y, rcol, clip);
            let faction = self.group_faction_label(&g);
            let meta = if g.any_baked {
                format!("· {faction} · {} {}", g.variants.len(), self.tr("skin", "skins", "套"))
            } else {
                format!("· {faction} · {}", self.tr("Chưa tải", "Unbaked", "未加载"))
            };
            let meta_col = if g.any_baked { p.ink_secondary } else { p.ink_muted };
            self.draw_text_clipped(self.font_badge, &meta, text_x + sw + sc.dp(4), meta_y, meta_col, clip);
        }

        if let Some((lbl, is_main)) = self.group_status_pill(&g) {
            let py = cy + sc.dp(9);
            if py >= clip.y && py + sc.dp(18) <= clip.y + clip.h {
                let (pw, _) = self.measure(self.font_badge, lbl);
                self.draw_status_pill(cx + card_w - pw - sc.dp(40), py, lbl, is_main, clip);
            }
        }
        self.zone(RectI::new(cx, draw_y, card_w, draw_h), self.card_click_cmd(idx, &g));
    }

    fn draw_catalog_gallery_card(&mut self, idx: usize, card_r: RectI, clip: RectI, p: ThemePalette, thumb_side: i32) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let Some((draw_y, draw_h)) = self.draw_card_frame(idx, card_r, clip, sel, hov) else {
            return;
        };
        let sc = self.dpi_scale;
        let rcol = rarity_accent_color(&p, &g.series, g.rarity);
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);
        let stage_h = (card_h - sc.dp(60)).max(sc.dp(76));
        let stage_r = RectI::new(cx + sc.dp(8), cy + sc.dp(8), card_w - sc.dp(16), stage_h);
        let sty = stage_r.y.max(clip.y);
        let sth = ((stage_r.y + stage_r.h).min(clip.y + clip.h) - sty).max(0);
        if sth > 2 {
            self.with_pm(|pm| {
                fill_rr(pm, (stage_r.x as f32, sty as f32, stage_r.w as f32, sth as f32), sc.dpf(RAD_CTRL), p.bg_base);
            });
        }

        if let Some(v0) = g.variants.first() {
            if sth > 2 {
                let side = thumb_side.min((stage_r.w - sc.dp(8)).max(32)).min((stage_r.h - sc.dp(8)).max(32));
                let thumb_x = stage_r.x + (stage_r.w - side) / 2;
                let thumb_y = stage_r.y + (stage_r.h - side) / 2;
                if let Some(thumb) = self.load_catalog_thumb(v0, side as usize) {
                    self.blit_rgba_clipped(&thumb, side as usize, side as usize, thumb_x, thumb_y, clip);
                } else {
                    self.draw_card_thumb_placeholder(thumb_x, thumb_y, side, clip);
                }
            }
            let is_fav = self.is_group_fav(&g);
            self.draw_card_star_badge(RectI::new(cx + card_w - sc.dp(28), cy + sc.dp(10), sc.dp(22), sc.dp(22)), clip, is_fav, &v0.id);
        }

        if let Some((lbl, is_main)) = self.group_status_pill(&g) {
            self.draw_status_pill(stage_r.x + sc.dp(6), stage_r.y + sc.dp(6), lbl, is_main, clip);
        }

        let line_h = sc.dp(20);
        let nm_y = cy + stage_h + sc.dp(13);
        if nm_y + line_h > clip.y && nm_y < clip.y + clip.h {
            let nm_w = card_w - sc.dp(16);
            let (w_h2, _) = self.measure(self.font_h2, &g.name);
            if w_h2 <= nm_w {
                self.draw_text_clipped(self.font_h2, &g.name, cx + (card_w - w_h2) / 2, nm_y, p.ink_primary, clip);
            } else {
                let nm = self.truncate(self.font_small, &g.name, nm_w);
                let (nw, _) = self.measure(self.font_small, &nm);
                self.draw_text_clipped(self.font_small, &nm, cx + (card_w - nw) / 2, nm_y, p.ink_primary, clip);
            }
        }

        let meta_y = cy + stage_h + sc.dp(34);
        if meta_y + line_h > clip.y && meta_y < clip.y + clip.h {
            let star_str = format_rarity_badge(&g.series, g.rarity);
            let faction = self.group_faction_label(&g);
            let tail = if g.any_baked {
                format!(" · {faction} · {}", g.variants.len())
            } else {
                format!(" · {}", self.tr("Chưa tải", "Unbaked", "未加载"))
            };
            let (sw, _) = self.measure(self.font_badge, star_str);
            let (mw, _) = self.measure(self.font_badge, &tail);
            let start_x = cx + ((card_w - sw - mw) / 2).max(sc.dp(6));
            self.draw_text_clipped(self.font_badge, star_str, start_x, meta_y, rcol, clip);
            self.draw_text_clipped(
                self.font_badge,
                &tail,
                start_x + sw,
                meta_y,
                if g.any_baked { p.ink_secondary } else { p.ink_muted },
                clip,
            );
        }
        self.zone(RectI::new(cx, draw_y, card_w, draw_h), self.card_click_cmd(idx, &g));
    }

    pub(in crate::ui::studio) fn draw_catalog_context_menu(&mut self, anchor: RectI, vid_str: &str, gidx: usize) {
        let vid = vid_str.to_string();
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

        let sc = self.dpi_scale;
        let p = self.palette();
        let menu_w = sc.dp(192);
        let row_h = sc.dp(32);
        let pad = sc.dp(6);
        let menu_h = row_h * 3 + pad * 2;
        let pop = Self::clamp_popover(anchor, menu_w, menu_h, RectI::new(0, 0, self.win_w, self.win_h), sc.dp(8));
        let (x, y) = (pop.x, pop.y);
        self.overlay.last_overlay_rect = Some(pop);

        self.with_pm(|pm| {
            fill_rr_shadow(pm, (x as f32, y as f32, menu_w as f32, menu_h as f32), sc.dpf(RAD_CARD), 110);
            fill_rr_border(pm, (x as f32, y as f32, menu_w as f32, menu_h as f32), sc.dpf(RAD_CARD), p.bg_mantle, p.border_control);
        });
        self.zone(pop, HitCmd::Noop);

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
                    fill_rr(pm, (rr.x as f32, rr.y as f32, rr.w as f32, rr.h as f32), sc.dpf(RAD_CTRL), p.bg_surface1);
                });
            }
            let (_, lh) = self.measure(self.font_small, lbl);
            self.draw_text_clipped(
                self.font_small,
                lbl,
                rr.x + sc.dp(10),
                rr.y + (rr.h - lh) / 2,
                if hov { p.ink_primary } else { p.ink_secondary },
                rr,
            );
            self.zone(rr, cmd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::{CatppuccinFlavor, UiAccent};
    use crate::ui::studio::layout::{compute_catalog, compute_shell};

    #[test]
    fn test_boss_rarity_badge_drops_number_and_uses_boss_accent() {
        let p = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve);
        assert_eq!(format_rarity_badge("ark-boss", 4), "★");
        assert_eq!(rarity_accent_color(&p, "ark-boss", 4), p.rarity_boss);
        assert_eq!(format_rarity_badge("ark-op", 6), "6★");
        assert_eq!(rarity_accent_color(&p, "ark-op", 6), p.rarity_6);
    }

    #[test]
    fn test_catalog_grid_metrics_960_1220_1440_no_overflow() {
        let sc = DpiScale::DEFAULT;
        let gap = sc.dp(10);
        for (win_w, win_h, collapsed, want_cols) in [
            (960, 620, true, 3_usize),
            (1220, 760, false, 4_usize),
            (1440, 900, false, 4_usize),
        ] {
            let shell = compute_shell(win_w, win_h, collapsed, sc);
            let cat = compute_catalog(shell.content, win_w, sc);
            let area = cat.grid_area;
            if win_w == 1220 {
                assert!(area.w >= sc.dp(620), "1220x760 grid_area.w={}", area.w);
            }
            let is_wide = area.w >= sc.dp(720);
            let target_w = sc.dp(if is_wide { 194 } else { 152 });
            let cols = (area.w / target_w).clamp(2, 6) as usize;
            assert_eq!(cols, want_cols, "win={win_w}x{win_h} area_w={}", area.w);
            for has_scroll in [false, true] {
                let (grid_w, card_w) = grid_card_width(area.w, cols, gap, has_scroll, sc);
                let total_w = cols as i32 * card_w + (cols as i32 - 1) * gap;
                assert!(
                    total_w <= grid_w && grid_w <= area.w,
                    "overflow at {win_w}x{win_h} scroll={has_scroll}: total={total_w} grid_w={grid_w} area_w={}",
                    area.w
                );
            }
        }
    }
}
