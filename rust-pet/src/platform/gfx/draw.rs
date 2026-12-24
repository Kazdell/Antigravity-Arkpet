use super::*;

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if r <= 0.1 {
        let mut pb = PathBuilder::new();
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + h);
        pb.line_to(x, y + h);
        pb.close();
        return pb.finish();
    }
    let r = r.min(w * 0.5).min(h * 0.5);
    let k = r * KAPPA;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - ry);
    pb.cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
    pb.cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
    pb.cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
    pb.close();
    pb.finish()
}

pub fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    ellipse(cx, cy, r, r)
}

pub fn arc(cx: f32, cy: f32, r: f32, start_deg: f32, sweep_deg: f32) -> Option<Path> {
    let steps = ((sweep_deg.abs() / 6.0).ceil() as usize).max(4);
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let ang = (start_deg + sweep_deg * (i as f32 / steps as f32)).to_radians();
        let px = cx + r * ang.cos();
        let py = cy + r * ang.sin();
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.finish()
}

pub fn fill_rr(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, col: [u8; 4]) {
    if let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn stroke_rr(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, width: f32, col: [u8; 4]) {
    if let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        let st = Stroke { width, ..Default::default() };
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}


pub fn fill_rr_border(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, bg: [u8; 4], brd: [u8; 4]) {
    fill_rr(pm, rect, r, bg);
    let inset = (
        rect.0.round() + 0.5,
        rect.1.round() + 0.5,
        (rect.2.round() - 1.0).max(1.0),
        (rect.3.round() - 1.0).max(1.0),
    );
    stroke_rr(pm, inset, (r - 0.5).max(0.0), 1.0, brd);
}

/// Vertical linear-gradient rounded rect (used for primary CTA top-light elevation).
pub fn fill_rr_vgrad(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    r: f32,
    top_col: [u8; 4],
    bot_col: [u8; 4],
) {
    let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) else {
        return;
    };
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(top_col[0], top_col[1], top_col[2], top_col[3])),
        GradientStop::new(1.0, Color::from_rgba8(bot_col[0], bot_col[1], bot_col[2], bot_col[3])),
    ];
    let Some(shader) = LinearGradient::new(
        Point::from_xy(rect.0, rect.1),
        Point::from_xy(rect.0, rect.1 + rect.3),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        fill_rr(pm, rect, r, top_col);
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Default::default()
    };
    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Soft ambient radial glow (5-stop curve to prevent dark-mode banding).
pub fn fill_ambient_glow(
    pm: &mut PixmapMut,
    center: (f32, f32),
    radius: f32,
    clip_rect: (f32, f32, f32, f32),
    clip_r: f32,
    col: [u8; 3],
    peak_alpha: u8,
) {
    let (cx, cy) = center;
    let Some(path) = rrect(clip_rect.0, clip_rect.1, clip_rect.2, clip_rect.3, clip_r) else {
        return;
    };
    let a = peak_alpha as f32;
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(col[0], col[1], col[2], peak_alpha)),
        GradientStop::new(0.30, Color::from_rgba8(col[0], col[1], col[2], (a * 0.65) as u8)),
        GradientStop::new(0.60, Color::from_rgba8(col[0], col[1], col[2], (a * 0.28) as u8)),
        GradientStop::new(0.85, Color::from_rgba8(col[0], col[1], col[2], (a * 0.08) as u8)),
        GradientStop::new(1.0, Color::from_rgba8(col[0], col[1], col[2], 0)),
    ];
    let Some(shader) = RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        radius.max(1.0),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Default::default()
    };
    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Subtle 1px top specular highlight along the top edge of an elevated card or button.
pub fn stroke_top_rim(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, col: [u8; 4]) {
    let pad = r.min(rect.2 * 0.45).max(2.0);
    draw_line(
        pm,
        (rect.0 + pad, rect.1 + 0.75),
        (rect.0 + rect.2 - pad, rect.1 + 0.75),
        1.0,
        col,
    );
}

/// Layered soft dark shadow under floating cards / toast banners.
pub fn fill_rr_shadow(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, alpha: u8) {
    for (spread, dy, frac) in [(6.0f32, 4.0f32, 0.32f32), (3.0, 2.0, 0.55)] {
        let a = ((alpha as f32) * frac).round() as u8;
        fill_rr(
            pm,
            (rect.0 - spread * 0.5, rect.1 + dy, rect.2 + spread, rect.3 + spread * 0.5),
            r + spread * 0.4,
            [0, 0, 0, a],
        );
    }
}

pub fn fill_circle(pm: &mut PixmapMut, cx: f32, cy: f32, r: f32, col: [u8; 4]) {
    if let Some(p) = circle(cx, cy, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn draw_line(pm: &mut PixmapMut, p1: (f32, f32), p2: (f32, f32), width: f32, col: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(p1.0, p1.1);
    pb.line_to(p2.0, p2.1);
    if let Some(l) = pb.finish() {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            ..Default::default()
        };
        let st = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(&l, &paint, &st, Transform::identity(), None);
    }
}


pub fn stroke_focus_ring(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), radius: f32, scale: DpiScale) {
    stroke_rr(pm, rect, radius, scale.dpf(1.5), FOCUS_RING);
}

/// Subtle tactical dot-matrix texture inside stage canvases.
pub fn fill_dot_matrix(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    step: f32,
    dot_r: f32,
    col: [u8; 4],
) {
    let (rx, ry, rw, rh) = rect;
    if rw < step || rh < step || step < 4.0 {
        return;
    }
    let mut pb = PathBuilder::new();
    let pad = step * 0.6;
    let mut y = ry + pad;
    while y < ry + rh - dot_r {
        let mut x = rx + pad;
        while x < rx + rw - dot_r {
            pb.push_rect(tiny_skia::Rect::from_xywh(x - dot_r, y - dot_r, dot_r * 2.0, dot_r * 2.0).unwrap());
            x += step;
        }
        y += step;
    }
    if let Some(path) = pb.finish() {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: false,
            ..Default::default()
        };
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// Crisp PRTS corner brackets (top-left & bottom-right L-ticks).
pub fn stroke_prts_brackets(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    arm: f32,
    width: f32,
    col: [u8; 4],
) {
    let (x, y, w, h) = rect;
    if w < arm * 2.0 || h < arm * 2.0 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x + arm, y);
    pb.line_to(x, y);
    pb.line_to(x, y + arm);
    pb.move_to(x + w - arm, y + h);
    pb.line_to(x + w, y + h);
    pb.line_to(x + w, y + h - arm);
    if let Some(path) = pb.finish() {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        let st = Stroke {
            width,
            line_cap: LineCap::Square,
            ..Default::default()
        };
        pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
    }
}

/// Horizontal accent bar fading left-to-right to transparent (used for Rarity bottom stripes).
#[allow(dead_code)]
pub fn fill_gradient_hbar(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    r: f32,
    left_col: [u8; 4],
) {
    let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) else {
        return;
    };
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(left_col[0], left_col[1], left_col[2], left_col[3])),
        GradientStop::new(0.65, Color::from_rgba8(left_col[0], left_col[1], left_col[2], (left_col[3] / 3).max(20))),
        GradientStop::new(1.0, Color::from_rgba8(left_col[0], left_col[1], left_col[2], 0)),
    ];
    let Some(shader) = LinearGradient::new(
        Point::from_xy(rect.0, rect.1),
        Point::from_xy(rect.0 + rect.2.max(1.0), rect.1),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        fill_rr(pm, rect, r, left_col);
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Default::default()
    };
    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Pixel-snapped 1px divider (horizontal or vertical) to prevent subpixel anti-aliasing blur.
pub fn draw_divider_1px(pm: &mut PixmapMut, p1: (f32, f32), p2: (f32, f32), col: [u8; 4]) {
    let paint = Paint {
        shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
        anti_alias: false,
        ..Default::default()
    };
    let dx = (p2.0 - p1.0).abs();
    let dy = (p2.1 - p1.1).abs();
    if dy <= 1.0 && dx > 0.0 {
        let rx = p1.0.min(p2.0).round();
        let rw = dx.round().max(1.0);
        let ry = p1.1.round();
        if let Some(r) = tiny_skia::Rect::from_xywh(rx, ry, rw, 1.0) {
            pm.fill_rect(r, &paint, Transform::identity(), None);
        }
    } else if dx <= 1.0 && dy > 0.0 {
        let rx = p1.0.round();
        let ry = p1.1.min(p2.1).round();
        let rh = dy.round().max(1.0);
        if let Some(r) = tiny_skia::Rect::from_xywh(rx, ry, 1.0, rh) {
            pm.fill_rect(r, &paint, Transform::identity(), None);
        }
    } else {
        draw_line(pm, p1, p2, 1.0, col);
    }
}

/// Flat PRTS surface panel: 1px subtle border + crisp left tactical accent bar (no card-in-card).
pub fn draw_prts_panel(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    rad: f32,
    scale: DpiScale,
    bg: [u8; 4],
    border: [u8; 4],
    accent_bar: [u8; 4],
) {
    if bg == crate::ui::theme::BG_SURFACE {
        fill_rr_vgrad(pm, rect, rad, crate::ui::theme::BG_SURFACE_TOP, bg);
        let inset = (
            rect.0.round() + 0.5,
            rect.1.round() + 0.5,
            (rect.2.round() - 1.0).max(1.0),
            (rect.3.round() - 1.0).max(1.0),
        );
        stroke_rr(pm, inset, (rad - 0.5).max(0.0), 1.0, border);
    } else {
        fill_rr_border(pm, rect, rad, bg, border);
    }
    stroke_top_rim(pm, rect, rad, crate::ui::theme::TOP_RIM);
    let bar_h = scale.dpf(18.0).min((rect.3 - scale.dpf(16.0)).max(6.0));
    if bar_h > 4.0 {
        let bar_paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(
                accent_bar[0],
                accent_bar[1],
                accent_bar[2],
                accent_bar[3],
            )),
            anti_alias: false,
            ..Default::default()
        };
        if let Some(r) = tiny_skia::Rect::from_xywh(
            rect.0.round(),
            (rect.1 + scale.dpf(11.0)).round(),
            scale.dpf(2.0).round().max(2.0),
            bar_h.round(),
        ) {
            pm.fill_rect(r, &bar_paint, Transform::identity(), None);
        }
    }
}

/// Dashed rounded border (used for empty Squad Formation slots).
#[allow(dead_code)]
pub fn stroke_rr_dashed(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    r: f32,
    width: f32,
    col: [u8; 4],
    dash: f32,
    gap: f32,
) {
    if let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        let st = Stroke {
            width,
            dash: tiny_skia::StrokeDash::new(vec![dash.max(2.0), gap.max(2.0)], 0.0),
            ..Default::default()
        };
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}
