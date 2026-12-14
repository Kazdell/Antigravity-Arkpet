use std::collections::HashSet;
use std::time::Instant;

use crate::platform::gfx::{
    fill_ambient_glow, fill_rr, fill_rr_border, stroke_rr, stroke_top_rim, RectI,
};

use super::icons::{draw_icon, IconKind};
use super::layout::compute_catalog;
use super::theme::*;
use super::widgets::BtnTone;
use super::{CatFilter, HitCmd, StudioWindow};

impl StudioWindow {
    pub(super) fn draw_tab_catalog(&mut self, content: RectI) {
        let l = compute_catalog(content);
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
            self.draw_text_clipped(
                self.font_small,
                "Tìm Operator, Boss, skin Arknights...",
                sb.x + 36,
                sb.y + 10,
                INK_MUTED,
                sb,
            );
        }
        self.zone(sb, HitCmd::FocusEdit(0));

        self.draw_pill_btn(
            &l.import_btn,
            "Import Spine",
            BtnTone::AccentOutline,
            Some(IconKind::FolderPlus),
        );
        self.zone(l.import_btn, HitCmd::ImportSpine);

        self.draw_catalog_filters(l.filters_bar);
        self.draw_catalog_grid(l.grid_area);
        self.draw_catalog_inspector(l.inspector);
    }

    fn draw_catalog_filters(&mut self, bar: RectI) {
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
                (
                    c.operator_groups.len(),
                    c.boss_groups.len(),
                    all_r,
                )
            })
            .unwrap_or((0, 0, 0));
        let n_fav = self
            .catalog
            .as_ref()
            .map(|c| self.settings.favorite_pets.iter().filter(|id| c.by_id.contains_key(*id)).count())
            .unwrap_or(0);

        let cats = [
            (CatFilter::Arknights, format!("Arknights ({n_ark})")),
            (CatFilter::Bosses, format!("Bosses ({n_boss})")),
            (CatFilter::Favorites, format!("Yêu thích ({n_fav})")),
            (CatFilter::Ready, format!("Sẵn sàng ({n_ready})")),
        ];
        let mut cx = bar.x;
        for (cf, lbl) in cats {
            let cw = self.measure(self.font_small, &lbl).0 + 20;
            if cx + cw > bar.x + bar.w {
                break;
            }
            let r = RectI::new(cx, bar.y, cw, 28);
            self.draw_pill_btn(
                &r,
                &lbl,
                if self.cat_filter == cf {
                    BtnTone::SoftActive
                } else {
                    BtnTone::Secondary
                },
                None,
            );
            self.zone(r, HitCmd::CatFilter(cf));
            cx += cw + 6;
        }

        let mut rx = bar.x;
        let ry = bar.y + 34;
        for (rv, lbl) in [(0, "Tất cả ★"), (6, "6★"), (5, "5★"), (4, "4★"), (3, "1-3★")] {
            let rw = self.measure(self.font_small, lbl).0 + 18;
            let r = RectI::new(rx, ry, rw, 26);
            self.draw_pill_btn(
                &r,
                lbl,
                if self.rarity_filter == rv {
                    BtnTone::SoftActive
                } else {
                    BtnTone::Secondary
                },
                None,
            );
            self.zone(r, HitCmd::Rarity(rv));
            rx += rw + 6;
        }
    }

    fn draw_catalog_grid(&mut self, area: RectI) {
        let cols: usize = (area.w / 235).clamp(2, 4) as usize;
        let gap = 10;
        let card_w = (area.w - gap * (cols as i32 - 1)) / cols as i32;
        let card_h = 84;
        let total_rows = self.filtered_groups.len().div_ceil(cols) as i32;
        let max_scroll = (total_rows * (card_h + gap) - area.h).max(0);
        self.grid_scroll = self.grid_scroll.clamp(0, max_scroll);

        let favs: HashSet<String> = self.settings.favorite_pets.iter().cloned().collect();
        let count = self.filtered_groups.len();
        for idx in 0..count {
            let cy = area.y + (idx / cols) as i32 * (card_h + gap) - self.grid_scroll;
            if cy + card_h <= area.y || cy >= area.y + area.h {
                continue;
            }
            let cx = area.x + (idx % cols) as i32 * (card_w + gap);
            self.draw_catalog_card(idx, RectI::new(cx, cy, card_w, card_h), area, &favs);
        }
    }

    fn draw_catalog_card(&mut self, idx: usize, card_r: RectI, clip: RectI, favs: &HashSet<String>) {
        let Some(g) = self.filtered_groups.get(idx).cloned() else {
            return;
        };
        let sel = idx == self.selected_group_idx;
        let hov = card_r.contains(self.hover_pt.0, self.hover_pt.1);
        let bg = if sel {
            BG_CARD_SEL
        } else if hov {
            BG_CARD_HOV
        } else {
            BG_CARD
        };
        let fully_inside = card_r.y >= clip.y && card_r.y + card_r.h <= clip.y + clip.h;
        let (cx, cy, card_w, card_h) = (card_r.x, card_r.y, card_r.w, card_r.h);

        let draw_y = cy.max(clip.y);
        let draw_h = (cy + card_h).min(clip.y + clip.h) - draw_y;
        if draw_h <= 2 {
            return;
        }

        self.with_pm(|pm| {
            fill_rr(
                pm,
                (cx as f32, draw_y as f32, card_w as f32, draw_h as f32),
                if fully_inside { 10.0 } else { 4.0 },
                bg,
            );
            if sel && fully_inside {
                stroke_rr(
                    pm,
                    (cx as f32 + 0.5, cy as f32 + 0.5, card_w as f32 - 1.0, card_h as f32 - 1.0),
                    10.0,
                    1.0,
                    ACCENT_RING,
                );
                fill_rr(pm, (cx as f32 + 2.0, cy as f32 + 18.0, 3.0, 48.0), 1.5, ACCENT_TOP);
            } else if fully_inside {
                stroke_top_rim(pm, (cx as f32, cy as f32, card_w as f32, card_h as f32), 10.0, HAIRLINE);
            }
        });

        if let Some(v0) = g.variants.first() {
            if let Some(thumb) = self.load_thumb_44(v0) {
                self.blit_rgba_clipped(&thumb, 44, 44, cx + 14, cy + 20, clip);
            } else {
                self.with_pm(|pm| {
                    let ty = (cy + 20).max(clip.y);
                    let th = ((cy + 64).min(clip.y + clip.h) - ty).max(0);
                    if th > 2 {
                        fill_rr(pm, ((cx + 14) as f32, ty as f32, 44.0, th as f32), 8.0, BG_INSET);
                    }
                });
            }
            let is_fav = g.variants.iter().any(|v| favs.contains(&v.id));
            let star_r = RectI::new(cx + card_w - 30, cy + 10, 22, 22);
            if star_r.y >= clip.y && star_r.y + star_r.h <= clip.y + clip.h {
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
                self.zone(star_r, HitCmd::ToggleFav(v0.id.clone()));
            }
        }

        let nm = self.truncate(self.font_h2, &g.name, card_w - 102);
        self.draw_text_clipped(self.font_h2, &nm, cx + 68, cy + 20, INK_PRIMARY, clip);
        let meta = if g.any_baked {
            format!("{}★ · {} skin", g.rarity, g.variants.len())
        } else {
            format!("{}★ · Chưa tải", g.rarity)
        };
        self.draw_text_clipped(
            self.font_small,
            &meta,
            cx + 68,
            cy + 44,
            if g.any_baked { INK_SECONDARY } else { INK_MUTED },
            clip,
        );

        let hit_r = RectI::new(cx, draw_y, card_w, draw_h);
        self.zone(hit_r, HitCmd::SelectGroup(idx));
    }

    fn draw_catalog_inspector(&mut self, insp: RectI) {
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
                (insp.x as f32 + insp.w as f32 * 0.5, insp.y as f32 + 95.0),
                175.0,
                (insp.x as f32 + 1.0, insp.y as f32 + 1.0, insp.w as f32 - 2.0, 200.0),
                11.0,
                ACCENT_RGB,
                22,
            );
            fill_rr(
                pm,
                ((insp.x + 12) as f32, (insp.y + 12) as f32, (insp.w - 24) as f32, 178.0),
                10.0,
                [9, 12, 18, 210],
            );
        });

        self.draw_inspector_preview(insp);
        if self.filtered_groups.get(self.selected_group_idx).is_some() {
            self.draw_inspector_variants(insp);
        }
    }

    fn draw_inspector_preview(&mut self, insp: RectI) {
        let side = 166usize;
        let has_preview = if let Some(p) = &mut self.preview_player {
            let now = Instant::now();
            let dt = (now - self.last_preview_t).as_secs_f32().clamp(0.005, 0.05);
            self.last_preview_t = now;
            p.step_and_render_rgba(self.preview_clip, dt, false, side, side, &mut self.preview_rgba);
            true
        } else {
            false
        };
        if has_preview {
            let tmp_rgba = std::mem::take(&mut self.preview_rgba);
            self.blit_rgba_clipped(&tmp_rgba, side, side, insp.x + (insp.w - side as i32) / 2, insp.y + 18, insp);
            self.preview_rgba = tmp_rgba;
        } else {
            self.draw_text(self.font_small, "Chưa tải cache xem trước", insp.x + 70, insp.y + 92, INK_MUTED);
        }

        let clips = [("interact", "Interact"), ("move", "Move"), ("idle", "Relax"), ("sit", "Sit"), ("sleep", "Sleep")];
        let seg_y = insp.y + 198;
        self.with_pm(|pm| fill_rr(pm, ((insp.x + 12) as f32, seg_y as f32, (insp.w - 24) as f32, 28.0), 8.0, BG_INSET));
        let pw = (insp.w - 30) / 5;
        for (i, (ck, cl)) in clips.iter().enumerate() {
            let pr = RectI::new(insp.x + 15 + i as i32 * pw, seg_y + 3, pw - 2, 22);
            let active = self.preview_clip == *ck;
            let hov = pr.contains(self.hover_pt.0, self.hover_pt.1);
            if active || hov {
                self.with_pm(|pm| fill_rr(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), 6.0, if active { ACCENT_SOFT_BG } else { BG_BTN_HOV }));
            }
            let (tw, th) = self.measure(self.font_badge, cl);
            self.draw_text(self.font_badge, cl, pr.x + (pr.w - tw) / 2, pr.y + (pr.h - th) / 2, if active { ACCENT_SOFT_FG } else { INK_SECONDARY });
            self.zone(pr, HitCmd::PreviewClip(ck));
        }
    }

    fn draw_inspector_variants(&mut self, insp: RectI) {
        let Some(g) = self.filtered_groups.get(self.selected_group_idx).cloned() else {
            return;
        };
        let title_y = insp.y + 236;
        let nm = self.truncate(self.font_h1, &g.name, insp.w - 28);
        self.draw_text(self.font_h1, &nm, insp.x + 14, title_y, INK_PRIMARY);
        let sub = format!("{}★ · {} · {} trang phục", g.rarity, g.series, g.variants.len());
        self.draw_text(self.font_small, &sub, insp.x + 14, title_y + 24, INK_SECONDARY);
        self.draw_text(self.font_badge, "TRANG PHỤC / DẠNG", insp.x + 14, title_y + 48, INK_MUTED);

        let list_y0 = title_y + 68;
        let footer_top = insp.y + insp.h - 86;
        let list_h = (footer_top - list_y0 - 10).max(40);
        let list_clip = RectI::new(insp.x + 12, list_y0, insp.w - 24, list_h);
        let max_sk = ((g.variants.len() as i32 * 34) - list_h).max(0);
        self.skin_scroll = self.skin_scroll.clamp(0, max_sk);

        for (vi, v) in g.variants.iter().enumerate() {
            let vy = list_y0 + vi as i32 * 34 - self.skin_scroll;
            if vy + 30 <= list_clip.y || vy >= list_clip.y + list_clip.h {
                continue;
            }
            let vr = RectI::new(insp.x + 14, vy, insp.w - 28, 30);
            let sel = v.id == self.selected_variant_id;
            let hov = vr.contains(self.hover_pt.0, self.hover_pt.1);
            let draw_y = vy.max(list_clip.y);
            let draw_h = (vy + 30).min(list_clip.y + list_clip.h) - draw_y;
            if draw_h <= 4 {
                continue;
            }
            self.with_pm(|pm| {
                let bg = if sel { ACCENT_SOFT_BG } else if hov { BG_CARD_HOV } else { BG_CARD };
                fill_rr(pm, (vr.x as f32, draw_y as f32, vr.w as f32, draw_h as f32), 7.0, bg);
                if sel && vy >= list_clip.y && vy + 30 <= list_clip.y + list_clip.h {
                    stroke_rr(pm, (vr.x as f32 + 0.5, vr.y as f32 + 0.5, vr.w as f32 - 1.0, vr.h as f32 - 1.0), 7.0, 1.0, ACCENT_RING);
                }
            });
            let badge_txt = if v.is_baked { "Sẵn sàng" } else { "Chưa tải" };
            let (bw, _) = self.measure(self.font_badge, badge_txt);
            let lbl = self.truncate(self.font_small, &v.skin_label, vr.w - bw - 34);
            self.draw_text_clipped(self.font_small, &lbl, vr.x + 12, vr.y + 8, if sel { INK_PRIMARY } else { INK_SECONDARY }, list_clip);
            self.draw_text_clipped(self.font_badge, badge_txt, vr.x + vr.w - bw - 10, vr.y + 9, if v.is_baked { OK_FG } else { INK_MUTED }, list_clip);
            self.zone(RectI::new(vr.x, draw_y, vr.w, draw_h), HitCmd::SelectVariant(v.id.clone()));
        }

        let cur_id = self.selected_variant_id.clone();
        let is_main = cur_id == self.settings.pet_id;
        let main_btn = RectI::new(insp.x + 14, insp.y + insp.h - 78, insp.w - 28, 34);
        let comp_btn = RectI::new(insp.x + 14, insp.y + insp.h - 38, insp.w - 28, 28);
        let cur_name = g.variants.iter().find(|v| v.id == cur_id).map(|v| v.name.clone()).unwrap_or_else(|| g.name.clone());
        self.draw_pill_btn(
            &main_btn,
            if is_main { "Đang là Pet chính" } else { "Chọn làm Pet chính" },
            if is_main { BtnTone::SoftSuccess } else { BtnTone::PrimaryCta },
            if is_main { Some(IconKind::Check) } else { None },
        );
        self.draw_pill_btn(&comp_btn, &format!("+ Thả làm Pet phụ ({}/3)", self.settings.companion_pets.len()), BtnTone::Secondary, None);
        self.zone(main_btn, HitCmd::ApplyAsMain(cur_id.clone(), cur_name));
        self.zone(comp_btn, HitCmd::AddAsCompanion(cur_id));
    }
}
