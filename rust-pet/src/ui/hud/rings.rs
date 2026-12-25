use super::*;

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
                scale.dpf(crate::ui::theme::RAD_CARD),
                [crate::ui::theme::BG_SURFACE[0], crate::ui::theme::BG_SURFACE[1], crate::ui::theme::BG_SURFACE[2], 238],
                crate::ui::theme::BORDER_CONTROL,
            );
            crate::platform::gfx::fill_rr(
                &mut pm,
                (bx, by + scale.dpf(5.0), scale.dpf(2.0), (bh - scale.dpf(10.0)).max(6.0)),
                0.0,
                crate::ui::theme::ACCENT_PRTS,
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

    #[allow(clippy::too_many_arguments)]
    pub fn draw_bottom_rings(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        metrics: &SnapshotMetrics,
        settings: &PetSettings,
        pomodoro_ring: Option<(f32, bool)>,
        center_y: f32,
        scale: DpiScale,
    ) {
        let (w, h) = csize;
        let items = collect_bottom_ring_items(metrics, settings, pomodoro_ring);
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

    #[allow(clippy::too_many_arguments)]
    pub fn draw_pomodoro_ring(
        &mut self,
        rgba: &mut [u8],
        csize: (u32, u32),
        center: (f32, f32),
        r: f32,
        ratio: f32,
        is_focus: bool,
        scale: DpiScale,
    ) {
        if let Some(item) = ring_pomodoro_item(Some((ratio, is_focus))) {
            self.draw_single_ring(rgba, csize, center, r, &item, scale);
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
                (cy + scale.dpf(3.0)).round() as i32,
            ),
            [INK_MUTED[0], INK_MUTED[1], INK_MUTED[2], 235],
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

fn ring_pomodoro_item(pomodoro_ring: Option<(f32, bool)>) -> Option<RingItem> {
    let (ratio, is_focus) = pomodoro_ring?;
    Some(RingItem {
        pct: (ratio.clamp(0.0, 1.0) * 100.0),
        label: if is_focus { "FOCUS".into() } else { "BREAK".into() },
        color: if is_focus { [0, 229, 255] } else { [OK_BAR[0], OK_BAR[1], OK_BAR[2]] },
    })
}

fn collect_bottom_ring_items(
    metrics: &SnapshotMetrics,
    settings: &PetSettings,
    pomodoro_ring: Option<(f32, bool)>,
) -> Vec<RingItem> {
    [
        ring_quota_item(metrics, settings),
        ring_ctx_item(metrics, settings),
        ring_cache_item(metrics, settings),
        ring_pomodoro_item(pomodoro_ring),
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


impl HudRenderer {
    /// Tactical PRTS-Dive status pill: aligned above the right metrics card in `right` style,
    /// or above the pet's head in `strip`/`rings` style (never hidden under the pet's feet).
    pub(super) fn draw_prts_badge(
        &mut self,
        rgba: &mut [u8],
        ctx: &HudRenderCtx<'_>,
        st: crate::core::desktop_control::SessionState,
        n: u64,
    ) {
        use crate::core::desktop_control::SessionState as S;
        let (label, dot) = match st {
            S::Running => (format!("PRTS INTERACT · {n}"), [crate::ui::theme::ACCENT_PRTS[0], crate::ui::theme::ACCENT_PRTS[1], crate::ui::theme::ACCENT_PRTS[2]]),
            S::Reviewing => ("PRTS REVIEW".to_string(), [crate::ui::theme::ACCENT_PRTS[0], crate::ui::theme::ACCENT_PRTS[1], crate::ui::theme::ACCENT_PRTS[2]]),
            S::Paused => ("PRTS PAUSED · R-CLICK".to_string(), [crate::ui::theme::ACCENT_AMBER[0], crate::ui::theme::ACCENT_AMBER[1], crate::ui::theme::ACCENT_AMBER[2]]),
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
                collect_right_metric_rows(ctx.metrics, ctx.settings).len()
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
            let bg = [crate::ui::theme::BG_SURFACE[0], crate::ui::theme::BG_SURFACE[1], crate::ui::theme::BG_SURFACE[2], 240];
            let br = [dot[0], dot[1], dot[2], 185];
            let accent = [dot[0], dot[1], dot[2], 255];
            crate::platform::gfx::draw_prts_panel(&mut pm, (bx, by, bw, bh), scale.dpf(crate::ui::theme::RAD_CTRL), scale, bg, br, accent);
            fill_circle(&mut pm, bx + scale.dpf(11.0), by + bh * 0.5, dot_r, accent);
        }
        let tx = (bx + scale.dpf(19.0)).round() as i32;
        let ty = (by + (bh - th as f32) * 0.5).round() as i32;
        self.mask.draw_text(rgba, (w as usize, h as usize), self.font_mono_sm, &label, (tx, ty), INK_PRIMARY);
    }
}
