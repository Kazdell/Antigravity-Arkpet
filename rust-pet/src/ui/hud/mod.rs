use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};

use crate::core::persona::ReactionParticle;
use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::platform::gfx::{
    arc, blit_rgba_premul_clipped, circle, compute_alpha_bbox, ellipse, fill_circle,
    fill_rr_border, make_role_font, to_wide, FontRole, GdiTextMask, RectI, KAPPA,
};
use crate::ui::theme::{CatppuccinFlavor, DpiScale, ThemePalette, UiAccent};

fn compute_hud_cache_fp(ctx: &HudRenderCtx<'_>, pomodoro_ring: Option<(f32, bool)>) -> u64 {
    let mut h = DefaultHasher::new();
    ctx.scale.0.to_bits().hash(&mut h);
    ctx.ghost_alt_ring.hash(&mut h);
    ctx.settings.ui_theme.hash(&mut h);
    ctx.settings.ui_accent.hash(&mut h);
    ctx.settings.desktop_hud_style.hash(&mut h);
    ctx.show_metrics.hash(&mut h);
    ctx.settings.show_desktop_quota_ring.hash(&mut h);
    ctx.settings.show_desktop_ctx_ring.hash(&mut h);
    ctx.settings.show_desktop_cache_ring.hash(&mut h);
    ctx.standing_on_bar.hash(&mut h);
    ctx.pet_size.hash(&mut h);
    ctx.csize.hash(&mut h);
    if ctx.desktop_badge.is_some() {
        (ctx.head_y.round() as i32).hash(&mut h);
    }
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
    ctx.desktop_badge.map(|(s, n)| (s as u8, n)).hash(&mut h);
    pomodoro_ring.map(|(r, f)| ((r.clamp(0.0, 1.0) * 100.0).round() as i32, f)).hash(&mut h);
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
    pub desktop_badge: Option<(crate::core::desktop_control::SessionState, u64)>,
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
    cached_bounds: Option<RectI>,
    pomodoro_ring: Option<(f32, bool)>,
    palette: ThemePalette,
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
            font_ring_lbl: make_role_font(FontRole::Text, scale.dp(10), true),
            cached_fp: None,
            cached_w: 0,
            cached_h: 0,
            cached_rgba: Vec::new(),
            cached_has_pixels: false,
            cached_bounds: None,
            pomodoro_ring: None,
            palette: ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve),
        }
    }

    /// Updates pure-data Pomodoro ring snapshot `(ratio 0.0..=1.0, is_focus)`.
    pub fn set_pomodoro_ring(&mut self, ring: Option<(f32, bool)>) {
        self.pomodoro_ring = ring.map(|(r, f)| (r.clamp(0.0, 1.0), f));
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
        self.font_ring_lbl = make_role_font(FontRole::Text, scale.dp(10), true);
        self.cached_fp = None;
    }

    pub fn draw_hud_cached(&mut self, canvas_rgba: &mut [u8], ctx: &HudRenderCtx<'_>) {
        self.ensure_fonts(ctx.scale);
        self.palette = ThemePalette::for_theme(ctx.settings.ui_theme, ctx.settings.ui_accent);
        let (cw, ch) = ctx.csize;
        let fp = compute_hud_cache_fp(ctx, self.pomodoro_ring);

        if self.cached_fp != Some(fp) || self.cached_w != cw || self.cached_h != ch {
            let need_len = (cw as usize) * (ch as usize) * 4;
            let mut buf = std::mem::take(&mut self.cached_rgba);
            buf.resize(need_len, 0);
            buf.fill(0);
            self.cached_has_pixels = ctx.show_metrics || ctx.bubble.is_some() || ctx.ghost_alt_ring || ctx.desktop_badge.is_some() || self.pomodoro_ring.is_some();
            if self.cached_has_pixels {
                self.render_hud_to_buf(&mut buf, ctx);
                self.cached_bounds = compute_alpha_bbox(&buf, cw as usize, ch as usize);
            } else {
                self.cached_bounds = None;
            }
            self.cached_rgba = buf;
            self.cached_fp = Some(fp);
            self.cached_w = cw;
            self.cached_h = ch;
        }

        if let Some(bounds) = self.cached_bounds {
            blit_rgba_premul_clipped(
                canvas_rgba,
                (cw as usize, ch as usize),
                &self.cached_rgba,
                (cw as usize, ch as usize),
                (0, 0),
                bounds,
            );
        }
    }

    pub fn cached_dirty_rect(&self) -> Option<RectI> {
        self.cached_bounds
    }

    fn render_hud_to_buf(&mut self, buf: &mut [u8], ctx: &HudRenderCtx<'_>) {
        self.render_hud_main(buf, ctx);
        if let Some((st, n)) = ctx.desktop_badge {
            self.draw_prts_badge(buf, ctx, st, n);
        }
    }

    fn render_hud_main(&mut self, buf: &mut [u8], ctx: &HudRenderCtx<'_>) {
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
            if let Some((ratio, is_focus)) = self.pomodoro_ring {
                let r = ctx.scale.dpf(18.0);
                let lx = (ctx.cx - (ctx.pet_size as f32) * 0.42).clamp(r + 6.0, (cw as f32 - r - 6.0).max(r + 6.0));
                let mut surf = rings::RingSurface { rgba: buf, size: (cw, ch), scale: ctx.scale };
                self.draw_pomodoro_ring(&mut surf, (lx, mid_y), r, ratio, is_focus);
            }
            return;
        }
        if ctx.show_metrics && hud_style == "rings" && !ctx.standing_on_bar {
            if let Some(txt) = ctx.bubble {
                self.draw_speech_bubble(buf, (cw, ch), txt, (ctx.cx, ctx.head_y - 2.0), ctx.scale);
            }
            let mut surf = rings::RingSurface { rgba: buf, size: (cw, ch), scale: ctx.scale };
            self.draw_bottom_rings(&mut surf, ctx.metrics, ctx.settings, self.pomodoro_ring, (ctx.foot_off + ctx.scale.dp(36)) as f32);
            return;
        }
        let bubble_lines = ctx
            .bubble
            .map(|txt| {
                let max_line_w = bubble::bubble_max_box_w(cw, ctx.scale) - ctx.scale.dp(24);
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
        if let Some((ratio, is_focus)) = self.pomodoro_ring {
            let r = ctx.scale.dpf(18.0);
            let rx = (ctx.cx + (ctx.pet_size as f32) * 0.40).clamp(r + 6.0, (cw as f32 - r - 6.0).max(r + 6.0));
            let ry = (ctx.head_y + (ctx.foot_off as f32 - ctx.head_y) * 0.35).clamp(r + 6.0, (ch as f32 - r - 6.0).max(r + 6.0));
            let mut surf = rings::RingSurface { rgba: buf, size: (cw, ch), scale: ctx.scale };
            self.draw_pomodoro_ring(&mut surf, (rx, ry), r, ratio, is_focus);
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
            let p = self.palette;
            let mut glow = Paint::default();
            glow.set_color(Color::from_rgba8(p.accent[0], p.accent[1], p.accent[2], 95));
            glow.anti_alias = true;
            let st_glow = Stroke {
                width: scale.dpf(3.2),
                ..Default::default()
            };
            pm.stroke_path(&path, &glow, &st_glow, Transform::identity(), None);

            let mut ring = Paint::default();
            ring.set_color(Color::from_rgba8(p.focus_ring[0], p.focus_ring[1], p.focus_ring[2], 225));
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

        let p = ThemePalette::for_theme(settings.ui_theme, settings.ui_accent);
        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            fill_rr_border(
                &mut pm,
                (bx, by, bw, bh),
                scale.dpf(9.0),
                [p.bg_mantle[0], p.bg_mantle[1], p.bg_mantle[2], 216],
                p.border_subtle,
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
            p.ink_primary,
        );
    }

    
pub fn draw_particles(&self, rgba: &mut [u8], w: u32, h: u32, particles: &[ReactionParticle]) {
        crate::ui::particles::draw_reaction_particles(rgba, (w as usize, h as usize), particles);
    }
}

mod bubble;
mod rings;
pub use bubble::wrap_bubble_lines;
#[cfg(test)]
use bubble::wrap_bubble_lines_measured;

#[cfg(test)]
mod tests;
