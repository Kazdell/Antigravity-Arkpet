use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};

use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::platform::gfx::{
    arc, blit_rgba_premul, circle, ellipse, fill_circle, fill_rr, fill_rr_border, make_font,
    stroke_rr, to_wide, GdiTextMask,
};
use crate::ui::theme::{ACCENT_RING, BG_CARD, INK_MUTED, INK_PRIMARY, INK_SECONDARY, WARN_FG};

fn compute_hud_cache_fp(ctx: &HudRenderCtx<'_>) -> u64 {
    let mut h = DefaultHasher::new();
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
    pub bubble: Option<&'a str>,
    pub metrics: &'a SnapshotMetrics,
    pub settings: &'a PetSettings,
}

pub struct HudRenderer {
    mask: GdiTextMask,
    font_bubble: HFONT,
    font_strip: HFONT,
    font_ring_val: HFONT,
    font_ring_lbl: HFONT,
    font_heart: HFONT,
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
        unsafe {
            for f in [
                self.font_bubble,
                self.font_strip,
                self.font_ring_val,
                self.font_ring_lbl,
                self.font_heart,
            ] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
    }
}

impl HudRenderer {
    pub fn new() -> Self {
        Self {
            mask: GdiTextMask::new(420, 44),
            font_bubble: make_font(13, false),
            font_strip: make_font(11, true),
            font_ring_val: make_font(13, true),
            font_ring_lbl: make_font(9, true),
            font_heart: make_font(16, true),
            cached_fp: None,
            cached_w: 0,
            cached_h: 0,
            cached_rgba: Vec::new(),
            cached_has_pixels: false,
        }
    }

    pub fn draw_hud_cached(&mut self, canvas_rgba: &mut [u8], ctx: &HudRenderCtx<'_>) {
        let (cw, ch) = ctx.csize;
        let fp = compute_hud_cache_fp(ctx);

        if self.cached_fp != Some(fp) || self.cached_w != cw || self.cached_h != ch {
            let need_len = (cw as usize) * (ch as usize) * 4;
            let mut buf = std::mem::take(&mut self.cached_rgba);
            buf.resize(need_len, 0);
            buf.fill(0);
            self.cached_has_pixels = ctx.show_metrics || ctx.bubble.is_some();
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
        let hud_style = ctx.settings.desktop_hud_style.as_str();
        if ctx.show_metrics && hud_style == "right" {
            if let Some(txt) = ctx.bubble {
                self.draw_speech_bubble(buf, cw, ch, txt, ctx.cx, ctx.head_y - 2.0);
            }
            let right_x = ctx.cx + (ctx.pet_size as f32) * 0.42;
            let mid_y = (ctx.head_y + (ctx.foot_off as f32 - ctx.head_y) * 0.45).max(34.0);
            self.draw_right_metrics_card(buf, (cw, ch), ctx.metrics, ctx.settings, right_x, mid_y);
            return;
        }
        if ctx.show_metrics && hud_style == "rings" && !ctx.standing_on_bar {
            if let Some(txt) = ctx.bubble {
                self.draw_speech_bubble(buf, cw, ch, txt, ctx.cx, ctx.head_y - 2.0);
            }
            self.draw_bottom_rings(buf, cw, ch, ctx.metrics, ctx.settings, (ctx.foot_off + 36) as f32);
            return;
        }
        let min_pill_y = if ctx.bubble.is_some() { 38.0 } else { 4.0 };
        let pill_y = (ctx.head_y - 24.0).max(min_pill_y);
        if ctx.show_metrics {
            self.draw_top_mini_strip(buf, cw, ch, ctx.metrics, ctx.settings, pill_y);
        }
        if let Some(txt) = ctx.bubble {
            let bub_bottom = if ctx.show_metrics { (pill_y - 4.0).max(30.0) } else { ctx.head_y - 2.0 };
            self.draw_speech_bubble(buf, cw, ch, txt, ctx.cx, bub_bottom);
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
        w: u32,
        h: u32,
        text: &str,
        anchor_x: f32,
        bottom_y: f32,
    ) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let max_box_w = (w as i32 - 12).max(120);
        let pad_x = 12;
        let display = self.mask.truncate(self.font_bubble, trimmed, max_box_w - pad_x * 2);
        let (tw, th) = self.mask.measure_wide(self.font_bubble, &to_wide(&display));
        let bw = (tw + pad_x * 2).clamp(64, max_box_w) as f32;
        let bh = (th + 12).max(26) as f32;
        let bx = (anchor_x - bw * 0.5).clamp(6.0, (w as f32 - bw - 6.0).max(6.0));
        let by = (bottom_y - bh - 6.0).max(4.0);

        let bubble_bg = [BG_CARD[0], BG_CARD[1], BG_CARD[2], 226];
        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            fill_rr(&mut pm, (bx, by, bw, bh), 12.0, bubble_bg);
            stroke_rr(&mut pm, (bx, by, bw, bh), 12.0, 1.1, ACCENT_RING);

            let mut pb = PathBuilder::new();
            let tip_x = anchor_x.clamp(bx + 16.0, bx + bw - 16.0);
            pb.move_to(tip_x - 5.0, by + bh - 0.5);
            pb.line_to(tip_x + 5.0, by + bh - 0.5);
            pb.line_to(tip_x, by + bh + 5.5);
            pb.close();
            if let Some(tri) = pb.finish() {
                let mut fill = Paint::default();
                fill.set_color(Color::from_rgba8(bubble_bg[0], bubble_bg[1], bubble_bg[2], bubble_bg[3]));
                fill.anti_alias = true;
                pm.fill_path(&tri, &fill, FillRule::Winding, Transform::identity(), None);
            }
        }

        let tx = (bx + (bw - tw as f32) * 0.5).round() as i32;
        let ty = (by + (bh - th as f32) * 0.5).round() as i32;
        self.mask.draw_text(
            rgba,
            (w as usize, h as usize),
            self.font_bubble,
            &display,
            (tx, ty),
            INK_PRIMARY,
        );
    }

    pub fn draw_top_mini_strip(
        &mut self,
        rgba: &mut [u8],
        w: u32,
        h: u32,
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        top_y: f32,
    ) {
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
        let (tw, th) = self.mask.measure_wide(self.font_strip, &to_wide(&line));
        let bw = ((tw + 16) as f32).min(w as f32 - 12.0);
        let bh = (th + 8).max(20) as f32;
        let bx = ((w as f32) - bw) * 0.5;
        let by = top_y.clamp(2.0, (h as f32) - bh - 4.0);

        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            fill_rr_border(
                &mut pm,
                (bx, by, bw, bh),
                9.0,
                [15, 20, 32, 198],
                [148, 163, 184, 72],
            );
        }
        let tx = (bx + (bw - tw as f32) * 0.5).round() as i32;
        let ty = (by + (bh - th as f32) * 0.5).round() as i32;
        self.mask.draw_text(
            rgba,
            (w as usize, h as usize),
            self.font_strip,
            &line,
            (tx, ty),
            [206, 216, 228, 245],
        );
    }

    pub fn draw_right_metrics_card(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        left_x: f32,
        center_y: f32,
    ) {
        let rows = collect_right_metric_rows(metrics, settings);
        if rows.is_empty() {
            return;
        }

        let (w, h) = csize;
        let font = self.font_strip;
        let line_h = 15.0f32;
        let pad_x = 8.0f32;
        let pad_y = 6.0f32;
        let mut max_lbl_w = 0i32;
        let mut max_val_w = 0i32;
        for r in &rows {
            let (lw, _) = self.mask.measure_wide(font, &to_wide(&r.lbl));
            let (vw, _) = self.mask.measure_wide(font, &to_wide(&r.val));
            max_lbl_w = max_lbl_w.max(lw);
            max_val_w = max_val_w.max(vw);
        }
        let bw = (pad_x * 2.0 + 9.0 + max_lbl_w as f32 + 6.0 + max_val_w as f32).min(w as f32 * 0.42);
        let bh = pad_y * 2.0 + rows.len() as f32 * line_h;
        let bx = left_x.clamp(4.0, (w as f32 - bw - 4.0).max(4.0));
        let by = (center_y - bh * 0.5).clamp(4.0, (h as f32 - bh - 4.0).max(4.0));

        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            fill_rr_border(
                &mut pm,
                (bx, by, bw, bh),
                8.0,
                [15, 20, 32, 204],
                [148, 163, 184, 72],
            );
            for (i, r) in rows.iter().enumerate() {
                let ry = by + pad_y + (i as f32 + 0.5) * line_h;
                fill_circle(&mut pm, bx + pad_x + 2.5, ry, 2.3, [r.dot[0], r.dot[1], r.dot[2], 235]);
            }
        }

        for (i, r) in rows.iter().enumerate() {
            let ty = (by + pad_y + (i as f32) * line_h + 1.0).round() as i32;
            let lx = (bx + pad_x + 8.0).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                font,
                &r.lbl,
                (lx, ty),
                [INK_SECONDARY[0], INK_SECONDARY[1], INK_SECONDARY[2], 240],
            );
            let (vw, _) = self.mask.measure_wide(font, &to_wide(&r.val));
            let vx = (bx + bw - pad_x - vw as f32).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                font,
                &r.val,
                (vx, ty),
                [INK_PRIMARY[0], INK_PRIMARY[1], INK_PRIMARY[2], 252],
            );
        }
    }

    pub fn draw_bottom_rings(
        &mut self,
        rgba: &mut [u8],
        w: u32,
        h: u32,
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        center_y: f32,
    ) {
        let items = collect_bottom_ring_items(metrics, settings);
        if items.is_empty() {
            return;
        }

        let r = 24.0f32;
        let gap = 10.0f32;
        let total_w = items.len() as f32 * (r * 2.0) + (items.len().saturating_sub(1) as f32) * gap;
        let start_x = ((w as f32) - total_w) * 0.5 + r;

        for (i, item) in items.iter().enumerate() {
            let cx = start_x + (i as f32) * (r * 2.0 + gap);
            self.draw_single_ring(rgba, (w, h), cx, center_y, r, item);
        }
    }

    fn draw_single_ring(
        &mut self,
        rgba: &mut [u8],
        size: (u32, u32),
        cx: f32,
        cy: f32,
        r: f32,
        item: &RingItem,
    ) {
        let (w, h) = size;
        paint_ring_arcs(rgba, w, h, cx, cy, r, item);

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

    pub fn draw_hearts(&mut self, rgba: &mut [u8], w: u32, h: u32, hearts: &[(f32, f32, f32)]) {
        let f = self.font_heart;
        for &(hx, hy, alpha) in hearts {
            if alpha <= 0.02 {
                continue;
            }
            let a = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                f,
                "♥",
                ((hx - 6.0) as i32, (hy - 12.0) as i32),
                [244, 114, 182, a],
            );
        }
    }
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
        "red" => [248, 113, 113],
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
        dot: pct_color_3(q, 50.0, 20.0, [74, 222, 128], [250, 204, 21], [248, 113, 113]),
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
        dot: ctx_color_rgb(metrics.ctx_color.as_str(), [96, 165, 250]),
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
        dot: pct_color_3(ch, 75.0, 40.0, [45, 212, 191], [250, 204, 21], [148, 163, 184]),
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
        color: pct_color_3(q, 50.0, 20.0, [52, 211, 153], [250, 204, 21], [248, 113, 113]),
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
        color: ctx_color_rgb(metrics.ctx_color.as_str(), [52, 211, 153]),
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
        color: pct_color_3(ch, 75.0, 40.0, [52, 211, 153], [250, 204, 21], [148, 163, 184]),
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

fn paint_ring_arcs(rgba: &mut [u8], w: u32, h: u32, cx: f32, cy: f32, r: f32, item: &RingItem) {
    let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) else {
        return;
    };
    fill_circle(&mut pm, cx, cy, r + 2.0, [15, 20, 30, 218]);
    if let Some(tr) = circle(cx, cy, r - 2.5) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(51, 65, 85, 160));
        p.anti_alias = true;
        let st = Stroke { width: 3.6, ..Default::default() };
        pm.stroke_path(&tr, &p, &st, Transform::identity(), None);
    }
    if item.pct <= 0.5 {
        return;
    }
    if let Some(arc_p) = arc(cx, cy, r - 2.5, -90.0, (item.pct / 100.0) * 360.0) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(item.color[0], item.color[1], item.color[2], 245));
        p.anti_alias = true;
        let st = Stroke {
            width: 3.8,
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
            bubble: Some("hi"),
            metrics: &metrics,
            settings: &settings,
        };
        let fp1 = compute_hud_cache_fp(&ctx1);
        assert_eq!(fp1, compute_hud_cache_fp(&ctx1));

        let ctx_bub = HudRenderCtx { bubble: Some("bye"), ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_bub));

        let mut metrics2 = metrics.clone();
        metrics2.quota_pct = Some(79.0);
        let ctx_q = HudRenderCtx { metrics: &metrics2, ..ctx1 };
        assert_ne!(fp1, compute_hud_cache_fp(&ctx_q));
    }
}
