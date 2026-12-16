use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};

use crate::core::persona::ReactionParticle;
use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::platform::gfx::{
    arc, blit_rgba_premul, circle, ellipse, fill_circle, fill_rr_border, make_role_font,
    to_wide, FontRole, GdiTextMask, KAPPA,
};
use crate::ui::theme::{
    DpiScale, ACCENT_RING, ACCENT_TOP, BG_CARD, BG_RAIL, BORDER_INSET, DANGER_BAR,
    FOCUS_RING, INK_MUTED, INK_PRIMARY, INK_SECONDARY, OK_BAR, RARITY_LOW, WARN_FG,
};

fn compute_hud_cache_fp(ctx: &HudRenderCtx<'_>) -> u64 {
    let mut h = DefaultHasher::new();
    ctx.scale.0.to_bits().hash(&mut h);
    ctx.ghost_alt_ring.hash(&mut h);
    ctx.settings.desktop_hud_style.hash(&mut h);
    ctx.show_metrics.hash(&mut h);
    ctx.settings.show_desktop_quota_ring.hash(&mut h);
    ctx.settings.show_desktop_ctx_ring.hash(&mut h);
    ctx.settings.show_desktop_cache_ring.hash(&mut h);
    ctx.standing_on_bar.hash(&mut h);
    ctx.pet_size.hash(&mut h);
    ctx.csize.hash(&mut h);
    ctx.foot_off.hash(&mut h);
    if ctx.show_metrics && ctx.settings.show_desktop_quota_ring {
        ctx.metrics.quota_label.hash(&mut h);
        ctx.metrics.quota_pct.map(|q| q.round() as i32).hash(&mut h);
    }
    if ctx.show_metrics && ctx.settings.show_desktop_ctx_ring {
        ctx.metrics.ctx_cap_label.hash(&mut h);
        ctx.metrics.ctx_pct.map(|c| c.round() as i32).hash(&mut h);
        ctx.metrics.ctx_color.hash(&mut h);
    }
    if ctx.show_metrics && ctx.settings.show_desktop_cache_ring {
        ctx.metrics.cache_pct.map(|c| c.round() as i32).hash(&mut h);
    }
    ctx.bubble.hash(&mut h);
    h.finish()
}

pub struct HudRenderCtx<'a> {
    pub csize: (u32, u32),
    pub cx: f32,
    pub head_y: f32,
    pub foot_off: i32,
    pub pet_size: i32,
    pub standing_on_bar: bool,
    pub show_metrics: bool,
    pub scale: DpiScale,
    pub ghost_alt_ring: bool,
    pub bubble: Option<&'a str>,
    pub metrics: &'a SnapshotMetrics,
    pub settings: &'a PetSettings,
}

pub struct HudRenderer {
    mask: GdiTextMask,
    last_scale: DpiScale,
    font_bubble: HFONT,
    font_strip: HFONT,
    font_mono_sm: HFONT,
    font_ring_val: HFONT,
    font_ring_lbl: HFONT,
    cached_fp: Option<u64>,
    cached_w: u32,
    cached_h: u32,
    cached_rgba: Vec<u8>,
    cached_has_pixels: bool,
}

impl Default for HudRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for HudRenderer {
    fn drop(&mut self) {
        self.free_fonts();
    }
}

impl HudRenderer {
    pub fn new() -> Self {
        let scale = DpiScale::DEFAULT;
        Self {
            mask: GdiTextMask::new(420, 48),
            last_scale: scale,
            font_bubble: make_role_font(FontRole::Text, scale.dp(13), false),
            font_strip: make_role_font(FontRole::Text, scale.dp(11), true),
            font_mono_sm: make_role_font(FontRole::Mono, scale.dp(11), true),
            font_ring_val: make_role_font(FontRole::Mono, scale.dp(13), true),
            font_ring_lbl: make_role_font(FontRole::Text, scale.dp(9), true),
            cached_fp: None,
            cached_w: 0,
            cached_h: 0,
            cached_rgba: Vec::new(),
            cached_has_pixels: false,
        }
    }

    fn free_fonts(&mut self) {
        unsafe {
            for f in [
                self.font_bubble,
                self.font_strip,
                self.font_mono_sm,
                self.font_ring_val,
                self.font_ring_lbl,
            ] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
    }

    fn ensure_fonts(&mut self, scale: DpiScale) {
        if self.last_scale == scale {
            return;
        }
        self.free_fonts();
        self.last_scale = scale;
        self.mask = GdiTextMask::new(scale.dp(420).max(420), scale.dp(48).max(48));
        self.font_bubble = make_role_font(FontRole::Text, scale.dp(13), false);
        self.font_strip = make_role_font(FontRole::Text, scale.dp(11), true);
        self.font_mono_sm = make_role_font(FontRole::Mono, scale.dp(11), true);
        self.font_ring_val = make_role_font(FontRole::Mono, scale.dp(13), true);
        self.font_ring_lbl = make_role_font(FontRole::Text, scale.dp(9), true);
        self.cached_fp = None;
    }

    pub fn draw_hud_cached(&mut self, canvas_rgba: &mut [u8], ctx: &HudRenderCtx<'_>) {
        self.ensure_fonts(ctx.scale);
        let (cw, ch) = ctx.csize;
        let fp = compute_hud_cache_fp(ctx);

        if self.cached_fp != Some(fp) || self.cached_w != cw || self.cached_h != ch {
            let need_len = (cw as usize) * (ch as usize) * 4;
            let mut buf = std::mem::take(&mut self.cached_rgba);
            buf.resize(need_len, 0);
            buf.fill(0);
            self.cached_has_pixels = ctx.show_metrics || ctx.bubble.is_some() || ctx.ghost_alt_ring;
            if self.cached_has_pixels {
                self.render_hud_to_buf(&mut buf, ctx);
            }
            self.cached_rgba = buf;
            self.cached_fp = Some(fp);
            self.cached_w = cw;
            self.cached_h = ch;
        }

        if self.cached_has_pixels {
            blit_rgba_premul(
                canvas_rgba,
                (cw as usize, ch as usize),
                &self.cached_rgba,
                (cw as usize, ch as usize),
                (0, 0),
            );
        }
    }

    fn render_hud_to_buf(&mut self, buf: &mut [u8], ctx: &HudRenderCtx<'_>) {
        let (cw, ch) = ctx.csize;
        if ctx.ghost_alt_ring {
            self.draw_ghost_alt_ring(buf, (cw, ch), ctx.cx, ctx.foot_off, ctx.pet_size, ctx.scale);
        }
        let hud_style = ctx.settings.desktop_hud_style.as_str();
        if ctx.show_metrics && hud_style == "right" {
            if let Some(txt) = ctx.bubble {
                self.draw_speech_bubble(buf, (cw, ch), txt, (ctx.cx, ctx.head_y - 2.0), ctx.scale);
            }
            let right_x = ctx.cx + (ctx.pet_size as f32) * 0.42;
            let mid_y = (ctx.head_y + (ctx.foot_off as f32 - ctx.head_y) * 0.45).max(34.0);
            self.draw_right_metrics_card(buf, (cw, ch), ctx.metrics, ctx.settings, (right_x, mid_y), ctx.scale);
            return;
        }
        if ctx.show_metrics && hud_style == "rings" && !ctx.standing_on_bar {
            if let Some(txt) = ctx.bubble {
                self.draw_speech_bubble(buf, (cw, ch), txt, (ctx.cx, ctx.head_y - 2.0), ctx.scale);
            }
            self.draw_bottom_rings(buf, (cw, ch), ctx.metrics, ctx.settings, (ctx.foot_off + ctx.scale.dp(36)) as f32, ctx.scale);
            return;
        }
        let bubble_lines = ctx
            .bubble
            .map(|txt| {
                let max_line_w = (cw as i32 - ctx.scale.dp(12)).max(ctx.scale.dp(120)) - ctx.scale.dp(24);
                wrap_bubble_lines(&self.mask, self.font_bubble, txt.trim(), max_line_w).len()
            })
            .unwrap_or(0);
        let min_pill_y = if bubble_lines >= 2 {
            ctx.scale.dpf(60.0)
        } else if bubble_lines == 1 {
            ctx.scale.dpf(38.0)
        } else {
            4.0
        };
        let pill_y = (ctx.head_y - ctx.scale.dpf(24.0)).max(min_pill_y);
        if ctx.show_metrics {
            self.draw_top_mini_strip(buf, (cw, ch), ctx.metrics, ctx.settings, pill_y, ctx.scale);
        }
        if let Some(txt) = ctx.bubble {
            let min_bub_bottom = if bubble_lines >= 2 {
                ctx.scale.dpf(56.0)
            } else {
                ctx.scale.dpf(30.0)
            };
            let bub_bottom = if ctx.show_metrics {
                (pill_y - 4.0).max(min_bub_bottom)
            } else {
                ctx.head_y - 2.0
            };
            self.draw_speech_bubble(buf, (cw, ch), txt, (ctx.cx, bub_bottom), ctx.scale);
        }
    }

    fn draw_ghost_alt_ring(
        &self,
        rgba: &mut [u8],
        csize: (u32, u32),
        cx: f32,
        foot_off: i32,
        pet_size: i32,
        scale: DpiScale,
    ) {
        let (w, h) = csize;
        let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) else {
            return;
        };
        let rx = (pet_size as f32 * 0.34).max(22.0);
        let ry = (rx * 0.28).max(7.0);
        let cy = (foot_off - 2) as f32;
        if let Some(path) = ellipse(cx, cy, rx, ry) {
            let mut glow = Paint::default();
            glow.set_color(Color::from_rgba8(ACCENT_TOP[0], ACCENT_TOP[1], ACCENT_TOP[2], 95));
            glow.anti_alias = true;
            let st_glow = Stroke {
                width: scale.dpf(3.2),
                ..Default::default()
            };
            pm.stroke_path(&path, &glow, &st_glow, Transform::identity(), None);

            let mut ring = Paint::default();
            ring.set_color(Color::from_rgba8(FOCUS_RING[0], FOCUS_RING[1], FOCUS_RING[2], 225));
            ring.anti_alias = true;
            let st_ring = Stroke {
                width: scale.dpf(1.5),
                ..Default::default()
            };
            pm.stroke_path(&path, &ring, &st_ring, Transform::identity(), None);
        }
    }

    pub fn draw_ground_shadow(
        &self,
        rgba: &mut [u8],
        csize: (u32, u32),
        cx: f32,
        foot_y: f32,
        pet_size: f32,
        altitude: f32,
    ) {
        if altitude > 110.0 {
            return;
        }
        let (w, h) = csize;
        let factor = (1.0 - altitude / 110.0).clamp(0.0, 1.0);
        let rx = (pet_size * 0.27 * (0.55 + 0.45 * factor)).max(12.0);
        let ry = (rx * 0.24).max(4.0);
        let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) else { return };

        for (scale, alpha) in [(1.0f32, 0.14f32 * factor), (0.68f32, 0.22f32 * factor)] {
            if let Some(path) = ellipse(cx, foot_y, rx * scale, ry * scale) {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(0, 0, 0, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8));
                paint.anti_alias = true;
                pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }

    pub fn draw_speech_bubble(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        text: &str,
        anchor: (f32, f32),
        scale: DpiScale,
    ) {
        let (w, h) = csize;
        let (anchor_x, bottom_y) = anchor;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        self.ensure_fonts(scale);
        let max_box_w = (w as i32 - scale.dp(12)).max(scale.dp(120));
        let pad_x = scale.dp(12);
        let max_line_w = max_box_w - pad_x * 2;
        let lines = wrap_bubble_lines(&self.mask, self.font_bubble, trimmed, max_line_w);
        if lines.is_empty() {
            return;
        }

        let mut max_lw = 0i32;
        let mut line_h = 0i32;
        let mut line_widths = Vec::with_capacity(lines.len());
        for line in &lines {
            let (lw, lh) = self.mask.measure_wide(self.font_bubble, &to_wide(line));
            max_lw = max_lw.max(lw);
            line_h = line_h.max(lh);
            line_widths.push(lw);
        }
        let line_gap = scale.dp(2);
        let total_text_h = if lines.len() >= 2 {
            line_h * 2 + line_gap
        } else {
            line_h
        };

        let bw = (max_lw + pad_x * 2).clamp(scale.dp(64), max_box_w) as f32;
        let bh = (total_text_h + scale.dp(12)).max(scale.dp(26)) as f32;
        let bx = (anchor_x - bw * 0.5).clamp(6.0, (w as f32 - bw - 6.0).max(6.0));
        let tail_h = scale.dpf(6.0);
        let max_by = (h as f32 - bh - tail_h - 4.0).max(4.0);
        let by = (bottom_y - bh - tail_h).clamp(4.0, max_by);

        let bubble_bg = [BG_CARD[0], BG_CARD[1], BG_CARD[2], 232];
        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            let r = scale.dpf(12.0).min(bw * 0.5).min(bh * 0.5);
            let k = r * KAPPA;
            let tail_half = scale.dpf(5.5);
            let tip_min = bx + r + tail_half + 1.0;
            let tip_max = bx + bw - r - tail_half - 1.0;
            let tip_x = if tip_min <= tip_max {
                anchor_x.clamp(tip_min, tip_max)
            } else {
                bx + bw * 0.5
            };
            let tail_y = by + bh + tail_h;

            let mut pb = PathBuilder::new();
            pb.move_to(bx + r, by);
            pb.line_to(bx + bw - r, by);
            pb.cubic_to(bx + bw - r + k, by, bx + bw, by + r - k, bx + bw, by + r);
            pb.line_to(bx + bw, by + bh - r);
            pb.cubic_to(
                bx + bw,
                by + bh - r + k,
                bx + bw - r + k,
                by + bh,
                bx + bw - r,
                by + bh,
            );
            pb.line_to(tip_x + tail_half, by + bh);
            pb.line_to(tip_x, tail_y);
            pb.line_to(tip_x - tail_half, by + bh);
            pb.line_to(bx + r, by + bh);
            pb.cubic_to(bx + r - k, by + bh, bx, by + bh - r + k, bx, by + bh - r);
            pb.line_to(bx, by + r);
            pb.cubic_to(bx, by + r - k, bx + r - k, by, bx + r, by);
            pb.close();

            if let Some(path) = pb.finish() {
                let mut fill = Paint::default();
                fill.set_color(Color::from_rgba8(
                    bubble_bg[0],
                    bubble_bg[1],
                    bubble_bg[2],
                    bubble_bg[3],
                ));
                fill.anti_alias = true;
                pm.fill_path(&path, &fill, FillRule::Winding, Transform::identity(), None);

                let mut border = Paint::default();
                border.set_color(Color::from_rgba8(
                    ACCENT_RING[0],
                    ACCENT_RING[1],
                    ACCENT_RING[2],
                    ACCENT_RING[3],
                ));
                border.anti_alias = true;
                let st = Stroke {
                    width: 1.1,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pm.stroke_path(&path, &border, &st, Transform::identity(), None);
            }
        }

        let start_y = by + (bh - total_text_h as f32) * 0.5;
        for (idx, (line, &lw)) in lines.iter().zip(line_widths.iter()).enumerate() {
            let tx = (bx + (bw - lw as f32) * 0.5).round() as i32;
            let ty = (start_y + (idx as f32) * (line_h + line_gap) as f32).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                self.font_bubble,
                line,
                (tx, ty),
                INK_PRIMARY,
            );
        }
    }

    pub fn draw_top_mini_strip(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        top_y: f32,
        scale: DpiScale,
    ) {
        let (w, h) = csize;
        let mut parts: Vec<String> = Vec::new();
        if settings.show_desktop_quota_ring {
            if let Some(q) = metrics.quota_pct {
                parts.push(format!("{} {:.0}%", metrics.quota_label, q));
            }
        }
        if settings.show_desktop_ctx_ring {
            if let Some(c) = metrics.ctx_pct {
                parts.push(format!("{} {:.0}%", metrics.ctx_cap_label, c));
            }
        }
        if settings.show_desktop_cache_ring {
            if let Some(ch) = metrics.cache_pct {
                parts.push(format!("CACHE {:.0}%", ch));
            }
        }
        if parts.is_empty() {
            return;
        }
        let line = parts.join(" · ");
        let (tw, th) = self.mask.measure_wide(self.font_mono_sm, &to_wide(&line));
        let bw = ((tw + scale.dp(16)) as f32).min(w as f32 - 12.0);
        let bh = (th + scale.dp(8)).max(scale.dp(20)) as f32;
        let bx = ((w as f32) - bw) * 0.5;
        let by = top_y.clamp(2.0, (h as f32) - bh - 4.0);

        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            fill_rr_border(
                &mut pm,
                (bx, by, bw, bh),
                scale.dpf(9.0),
                [BG_CARD[0], BG_CARD[1], BG_CARD[2], 216],
                BORDER_INSET,
            );
        }
        let tx = (bx + (bw - tw as f32) * 0.5).round() as i32;
        let ty = (by + (bh - th as f32) * 0.5).round() as i32;
        self.mask.draw_text(
            rgba,
            (w as usize, h as usize),
            self.font_mono_sm,
            &line,
            (tx, ty),
            INK_PRIMARY,
        );
    }

    pub fn draw_right_metrics_card(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        anchor: (f32, f32),
        scale: DpiScale,
    ) {
        let (left_x, center_y) = anchor;
        let rows = collect_right_metric_rows(metrics, settings);
        if rows.is_empty() {
            return;
        }

        let (w, h) = csize;
        let lbl_font = self.font_strip;
        let val_font = self.font_mono_sm;
        let line_h = scale.dpf(15.0);
        let pad_x = scale.dpf(8.0);
        let pad_y = scale.dpf(6.0);
        let mut max_lbl_w = 0i32;
        let mut max_val_w = 0i32;
        for r in &rows {
            let (lw, _) = self.mask.measure_wide(lbl_font, &to_wide(&r.lbl));
            let (vw, _) = self.mask.measure_wide(val_font, &to_wide(&r.val));
            max_lbl_w = max_lbl_w.max(lw);
            max_val_w = max_val_w.max(vw);
        }
        let bw = (pad_x * 2.0 + scale.dpf(9.0) + max_lbl_w as f32 + scale.dpf(6.0) + max_val_w as f32)
            .min(w as f32 * 0.42);
        let bh = pad_y * 2.0 + rows.len() as f32 * line_h;
        let bx = left_x.clamp(4.0, (w as f32 - bw - 4.0).max(4.0));
        let by = (center_y - bh * 0.5).clamp(4.0, (h as f32 - bh - 4.0).max(4.0));

        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            fill_rr_border(
                &mut pm,
                (bx, by, bw, bh),
                scale.dpf(8.0),
                [BG_CARD[0], BG_CARD[1], BG_CARD[2], 220],
                BORDER_INSET,
            );
            for (i, r) in rows.iter().enumerate() {
                let ry = by + pad_y + (i as f32 + 0.5) * line_h;
                fill_circle(&mut pm, bx + pad_x + 2.5, ry, scale.dpf(2.3), [r.dot[0], r.dot[1], r.dot[2], 235]);
            }
        }

        for (i, r) in rows.iter().enumerate() {
            let ty = (by + pad_y + (i as f32) * line_h + 1.0).round() as i32;
            let lx = (bx + pad_x + scale.dpf(8.0)).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                lbl_font,
                &r.lbl,
                (lx, ty),
                [INK_SECONDARY[0], INK_SECONDARY[1], INK_SECONDARY[2], 240],
            );
            let (vw, _) = self.mask.measure_wide(val_font, &to_wide(&r.val));
            let vx = (bx + bw - pad_x - vw as f32).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                val_font,
                &r.val,
                (vx, ty),
                [INK_PRIMARY[0], INK_PRIMARY[1], INK_PRIMARY[2], 252],
            );
        }
    }

    pub fn draw_bottom_rings(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        center_y: f32,
        scale: DpiScale,
    ) {
        let (w, h) = csize;
        let items = collect_bottom_ring_items(metrics, settings);
        if items.is_empty() {
            return;
        }

        let r = scale.dpf(24.0);
        let gap = scale.dpf(10.0);
        let total_w = items.len() as f32 * (r * 2.0) + (items.len().saturating_sub(1) as f32) * gap;
        let start_x = ((w as f32) - total_w) * 0.5 + r;

        for (i, item) in items.iter().enumerate() {
            let cx = start_x + (i as f32) * (r * 2.0 + gap);
            self.draw_single_ring(rgba, (w, h), (cx, center_y), r, item, scale);
        }
    }

    fn draw_single_ring(
        &mut self,
        rgba: &mut [u8],
        size: (u32, u32),
        center: (f32, f32),
        r: f32,
        item: &RingItem,
        scale: DpiScale,
    ) {
        let (w, h) = size;
        let (cx, cy) = center;
        paint_ring_arcs(rgba, (w, h), (cx, cy), r, item, scale);

        let val_txt = format!("{:.0}%", item.pct);
        let (vw, vh) = self.mask.measure_wide(self.font_ring_val, &to_wide(&val_txt));
        self.mask.draw_text(
            rgba,
            (w as usize, h as usize),
            self.font_ring_val,
            &val_txt,
            (
                (cx - vw as f32 * 0.5).round() as i32,
                (cy - vh as f32 * 0.72).round() as i32,
            ),
            INK_PRIMARY,
        );

        let (lw, _lh) = self.mask.measure_wide(self.font_ring_lbl, &to_wide(&item.label));
        self.mask.draw_text(
            rgba,
            (w as usize, h as usize),
            self.font_ring_lbl,
            &item.label,
            (
                (cx - lw as f32 * 0.5).round() as i32,
                (cy + 3.0).round() as i32,
            ),
            [INK_MUTED[0], INK_MUTED[1], INK_MUTED[2], 235],
        );
    }

    pub fn draw_particles(&self, rgba: &mut [u8], w: u32, h: u32, particles: &[ReactionParticle]) {
        crate::ui::particles::draw_reaction_particles(rgba, (w as usize, h as usize), particles);
    }
}

pub fn wrap_bubble_lines(
    mask: &GdiTextMask,
    font: HFONT,
    text: &str,
    max_line_w: i32,
) -> Vec<String> {
    wrap_bubble_lines_measured(
        text,
        max_line_w,
        |s| mask.measure_wide(font, &to_wide(s)).0,
        |s, mw| mask.truncate(font, s, mw),
    )
}

fn wrap_bubble_lines_measured<M, T>(
    text: &str,
    max_line_w: i32,
    mut measure_w: M,
    mut truncate: T,
) -> Vec<String>
where
    M: FnMut(&str) -> i32,
    T: FnMut(&str, i32) -> String,
{
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let joined = words.join(" ");
    if measure_w(&joined) <= max_line_w {
        return vec![joined];
    }
    if words.len() == 1 {
        return vec![truncate(&joined, max_line_w)];
    }

    let mut best_balanced: Option<(usize, i32, String, String)> = None;
    let mut longest_fit_idx: Option<usize> = None;

    for i in 1..words.len() {
        let l1 = words[..i].join(" ");
        let w1 = measure_w(&l1);
        if w1 > max_line_w {
            break;
        }
        longest_fit_idx = Some(i);
        let l2 = words[i..].join(" ");
        let w2 = measure_w(&l2);
        if w2 <= max_line_w {
            let diff = (w1 - w2).abs();
            let replace = match &best_balanced {
                Some((_, best_diff, _, _)) => diff < *best_diff,
                None => true,
            };
            if replace {
                best_balanced = Some((i, diff, l1, l2));
            }
        }
    }

    if let Some((_, _, l1, l2)) = best_balanced {
        return vec![l1, l2];
    }

    if let Some(idx) = longest_fit_idx {
        let l1 = words[..idx].join(" ");
        let l2 = truncate(&words[idx..].join(" "), max_line_w);
        return vec![l1, l2];
    }

    let l1 = truncate(words[0], max_line_w);
    let l2 = truncate(&words[1..].join(" "), max_line_w);
    vec![l1, l2]
}

struct RightMetricRow {
    lbl: String,
    val: String,
    dot: [u8; 3],
}

struct RingItem {
    pct: f32,
    label: String,
    color: [u8; 3],
}

fn pct_color_3(v: f32, hi: f32, mid: f32, c_hi: [u8; 3], c_mid: [u8; 3], c_lo: [u8; 3]) -> [u8; 3] {
    if v >= hi {
        c_hi
    } else if v >= mid {
        c_mid
    } else {
        c_lo
    }
}

fn ctx_color_rgb(ctx_color: &str, default_rgb: [u8; 3]) -> [u8; 3] {
    match ctx_color {
        "red" => [DANGER_BAR[0], DANGER_BAR[1], DANGER_BAR[2]],
        "yellow" | "amber" => [WARN_FG[0], WARN_FG[1], WARN_FG[2]],
        _ => default_rgb,
    }
}

fn right_quota_row(metrics: &SnapshotMetrics, settings: &PetSettings) -> Option<RightMetricRow> {
    if !settings.show_desktop_quota_ring {
        return None;
    }
    let q = metrics.quota_pct?;
    let lbl = if metrics.quota_label.is_empty() { "5H" } else { &metrics.quota_label };
    Some(RightMetricRow {
        lbl: lbl.into(),
        val: format!("{:.0}%", q.clamp(0.0, 100.0)),
        dot: pct_color_3(
            q,
            50.0,
            20.0,
            [OK_BAR[0], OK_BAR[1], OK_BAR[2]],
            [WARN_FG[0], WARN_FG[1], WARN_FG[2]],
            [DANGER_BAR[0], DANGER_BAR[1], DANGER_BAR[2]],
        ),
    })
}

fn right_ctx_row(metrics: &SnapshotMetrics, settings: &PetSettings) -> Option<RightMetricRow> {
    if !settings.show_desktop_ctx_ring {
        return None;
    }
    let c = metrics.ctx_pct?;
    let lbl = if metrics.ctx_cap_label.is_empty() { "CTX" } else { &metrics.ctx_cap_label };
    Some(RightMetricRow {
        lbl: lbl.into(),
        val: format!("{:.0}%", c.clamp(0.0, 100.0)),
        dot: ctx_color_rgb(metrics.ctx_color.as_str(), [FOCUS_RING[0], FOCUS_RING[1], FOCUS_RING[2]]),
    })
}

fn right_cache_row(metrics: &SnapshotMetrics, settings: &PetSettings) -> Option<RightMetricRow> {
    if !settings.show_desktop_cache_ring {
        return None;
    }
    let ch = metrics.cache_pct?;
    Some(RightMetricRow {
        lbl: "CAC".into(),
        val: format!("{:.0}%", ch.clamp(0.0, 100.0)),
        dot: pct_color_3(
            ch,
            75.0,
            40.0,
            [OK_BAR[0], OK_BAR[1], OK_BAR[2]],
            [WARN_FG[0], WARN_FG[1], WARN_FG[2]],
            [RARITY_LOW[0], RARITY_LOW[1], RARITY_LOW[2]],
        ),
    })
}

fn collect_right_metric_rows(metrics: &SnapshotMetrics, settings: &PetSettings) -> Vec<RightMetricRow> {
    [
        right_quota_row(metrics, settings),
        right_ctx_row(metrics, settings),
        right_cache_row(metrics, settings),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn ring_quota_item(metrics: &SnapshotMetrics, settings: &PetSettings) -> Option<RingItem> {
    if !settings.show_desktop_quota_ring {
        return None;
    }
    let q = metrics.quota_pct?;
    let label = if metrics.quota_label.is_empty() { "5H" } else { &metrics.quota_label };
    Some(RingItem {
        pct: q.clamp(0.0, 100.0),
        label: label.into(),
        color: pct_color_3(
            q,
            50.0,
            20.0,
            [OK_BAR[0], OK_BAR[1], OK_BAR[2]],
            [WARN_FG[0], WARN_FG[1], WARN_FG[2]],
            [DANGER_BAR[0], DANGER_BAR[1], DANGER_BAR[2]],
        ),
    })
}

fn ring_ctx_item(metrics: &SnapshotMetrics, settings: &PetSettings) -> Option<RingItem> {
    if !settings.show_desktop_ctx_ring {
        return None;
    }
    let c = metrics.ctx_pct?;
    let label = if metrics.ctx_cap_label.is_empty() { "CTX" } else { &metrics.ctx_cap_label };
    Some(RingItem {
        pct: c.clamp(0.0, 100.0),
        label: label.into(),
        color: ctx_color_rgb(metrics.ctx_color.as_str(), [OK_BAR[0], OK_BAR[1], OK_BAR[2]]),
    })
}

fn ring_cache_item(metrics: &SnapshotMetrics, settings: &PetSettings) -> Option<RingItem> {
    if !settings.show_desktop_cache_ring {
        return None;
    }
    let ch = metrics.cache_pct?;
    Some(RingItem {
        pct: ch.clamp(0.0, 100.0),
        label: "CACHE".into(),
        color: pct_color_3(
            ch,
            75.0,
            40.0,
            [OK_BAR[0], OK_BAR[1], OK_BAR[2]],
            [WARN_FG[0], WARN_FG[1], WARN_FG[2]],
            [RARITY_LOW[0], RARITY_LOW[1], RARITY_LOW[2]],
        ),
    })
}

fn collect_bottom_ring_items(metrics: &SnapshotMetrics, settings: &PetSettings) -> Vec<RingItem> {
    [
        ring_quota_item(metrics, settings),
        ring_ctx_item(metrics, settings),
        ring_cache_item(metrics, settings),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn paint_ring_arcs(
    rgba: &mut [u8],
    csize: (u32, u32),
    center: (f32, f32),
    r: f32,
    item: &RingItem,
    scale: DpiScale,
) {
    let (w, h) = csize;
    let (cx, cy) = center;
    let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) else {
        return;
    };
    fill_circle(&mut pm, cx, cy, r + scale.dpf(2.0), [BG_RAIL[0], BG_RAIL[1], BG_RAIL[2], 224]);
    if let Some(tr) = circle(cx, cy, r - scale.dpf(2.5)) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(INK_MUTED[0], INK_MUTED[1], INK_MUTED[2], 90));
        p.anti_alias = true;
        let st = Stroke { width: scale.dpf(3.6), ..Default::default() };
        pm.stroke_path(&tr, &p, &st, Transform::identity(), None);
    }
    if item.pct <= 0.5 {
        return;
    }
    if let Some(arc_p) = arc(cx, cy, r - scale.dpf(2.5), -90.0, (item.pct / 100.0) * 360.0) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(item.color[0], item.color[1], item.color[2], 245));
        p.anti_alias = true;
        let st = Stroke {
            width: scale.dpf(3.8),
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(&arc_p, &p, &st, Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hud_cache_fp_detects_state_changes() {
        let settings = PetSettings::default();
        let metrics = SnapshotMetrics {
            quota_label: "Gem".into(),
            quota_pct: Some(80.0),
            ..Default::default()
        };

        let ctx1 = HudRenderCtx {
            csize: (220, 240),
            cx: 110.0,
            head_y: 80.0,
            foot_off: 200,
            pet_size: 152,
            standing_on_bar: false,
            show_metrics: true,
            scale: DpiScale::DEFAULT,
            ghost_alt_ring: false,
            bubble: Some("hi"),
            metrics: &metrics,
            settings: &settings,
        };
        let fp1 = compute_hud_cache_fp(&ctx1);
        assert_eq!(fp1, compute_hud_cache_fp(&ctx1));

        let ctx_bub = HudRenderCtx { bubble: Some("bye"), ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_bub));

        let ctx_alt = HudRenderCtx { ghost_alt_ring: true, ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_alt));

        let ctx_dpi = HudRenderCtx { scale: DpiScale(1.5), ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_dpi));

        let mut metrics2 = metrics.clone();
        metrics2.quota_pct = Some(79.0);
        let ctx_q = HudRenderCtx { metrics: &metrics2, ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_q));
    }

    #[test]
    fn test_wrap_bubble_lines_balanced_and_truncated() {
        let measure = |s: &str| (s.chars().count() as i32) * 8;
        let trunc = |s: &str, mw: i32| {
            let max_chars = ((mw / 8) - 3).max(1) as usize;
            let taken: String = s.chars().take(max_chars).collect();
            format!("{taken}...")
        };

        assert!(wrap_bubble_lines_measured("   ", 120, measure, trunc).is_empty());

        let short = wrap_bubble_lines_measured("Hello Doctor", 120, measure, trunc);
        assert_eq!(short, vec!["Hello Doctor"]);

        // 4 words -> balanced 2+2 instead of 3+1
        let balanced = wrap_bubble_lines_measured("one two three four", 96, measure, trunc);
        assert_eq!(balanced, vec!["one two", "three four"]);

        // Overflow on line 2 truncates with "..."
        let overflow = wrap_bubble_lines_measured(
            "alpha beta gamma delta epsilon zeta eta",
            96,
            measure,
            trunc,
        );
        assert_eq!(overflow.len(), 2);
        assert!(overflow[1].ends_with("..."));
    }
}
