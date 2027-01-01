use std::sync::Arc;
use std::time::Instant;

use crate::engine::catalog::{CatalogGroup, CatalogVariant};
use crate::platform::gfx::{
    fill_ambient_glow, fill_rr, fill_rr_border, fill_rr_shadow, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::particles::draw_reaction_particles;
use crate::ui::theme::{RAD_CARD, RAD_CTRL};

use super::super::widgets::BtnTone;
use super::super::{HitCmd, StudioWindow};

/// Alpha multiplier for flanking outfit thumbnails (0.62 * 255 ≈ 158).
const FLANK_OPACITY_NUM: u32 = 158;

pub(in crate::ui::studio) const PREVIEW_MOTION_CLIPS: [(&str, &str); 8] = [
    ("idle", "Idle"),
    ("move", "Move"),
    ("sit", "Sit"),
    ("sleep", "Sleep"),
    ("interact", "Interact"),
    ("special", "Special"),
    ("grab", "Grab"),
    ("fall", "Fall"),
];

pub(in crate::ui::studio) fn cycle_outfit_index(total: usize, current: usize, forward: bool) -> usize {
    if total <= 1 {
        return 0;
    }
    let idx = current % total;
    if forward {
        (idx + 1) % total
    } else {
        (idx + total - 1) % total
    }
}

/// Returns `(prev_idx, next_idx)` for flanking outfits in the In-Stage Outfit Carousel.
/// Avoids duplicating the single other outfit when `total == 2`.
fn flanking_outfit_indices(total: usize, active: usize) -> (Option<usize>, Option<usize>) {
    if total <= 1 { return (None, None); }
    let idx = active % total;
    if total == 2 {
        return if idx == 0 { (None, Some(1)) } else { (Some(0), None) };
    }
    (Some((idx + total - 1) % total), Some((idx + 1) % total))
}

fn scale_premul_opacity(src: &[u8], num: u32) -> Vec<u8> {
    src.iter().map(|&b| ((b as u32 * num + 127) / 255) as u8).collect()
}

impl StudioWindow {
    /// Computes an alpha-weighted horizontal shift so characters with asymmetric trailing scarves, tails,
    /// or weapons visually center in the preview stage without clipping either visible edge.
    fn compute_visual_center_shift_x(
        rgba: &[u8],
        w: usize,
        h: usize,
        box_w: i32,
        pad: i32,
    ) -> Option<i32> {
        if w == 0 || h == 0 || rgba.len() < w * h * 4 {
            return None;
        }
        let step = if w < 4 || h < 4 { 1 } else { 2 };
        let mut vis_min_x = w as i32;
        let mut vis_max_x = -1i32;
        let mut sum_alpha: u64 = 0;
        let mut sum_x_alpha: u64 = 0;
        let mut y = 0;
        while y < h {
            let row = y * w * 4;
            let mut x = 0;
            while x < w {
                let a = rgba[row + x * 4 + 3];
                if a >= 16 {
                    let xi = x as i32;
                    if xi < vis_min_x {
                        vis_min_x = xi;
                    }
                    if xi > vis_max_x {
                        vis_max_x = xi;
                    }
                    let au = a as u64;
                    sum_alpha += au;
                    sum_x_alpha += (x as u64) * au;
                }
                x += step;
            }
            y += step;
        }
        if sum_alpha == 0 {
            return None;
        }
        let sample_bias = if step == 2 { 0.5 } else { 0.0 };
        let mass_cx = (((sum_x_alpha as f64) / (sum_alpha as f64)) + sample_bias).round() as i32;
        let vis_max_x = (vis_max_x + (step - 1) as i32).min(w as i32 - 1);
        let base_off = (box_w - w as i32) / 2;
        let desired_dx = (box_w / 2) - (base_off + mass_cx);
        let min_dx = pad - (base_off + vis_min_x);
        let max_dx = (box_w - pad - 1) - (base_off + vis_max_x);
        let dx = if min_dx <= max_dx {
            desired_dx.clamp(min_dx, max_dx)
        } else {
            0
        };
        Some(dx)
    }
    pub(in crate::ui::studio) fn draw_preview_box_only(&mut self, insp: RectI) -> RectI {
        let sc = self.dpi_scale;
        let p = self.palette();
        let (box_r, preview_box_h) = Self::preview_box_rect(insp, sc);
        self.with_pm(|pm| {
            let rc = sc.dpf(RAD_CTRL);
            let br = (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32);
            fill_rr(pm, br, rc, p.bg_base);
            let ctr = (box_r.x as f32 + box_r.w as f32 * 0.5, box_r.y as f32 + preview_box_h as f32 * 0.48);
            fill_ambient_glow(pm, ctr, (preview_box_h as f32 * 0.85).max(sc.dpf(150.0)), br, rc, p.accent_rgb, 18);
        });
        self.render_inspector_preview_content(insp, preview_box_h, false);
        box_r
    }

    pub(in crate::ui::studio) fn draw_catalog_inspector(&mut self, insp: RectI) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let (box_r, preview_box_h) = Self::preview_box_rect(insp, sc);
        self.with_pm(|pm| {
            let ir = (insp.x as f32, insp.y as f32, insp.w as f32, insp.h as f32);
            fill_rr_border(pm, ir, sc.dpf(RAD_CARD), p.bg_base, p.border_subtle);
            let br = (box_r.x as f32, box_r.y as f32, box_r.w as f32, box_r.h as f32);
            let ctr = (box_r.x as f32 + box_r.w as f32 * 0.5, box_r.y as f32 + preview_box_h as f32 * 0.48);
            fill_ambient_glow(pm, ctr, (preview_box_h as f32 * 0.85).max(sc.dpf(150.0)), br, sc.dpf(RAD_CTRL), p.accent_rgb, 18);
        });
        self.render_inspector_preview_content(insp, preview_box_h, true);
        if let Some(g) = self.filtered_groups.get(self.selected_group_idx).cloned() {
            self.draw_stage_footer(insp, box_r, &g);
        }
    }

    pub(in crate::ui::studio) fn step_preview_frame(&mut self, active_clip: &str, pw: usize, ph: usize) -> bool {
        let Some(p) = &mut self.preview_player else {
            return false;
        };
        if !p.has_clip(active_clip) {
            return false;
        }
        let now = Instant::now();
        let dt = (now - self.last_preview_t).as_secs_f32().clamp(0.005, 0.05);
        self.last_preview_t = now;
        let use_cap = if active_clip == "idle" { 1.05 } else { 1.16 };
        if !self.preview_zoom {
            p.step_and_render_rgba_capped(active_clip, dt, self.preview_flip, true, 0, true, pw, ph, use_cap, &mut self.preview_rgba);
            return true;
        }
        let r_w = (pw * 3) / 2;
        let r_h = (ph * 3) / 2;
        let mut big = std::mem::take(&mut self.preview_zoom_buf);
        p.step_and_render_rgba_capped(active_clip, dt, self.preview_flip, true, 0, true, r_w, r_h, use_cap, &mut big);
        let ox = (r_w - pw) / 2;
        let oy = (r_h - ph) / 2;
        let need = pw * ph * 4;
        if self.preview_rgba.len() != need {
            self.preview_rgba.resize(need, 0);
        }
        for row in 0..ph {
            let src_off = ((oy + row) * r_w + ox) * 4;
            let dst_off = row * pw * 4;
            self.preview_rgba[dst_off..dst_off + pw * 4]
                .copy_from_slice(&big[src_off..src_off + pw * 4]);
        }
        self.preview_zoom_buf = big;
        true
    }

    pub(in crate::ui::studio) fn preview_available_clips(&self) -> Vec<(&'static str, &'static str)> {
        if let Some(pl) = self.preview_player.as_ref() {
            let found: Vec<(&'static str, &'static str)> = PREVIEW_MOTION_CLIPS
                .iter()
                .copied()
                .filter(|(k, _)| pl.has_clip(k))
                .collect();
            if !found.is_empty() {
                return found;
            }
        }
        vec![("idle", "Idle"), ("move", "Move"), ("interact", "Interact")]
    }

    fn draw_stage_flank(&mut self, variant: &Arc<CatalogVariant>, thumb_r: RectI, stage_clip: RectI, register_zones: bool) -> bool {
        let sc = self.dpi_scale;
        let p = self.palette();
        let hit_r = RectI::new(thumb_r.x, thumb_r.y, thumb_r.w, thumb_r.h + sc.dp(18));
        let hov = register_zones && !self.suppress_flank_hover && hit_r.contains(self.hover_pt.0, self.hover_pt.1);
        if hov {
            let rr = (thumb_r.x as f32, thumb_r.y as f32, thumb_r.w as f32, thumb_r.h as f32);
            self.with_pm(|pm| fill_rr_border(pm, rr, sc.dpf(RAD_CTRL), p.accent_soft_bg, p.accent_ring));
        }
        let side = thumb_r.w.min(thumb_r.h).max(16) as usize;
        let thumb = self
            .load_model_thumb_cached(variant, side)
            .or_else(|| self.load_catalog_thumb(variant, side));
        if let Some(thumb) = thumb {
            let faded = scale_premul_opacity(&thumb, FLANK_OPACITY_NUM);
            let tx = thumb_r.x + (thumb_r.w - side as i32) / 2;
            let ty = thumb_r.y + (thumb_r.h - side as i32) / 2;
            self.blit_rgba_clipped(&faded, side, side, tx, ty, stage_clip);
        } else {
            let fb = self.truncate(self.font_badge, &variant.skin_label, thumb_r.w - sc.dp(6));
            let (fw, fh) = self.measure(self.font_badge, &fb);
            self.draw_text_clipped(self.font_badge, &fb, thumb_r.x + (thumb_r.w - fw) / 2, thumb_r.y + (thumb_r.h - fh) / 2, p.ink_muted, stage_clip);
        }
        let lbl = self.truncate(self.font_badge, &variant.skin_label, thumb_r.w + sc.dp(8));
        let (lw, _) = self.measure(self.font_badge, &lbl);
        let lcol = if hov { p.accent_soft_fg } else { p.ink_muted };
        self.draw_text_clipped(self.font_badge, &lbl, thumb_r.x + (thumb_r.w - lw) / 2, thumb_r.y + thumb_r.h + sc.dp(2), lcol, stage_clip);
        if register_zones {
            self.zone(hit_r, HitCmd::EquipOutfit(variant.id.clone()));
        }
        hov
    }

    fn draw_stage_pagination(&mut self, box_r: RectI, variants: &[Arc<CatalogVariant>], active_idx: usize, register_zones: bool) {
        if variants.len() <= 1 { return; }
        let sc = self.dpi_scale;
        let p = self.palette();
        let (dot_d, active_w, gap) = (sc.dp(6), sc.dp(14), sc.dp(5));
        let max_dots = variants.len().min(8);
        let total_w = (max_dots as i32 - 1) * (dot_d + gap) + active_w;
        let mut dx = box_r.x + box_r.w - total_w - sc.dp(10);
        let dy = box_r.y + sc.dp(11);
        for (i, v) in variants.iter().take(max_dots).enumerate() {
            let is_act = i == active_idx;
            let dw = if is_act { active_w } else { dot_d };
            let col = if is_act { p.accent } else { p.border_control };
            self.with_pm(|pm| fill_rr(pm, (dx as f32, dy as f32, dw as f32, dot_d as f32), dot_d as f32 * 0.5, col));
            if register_zones {
                let hit = RectI::new(dx - sc.dp(2), dy - sc.dp(4), dw + sc.dp(4), dot_d + sc.dp(8));
                self.zone(hit, HitCmd::EquipOutfit(v.id.clone()));
            }
            dx += dw + gap;
        }
    }

    fn draw_detached_motion_panel(&mut self, insp: RectI, motion_y: i32) -> RectI {
        let sc = self.dpi_scale;
        let p = self.palette();
        let clips = self.preview_available_clips();
        let max_cols = 4usize;
        let rows = clips.len().div_ceil(max_cols).clamp(1, 2) as i32;
        let pad = sc.dp(4);
        let gap = sc.dp(4);
        let btn_h = sc.dp(24);
        let panel_h = pad * 2 + rows * btn_h + (rows - 1) * gap;
        let panel_r = RectI::new(insp.x + sc.dp(12), motion_y, (insp.w - sc.dp(24)).max(sc.dp(120)), panel_h);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (panel_r.x as f32, panel_r.y as f32, panel_r.w as f32, panel_r.h as f32),
                sc.dpf(RAD_CTRL),
                p.bg_mantle,
                p.border_subtle,
            );
        });
        let inner_w = (panel_r.w - pad * 2).max(sc.dp(80));
        for row_idx in 0..rows as usize {
            let start = row_idx * max_cols;
            let end = (start + max_cols).min(clips.len());
            let row_slice = &clips[start..end];
            let cols = row_slice.len().max(1) as i32;
            let seg_w = ((inner_w - gap * (cols - 1)) / cols).max(sc.dp(28));
            let ry = panel_r.y + pad + row_idx as i32 * (btn_h + gap);
            for (ci, (ck, lbl)) in row_slice.iter().enumerate() {
                let rx = panel_r.x + pad + ci as i32 * (seg_w + gap);
                let sr = RectI::new(rx, ry, seg_w, btn_h);
                let active = self.preview_clip == *ck;
                let hov = sr.contains(self.hover_pt.0, self.hover_pt.1);
                if active || hov {
                    let bg = if active { p.accent_soft_bg } else { p.bg_surface0 };
                    self.with_pm(|pm| {
                        fill_rr(pm, (sr.x as f32, sr.y as f32, sr.w as f32, sr.h as f32), sc.dpf(RAD_CTRL - 2.0), bg);
                    });
                }
                let fg = if active { p.accent_soft_fg } else { p.ink_secondary };
                let tr_lbl = self.truncate(self.font_badge, lbl, sr.w - sc.dp(6));
                let (tw, th) = self.measure(self.font_badge, &tr_lbl);
                self.draw_text_clipped(self.font_badge, &tr_lbl, sr.x + (sr.w - tw) / 2, sr.y + (sr.h - th) / 2, fg, sr);
                self.zone(sr, HitCmd::PreviewClip(ck));
            }
        }
        panel_r
    }

    pub(in crate::ui::studio) fn render_inspector_preview_content(
        &mut self,
        insp: RectI,
        preview_box_h: i32,
        register_zones: bool,
    ) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let box_r = RectI::new(insp.x + sc.dp(12), insp.y + sc.dp(12), insp.w - sc.dp(24), preview_box_h);
        let group = self.filtered_groups.get(self.selected_group_idx).cloned();
        let variants = group.as_ref().map(|g| g.variants.clone()).unwrap_or_default();
        let active_idx = variants
            .iter()
            .position(|v| v.id == self.selected_variant_id)
            .unwrap_or(0);

        let caption_y = box_r.y + box_r.h - sc.dp(22);
        let carousel_top = box_r.y + sc.dp(30);
        let carousel_bot = caption_y - sc.dp(6);
        let carousel_h = (carousel_bot - carousel_top).max(sc.dp(92));

        let (left_idx, right_idx) = flanking_outfit_indices(variants.len(), active_idx);
        let flank_side = ((carousel_h as f32 * 0.50) as i32)
            .min(((box_r.w - sc.dp(24)) / 4).max(sc.dp(44)))
            .clamp(sc.dp(44), sc.dp(78));
        let flank_y = carousel_top + ((carousel_h - flank_side - sc.dp(16)) / 2).max(0);
        let mut next_hover: Option<usize> = None;
        if let Some(li) = left_idx {
            if let Some(lv) = variants.get(li) {
                let lr = RectI::new(box_r.x + sc.dp(6), flank_y, flank_side, flank_side);
                if self.draw_stage_flank(lv, lr, box_r, register_zones) {
                    next_hover = Some(li);
                }
            }
        }
        if let Some(ri) = right_idx {
            if let Some(rv) = variants.get(ri) {
                let rr = RectI::new(box_r.x + box_r.w - flank_side - sc.dp(6), flank_y, flank_side, flank_side);
                if self.draw_stage_flank(rv, rr, box_r, register_zones) {
                    next_hover = Some(ri);
                }
            }
        }
        if register_zones {
            self.hover_outfit_idx = next_hover;
        }

        let hover_idx = self.hover_outfit_idx.filter(|&i| i < variants.len());
        let displayed_idx = hover_idx.unwrap_or(active_idx);
        let displayed = variants.get(displayed_idx).cloned();
        if let Some(ref dv) = displayed {
            if self.preview_key != dv.id {
                self.ensure_preview_loaded_for(&dv.id);
            }
        }

        let active_clip = if self
            .preview_player
            .as_ref()
            .is_some_and(|pl| !pl.has_clip(self.preview_clip))
        {
            "idle"
        } else {
            self.preview_clip
        };
        let side = carousel_h.min((box_r.w - sc.dp(28)).max(sc.dp(96))).max(sc.dp(96)) as usize;
        let max_pw = (box_r.w - sc.dp(12)).max(side as i32) as usize;
        let pw = self.preview_player.as_mut().map_or(side, |pl| {
            let asp = pl.clip_aspect(active_clip);
            ((side as f32) * asp).round().clamp(side as f32, max_pw as f32) as usize
        });
        let px = box_r.x + (box_r.w - pw as i32) / 2;
        let py = carousel_top + (carousel_h - side as i32) / 2;
        if self.step_preview_frame(active_clip, pw, side) {
            let dx = if let Some((ref ck, cc, cw, ch, cflip, czoom, cdx)) = self.preview_center_cache {
                if ck == &self.preview_key
                    && cc == active_clip
                    && cw == pw
                    && ch == side
                    && cflip == self.preview_flip
                    && czoom == self.preview_zoom
                {
                    cdx
                } else if let Some(d) = Self::compute_visual_center_shift_x(&self.preview_rgba, pw, side, box_r.w, sc.dp(8)) {
                    self.preview_center_cache = Some((self.preview_key.clone(), active_clip, pw, side, self.preview_flip, self.preview_zoom, d));
                    d
                } else {
                    0
                }
            } else if let Some(d) = Self::compute_visual_center_shift_x(&self.preview_rgba, pw, side, box_r.w, sc.dp(8)) {
                self.preview_center_cache = Some((self.preview_key.clone(), active_clip, pw, side, self.preview_flip, self.preview_zoom, d));
                d
            } else {
                0
            };
            let tmp_rgba = std::mem::take(&mut self.preview_rgba);
            self.blit_rgba_clipped(&tmp_rgba, pw, side, px + dx, py, box_r);
            self.preview_rgba = tmp_rgba;
        } else if let Some(ref dv) = displayed {
            let fb_side = side.min(sc.dp(160) as usize);
            if let Some(thumb) = self.load_catalog_thumb(dv, fb_side) {
                let tx = box_r.x + (box_r.w - fb_side as i32) / 2;
                let ty = carousel_top + (carousel_h - fb_side as i32) / 2;
                self.blit_rgba_clipped(&thumb, fb_side, fb_side, tx, ty, box_r);
            } else {
                let lbl = self.tr("Chưa tải cache xem trước", "Preview cache not loaded", "未加载预览缓存");
                let (lw, _) = self.measure(self.font_small, lbl);
                self.draw_text(self.font_small, lbl, box_r.x + (box_r.w - lw) / 2, py + side as i32 / 2, p.ink_muted);
            }
        }

        if let Some(hi) = hover_idx {
            if let Some(hv) = variants.get(hi) {
                let pill_txt = match self.lang_code() {
                    "en" => format!("Previewing: {}", hv.skin_label),
                    "zh" => format!("预览中：{}", hv.skin_label),
                    _ => format!("Đang xem thử: {}", hv.skin_label),
                };
                let max_pw = box_r.w - sc.dp(40);
                let txt = self.truncate(self.font_badge, &pill_txt, max_pw - sc.dp(20));
                let (tw, th) = self.measure(self.font_badge, &txt);
                let pw = (tw + sc.dp(18)).min(max_pw);
                let ph = sc.dp(22);
                let px = box_r.x + (box_r.w - pw) / 2;
                let py = box_r.y + sc.dp(6);
                self.with_pm(|pm| {
                    fill_rr_border(pm, (px as f32, py as f32, pw as f32, ph as f32), sc.dpf(RAD_CTRL), p.accent_soft_bg, p.accent_ring);
                });
                self.draw_text_clipped(self.font_badge, &txt, px + sc.dp(9), py + (ph - th) / 2, p.accent_soft_fg, box_r);
            }
        }

        self.draw_stage_pagination(box_r, &variants, active_idx, register_zones);

        if let Some(ref dv) = displayed {
            let cap = self.truncate(self.font_small, &dv.skin_label, box_r.w - sc.dp(24));
            let (cw, _) = self.measure(self.font_small, &cap);
            let ccol = if hover_idx.is_some() { p.accent_soft_fg } else { p.ink_primary };
            self.draw_text_clipped(self.font_small, &cap, box_r.x + (box_r.w - cw) / 2, caption_y, ccol, box_r);
        }

        if !self.inspector_particles.is_empty() {
            draw_reaction_particles(
                &mut self.canvas,
                (self.surf.w.max(self.win_w) as usize, self.surf.h.max(self.win_h) as usize),
                &self.inspector_particles,
            );
        }
        if let Some((msg, until)) = self.inspector_reaction_msg.clone() {
            if Instant::now() < until {
                let b_w = (insp.w - sc.dp(36)).min(self.measure(self.font_small, &msg).0 + sc.dp(22));
                let bx = insp.x + (insp.w - b_w) / 2;
                let by = box_r.y + sc.dp(34);
                let br = RectI::new(bx, by, b_w, sc.dp(26));
                self.with_pm(|pm| {
                    fill_rr_shadow(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), sc.dpf(RAD_CTRL), 85);
                    fill_rr_border(pm, (br.x as f32, br.y as f32, br.w as f32, br.h as f32), sc.dpf(RAD_CTRL), p.bg_surface0, p.accent_ring);
                });
                let m_tr = self.truncate(self.font_small, &msg, b_w - sc.dp(16));
                self.draw_text_clipped(self.font_small, &m_tr, br.x + sc.dp(8), br.y + sc.dp(5), p.ink_primary, br);
            }
        }
    }

    fn draw_stage_footer(&mut self, insp: RectI, box_r: RectI, g: &CatalogGroup) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let pad_x = sc.dp(14);
        let inner_w = (insp.w - pad_x * 2).max(sc.dp(100));
        let motion_r = self.draw_detached_motion_panel(insp, box_r.y + box_r.h + sc.dp(8));
        let info_y = motion_r.y + motion_r.h + sc.dp(10);

        let nm = self.truncate(self.font_h1, &g.name, inner_w);
        self.draw_text(self.font_h1, &nm, insp.x + pad_x, info_y, p.ink_primary);

        let r_badge = super::format_rarity_badge(&g.series, g.rarity);
        let r_col = super::rarity_accent_color(&p, &g.series, g.rarity);
        let (rb_w, _) = self.measure(self.font_small, r_badge);
        self.draw_text(self.font_small, r_badge, insp.x + pad_x, info_y + sc.dp(25), r_col);
        let sub_raw = format!(" · {}", g.series);
        let sub = self.truncate(self.font_small, &sub_raw, (inner_w - rb_w).max(sc.dp(20)));
        self.draw_text(self.font_small, &sub, insp.x + pad_x + rb_w, info_y + sc.dp(25), p.ink_secondary);

        let cur_id = self.selected_variant_id.clone();
        let cur_name = g
            .variants
            .iter()
            .find(|v| v.id == cur_id)
            .map(|v| v.name.clone())
            .unwrap_or_else(|| g.name.clone());
        let is_main = cur_id == self.settings.pet_id;
        let in_squad = self.settings.companion_pets.iter().any(|c| c == &cur_id);

        let gap = sc.dp(8);
        let btn_h = sc.dp(34);
        let btn_y = insp.y + insp.h - btn_h - sc.dp(14);
        let main_w = ((inner_w - gap) as f32 * 0.56).round() as i32;
        let comp_w = inner_w - gap - main_w;
        let main_btn = RectI::new(insp.x + pad_x, btn_y, main_w, btn_h);
        let comp_btn = RectI::new(main_btn.x + main_w + gap, btn_y, comp_w, btn_h);

        let main_lbl = if is_main {
            self.tr("Đang là Pet chính", "Active Main Pet", "当前主宠")
        } else {
            self.tr("Đặt làm Pet chính", "Set as Main Pet", "设为主宠")
        };
        let comp_lbl = if in_squad {
            self.tr("Trong đội ✓", "In Squad ✓", "已在队伍 ✓")
        } else {
            self.tr("+ Đội hình", "+ Squad", "+ 队伍")
        };

        if is_main {
            self.with_pm(|pm| {
                fill_rr_border(
                    pm,
                    (main_btn.x as f32, main_btn.y as f32, main_btn.w as f32, main_btn.h as f32),
                    sc.dpf(RAD_CTRL),
                    p.bg_surface0,
                    p.border_control,
                );
                draw_icon(
                    pm,
                    IconKind::Check,
                    main_btn.x as f32 + sc.dpf(14.0),
                    main_btn.y as f32 + main_btn.h as f32 * 0.5,
                    sc.dpf(12.0),
                    p.status_ok,
                );
            });
            let txt = self.truncate(self.font_badge, main_lbl, main_btn.w - sc.dp(30));
            let (mw, mh) = self.measure(self.font_badge, &txt);
            self.draw_text_clipped(
                self.font_badge,
                &txt,
                main_btn.x + (main_btn.w - mw) / 2 + sc.dp(6),
                main_btn.y + (main_btn.h - mh) / 2,
                p.status_ok,
                main_btn,
            );
        } else {
            self.draw_pill_btn(&main_btn, main_lbl, BtnTone::PrimaryCta, None);
        }
        let comp_tone = if in_squad { BtnTone::SoftActive } else { BtnTone::Secondary };
        self.draw_pill_btn(&comp_btn, comp_lbl, comp_tone, None);
        self.zone(main_btn, HitCmd::ApplyAsMain(cur_id.clone(), cur_name));
        self.zone(comp_btn, HitCmd::AddAsCompanion(cur_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::DpiScale;

    #[test]
    fn flanking_outfit_indices_wrap_around() {
        assert_eq!(flanking_outfit_indices(0, 0), (None, None));
        assert_eq!(flanking_outfit_indices(1, 0), (None, None));
        assert_eq!(flanking_outfit_indices(2, 0), (None, Some(1)));
        assert_eq!(flanking_outfit_indices(2, 1), (Some(0), None));
        assert_eq!(flanking_outfit_indices(3, 0), (Some(2), Some(1)));
        assert_eq!(flanking_outfit_indices(3, 1), (Some(0), Some(2)));
        assert_eq!(flanking_outfit_indices(3, 2), (Some(1), Some(0)));
        assert_eq!(flanking_outfit_indices(5, 0), (Some(4), Some(1)));
        assert_eq!(flanking_outfit_indices(5, 2), (Some(1), Some(3)));
        assert_eq!(flanking_outfit_indices(5, 4), (Some(3), Some(0)));
    }

    #[test]
    fn preview_box_rect_scales_with_dpi() {
        let insp_1x = RectI::new(800, 50, 332, 620);
        let (r1, h1) = StudioWindow::preview_box_rect(insp_1x, DpiScale(1.0));
        assert_eq!(r1.x, 812);
        assert_eq!(r1.y, 62);
        assert_eq!(r1.w, 308);
        assert_eq!(h1, 374);
        assert_eq!(r1.h, h1);

        let insp_125 = RectI::new(1000, 62, 415, 775);
        let (r2, h2) = StudioWindow::preview_box_rect(insp_125, DpiScale(1.25));
        assert_eq!(r2.x, 1015);
        assert_eq!(r2.y, 77);
        assert_eq!(r2.w, 385);
        assert_eq!(h2, 468);
        assert_eq!(r2.h, h2);

        let insp_narrow = RectI::new(600, 50, 288, 520);
        let (r3, h3) = StudioWindow::preview_box_rect(insp_narrow, DpiScale(1.0));
        assert_eq!(r3.w, 264);
        assert_eq!(h3, 328);
    }

    #[test]
    fn cycle_outfit_index_wraps() {
        assert_eq!(cycle_outfit_index(0, 0, true), 0);
        assert_eq!(cycle_outfit_index(1, 0, true), 0);
        assert_eq!(cycle_outfit_index(3, 0, true), 1);
        assert_eq!(cycle_outfit_index(3, 2, true), 0);
        assert_eq!(cycle_outfit_index(3, 0, false), 2);
        assert_eq!(cycle_outfit_index(3, 1, false), 0);
    }

    #[test]
    fn visual_center_shift_x_is_zero_for_symmetric_sprite() {
        let (w, h) = (100usize, 100usize);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 20..80 {
            for x in 30..70 {
                let i = (y * w + x) * 4;
                rgba[i + 3] = 255;
            }
        }
        assert_eq!(StudioWindow::compute_visual_center_shift_x(&rgba, w, h, 200, 8), Some(0));
    }

    #[test]
    fn visual_center_shift_x_centers_heavy_body_without_clipping_left_scarf() {
        let (w, h) = (120usize, 100usize);
        let mut rgba = vec![0u8; w * h * 4];
        // Heavy torso on the right side (x in 70..108, y in 20..80)
        for y in 20..80 {
            for x in 70..108 {
                let i = (y * w + x) * 4;
                rgba[i + 3] = 255;
            }
        }
        // Thin trailing scarf on the left side (x in 6..50, y in 48..52)
        for y in 48..52 {
            for x in 6..50 {
                let i = (y * w + x) * 4;
                rgba[i + 3] = 255;
            }
        }
        let box_w = 180;
        let pad = 8;
        let base_off = (box_w - w as i32) / 2;
        let dx = StudioWindow::compute_visual_center_shift_x(&rgba, w, h, box_w, pad).expect("non-empty sprite");
        assert!(dx < 0, "expected leftward shift to center heavy right body, got {dx}");
        assert!(base_off + 6 + dx >= pad, "left scarf clipped: {}", base_off + 6 + dx);
    }
}
