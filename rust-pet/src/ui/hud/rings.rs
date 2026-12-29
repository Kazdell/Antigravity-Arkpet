use super::*;

pub(super) struct RingSurface<'a> {
    pub rgba: &'a mut [u8],
    pub size: (u32, u32),
    pub scale: DpiScale,
}

impl HudRenderer {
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
        let p = ThemePalette::for_theme(settings.ui_theme, settings.ui_accent);
        let rows = collect_right_metric_rows(metrics, settings, &p);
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
                scale.dpf(crate::ui::theme::RAD_CARD),
                [p.bg_mantle[0], p.bg_mantle[1], p.bg_mantle[2], 238],
                p.border_control,
            );
            crate::platform::gfx::fill_rr(
                &mut pm,
                (bx, by + scale.dpf(5.0), scale.dpf(2.0), (bh - scale.dpf(10.0)).max(6.0)),
                0.0,
                p.accent,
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
                [p.ink_secondary[0], p.ink_secondary[1], p.ink_secondary[2], 240],
            );
            let (vw, _) = self.mask.measure_wide(val_font, &to_wide(&r.val));
            let vx = (bx + bw - pad_x - vw as f32).round() as i32;
            self.mask.draw_text(
                rgba,
                (w as usize, h as usize),
                val_font,
                &r.val,
                (vx, ty),
                [p.ink_primary[0], p.ink_primary[1], p.ink_primary[2], 252],
            );
        }
    }

    pub(super) fn draw_bottom_rings(
        &mut self,
        surface: &mut RingSurface<'_>,
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        pomodoro_ring: Option<(f32, bool)>,
        center_y: f32,
    ) {
        let (w, _h) = surface.size;
        let p = ThemePalette::for_theme(settings.ui_theme, settings.ui_accent);
        let items = collect_bottom_ring_items(metrics, settings, pomodoro_ring, &p);
        if items.is_empty() {
            return;
        }

        let r = surface.scale.dpf(24.0);
        let gap = surface.scale.dpf(10.0);
        let total_w = items.len() as f32 * (r * 2.0) + (items.len().saturating_sub(1) as f32) * gap;
        let start_x = ((w as f32) - total_w) * 0.5 + r;

        for (i, item) in items.iter().enumerate() {
            let cx = start_x + (i as f32) * (r * 2.0 + gap);
            self.draw_single_ring(surface, (cx, center_y), r, item, &p);
        }
    }

    pub(super) fn draw_pomodoro_ring(
        &mut self,
        surface: &mut RingSurface<'_>,
        center: (f32, f32),
        r: f32,
        ratio: f32,
        is_focus: bool,
    ) {
        let p = self.palette;
        if let Some(item) = ring_pomodoro_item(Some((ratio, is_focus)), &p) {
            self.draw_single_ring(surface, center, r, &item, &p);
        }
    }

    fn draw_single_ring(
        &mut self,
        surface: &mut RingSurface<'_>,
        center: (f32, f32),
        r: f32,
        item: &RingItem,
        p: &ThemePalette,
    ) {
        let (w, h) = surface.size;
        let (cx, cy) = center;
        paint_ring_arcs(surface.rgba, (w, h), (cx, cy), r, item, surface.scale, p);

        let val_txt = format!("{:.0}%", item.pct);
        let (vw, vh) = self.mask.measure_wide(self.font_ring_val, &to_wide(&val_txt));
        self.mask.draw_text(
            surface.rgba,
            (w as usize, h as usize),
            self.font_ring_val,
            &val_txt,
            (
                (cx - vw as f32 * 0.5).round() as i32,
                (cy - vh as f32 * 0.72).round() as i32,
            ),
            p.ink_primary,
        );

        let (lw, _lh) = self.mask.measure_wide(self.font_ring_lbl, &to_wide(&item.label));
        self.mask.draw_text(
            surface.rgba,
            (w as usize, h as usize),
            self.font_ring_lbl,
            &item.label,
            (
                (cx - lw as f32 * 0.5).round() as i32,
                (cy + surface.scale.dpf(3.0)).round() as i32,
            ),
            [p.ink_muted[0], p.ink_muted[1], p.ink_muted[2], 235],
        );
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

fn ctx_color_rgb(ctx_color: &str, default_rgb: [u8; 3], p: &ThemePalette) -> [u8; 3] {
    match ctx_color {
        "red" => [p.status_danger[0], p.status_danger[1], p.status_danger[2]],
        "yellow" | "amber" => [p.status_warn[0], p.status_warn[1], p.status_warn[2]],
        _ => default_rgb,
    }
}

fn right_quota_row(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Option<RightMetricRow> {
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
            [p.status_ok[0], p.status_ok[1], p.status_ok[2]],
            [p.status_warn[0], p.status_warn[1], p.status_warn[2]],
            [p.status_danger[0], p.status_danger[1], p.status_danger[2]],
        ),
    })
}

fn right_ctx_row(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Option<RightMetricRow> {
    if !settings.show_desktop_ctx_ring {
        return None;
    }
    let c = metrics.ctx_pct?;
    let lbl = if metrics.ctx_cap_label.is_empty() { "CTX" } else { &metrics.ctx_cap_label };
    Some(RightMetricRow {
        lbl: lbl.into(),
        val: format!("{:.0}%", c.clamp(0.0, 100.0)),
        dot: ctx_color_rgb(metrics.ctx_color.as_str(), [p.focus_ring[0], p.focus_ring[1], p.focus_ring[2]], p),
    })
}

fn right_cache_row(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Option<RightMetricRow> {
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
            [p.status_ok[0], p.status_ok[1], p.status_ok[2]],
            [p.status_warn[0], p.status_warn[1], p.status_warn[2]],
            [p.rarity_low[0], p.rarity_low[1], p.rarity_low[2]],
        ),
    })
}

fn collect_right_metric_rows(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Vec<RightMetricRow> {
    [
        right_quota_row(metrics, settings, p),
        right_ctx_row(metrics, settings, p),
        right_cache_row(metrics, settings, p),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn ring_quota_item(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Option<RingItem> {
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
            [p.status_ok[0], p.status_ok[1], p.status_ok[2]],
            [p.status_warn[0], p.status_warn[1], p.status_warn[2]],
            [p.status_danger[0], p.status_danger[1], p.status_danger[2]],
        ),
    })
}

fn ring_ctx_item(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Option<RingItem> {
    if !settings.show_desktop_ctx_ring {
        return None;
    }
    let c = metrics.ctx_pct?;
    let label = if metrics.ctx_cap_label.is_empty() { "CTX" } else { &metrics.ctx_cap_label };
    Some(RingItem {
        pct: c.clamp(0.0, 100.0),
        label: label.into(),
        color: ctx_color_rgb(metrics.ctx_color.as_str(), [p.status_ok[0], p.status_ok[1], p.status_ok[2]], p),
    })
}

fn ring_cache_item(metrics: &SnapshotMetrics, settings: &PetSettings, p: &ThemePalette) -> Option<RingItem> {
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
            [p.status_ok[0], p.status_ok[1], p.status_ok[2]],
            [p.status_warn[0], p.status_warn[1], p.status_warn[2]],
            [p.rarity_low[0], p.rarity_low[1], p.rarity_low[2]],
        ),
    })
}

fn ring_pomodoro_item(pomodoro_ring: Option<(f32, bool)>, p: &ThemePalette) -> Option<RingItem> {
    let (ratio, is_focus) = pomodoro_ring?;
    Some(RingItem {
        pct: (ratio.clamp(0.0, 1.0) * 100.0),
        label: if is_focus { "FOCUS".into() } else { "BREAK".into() },
        color: if is_focus {
            [p.accent[0], p.accent[1], p.accent[2]]
        } else {
            [p.status_ok[0], p.status_ok[1], p.status_ok[2]]
        },
    })
}

fn collect_bottom_ring_items(
    metrics: &SnapshotMetrics,
    settings: &PetSettings,
    pomodoro_ring: Option<(f32, bool)>,
    p: &ThemePalette,
) -> Vec<RingItem> {
    [
        ring_quota_item(metrics, settings, p),
        ring_ctx_item(metrics, settings, p),
        ring_cache_item(metrics, settings, p),
        ring_pomodoro_item(pomodoro_ring, p),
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
    p: &ThemePalette,
) {
    let (w, h) = csize;
    let (cx, cy) = center;
    let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) else {
        return;
    };
    fill_circle(&mut pm, cx, cy, r + scale.dpf(2.0), [p.bg_mantle[0], p.bg_mantle[1], p.bg_mantle[2], 224]);
    if let Some(tr) = circle(cx, cy, r - scale.dpf(2.5)) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(p.ink_muted[0], p.ink_muted[1], p.ink_muted[2], 90));
        paint.anti_alias = true;
        let st = Stroke { width: scale.dpf(3.6), ..Default::default() };
        pm.stroke_path(&tr, &paint, &st, Transform::identity(), None);
    }
    if item.pct <= 0.5 {
        return;
    }
    if let Some(arc_p) = arc(cx, cy, r - scale.dpf(2.5), -90.0, (item.pct / 100.0) * 360.0) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(item.color[0], item.color[1], item.color[2], 245));
        paint.anti_alias = true;
        let st = Stroke {
            width: scale.dpf(3.8),
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(&arc_p, &paint, &st, Transform::identity(), None);
    }
}


impl HudRenderer {
    /// Tactical Desktop Control status pill: aligned above the right metrics card in `right` style,
    /// or above the pet's head in `strip`/`rings` style (never hidden under the pet's feet).
    pub(super) fn draw_prts_badge(
        &mut self,
        rgba: &mut [u8],
        ctx: &HudRenderCtx<'_>,
        st: crate::core::desktop_control::SessionState,
        n: u64,
    ) {
        use crate::core::desktop_control::SessionState as S;
        let p = ThemePalette::for_theme(ctx.settings.ui_theme, ctx.settings.ui_accent);
        let (label, dot) = match st {
            S::Running => (format!("DESKTOP · {n}"), [p.accent[0], p.accent[1], p.accent[2]]),
            S::Reviewing => ("DESKTOP REVIEW".to_string(), [p.accent[0], p.accent[1], p.accent[2]]),
            S::Paused => ("DESKTOP PAUSED · R-CLICK".to_string(), [p.status_warn[0], p.status_warn[1], p.status_warn[2]]),
            _ => return,
        };
        let scale = ctx.scale;
        let (w, h) = ctx.csize;
        let (tw, th) = self.mask.measure_wide(self.font_mono_sm, &to_wide(&label));
        let dot_r = scale.dpf(3.2);
        let bw = ((tw + scale.dp(28)) as f32).min(w as f32 - 8.0);
        let bh = (th + scale.dp(8)).max(scale.dp(22)) as f32;
        let (bx, by) = if ctx.settings.desktop_hud_style == "right" {
            let right_x = ctx.cx + (ctx.pet_size as f32) * 0.42;
            let mid_y = (ctx.head_y + (ctx.foot_off as f32 - ctx.head_y) * 0.45).max(34.0);
            let rows_len = if ctx.show_metrics {
                collect_right_metric_rows(ctx.metrics, ctx.settings, &p).len()
            } else {
                0
            };
            let target_y = if rows_len > 0 {
                let card_bh = scale.dpf(6.0) * 2.0 + rows_len as f32 * scale.dpf(15.0);
                let card_by = (mid_y - card_bh * 0.5).clamp(4.0, (h as f32 - card_bh - 4.0).max(4.0));
                card_by - bh - scale.dpf(4.0)
            } else {
                mid_y - bh * 0.5
            };
            (
                right_x.clamp(4.0, (w as f32 - bw - 4.0).max(4.0)),
                target_y.clamp(4.0, (h as f32 - bh - 4.0).max(4.0)),
            )
        } else {
            let target_y = if ctx.show_metrics && ctx.settings.desktop_hud_style != "rings" {
                ctx.head_y - scale.dpf(24.0) - bh - scale.dpf(4.0)
            } else {
                ctx.head_y - bh - scale.dpf(6.0)
            };
            (
                ((w as f32) - bw) * 0.5,
                target_y.clamp(4.0, (h as f32 - bh - 4.0).max(4.0)),
            )
        };
        if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
            let bg = [p.bg_mantle[0], p.bg_mantle[1], p.bg_mantle[2], 240];
            let br = [dot[0], dot[1], dot[2], 185];
            let accent = [dot[0], dot[1], dot[2], 255];
            crate::platform::gfx::draw_prts_panel(&mut pm, (bx, by, bw, bh), scale.dpf(crate::ui::theme::RAD_CTRL), scale, bg, br, accent);
            fill_circle(&mut pm, bx + scale.dpf(11.0), by + bh * 0.5, dot_r, accent);
        }
        let tx = (bx + scale.dpf(19.0)).round() as i32;
        let ty = (by + (bh - th as f32) * 0.5).round() as i32;
        self.mask.draw_text(rgba, (w as usize, h as usize), self.font_mono_sm, &label, (tx, ty), p.ink_primary);
    }
}
