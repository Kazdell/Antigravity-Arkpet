use super::*;

fn solid_paint(col: [u8; 4], anti_alias: bool) -> Paint<'static> {
    Paint {
        shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
        anti_alias,
        ..Default::default()
    }
}

fn fill_path_solid(pm: &mut PixmapMut, path: &Path, col: [u8; 4], anti_alias: bool) {
    let paint = solid_paint(col, anti_alias);
    pm.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
}

fn stroke_path_solid(pm: &mut PixmapMut, path: &Path, width: f32, cap: LineCap, col: [u8; 4]) {
    let paint = solid_paint(col, true);
    let st = Stroke { width, line_cap: cap, ..Default::default() };
    pm.stroke_path(path, &paint, &st, Transform::identity(), None);
}


fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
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
        fill_path_solid(pm, &p, col, true);
    }
}

pub fn stroke_rr(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, width: f32, col: [u8; 4]) {
    if let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) {
        stroke_path_solid(pm, &p, width, LineCap::Butt, col);
    }
}

fn rr_border_inset(rect: (f32, f32, f32, f32), r: f32) -> ((f32, f32, f32, f32), f32) {
    (
        (
            rect.0.round() + 0.5,
            rect.1.round() + 0.5,
            (rect.2.round() - 1.0).max(1.0),
            (rect.3.round() - 1.0).max(1.0),
        ),
        (r - 0.5).max(0.0),
    )
}

pub fn fill_rr_border(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, bg: [u8; 4], brd: [u8; 4]) {
    fill_rr(pm, rect, r, bg);
    let (inset, inset_r) = rr_border_inset(rect, r);
    stroke_rr(pm, inset, inset_r, 1.0, brd);
}

fn build_glow_stops(col: [u8; 3], peak_alpha: u8) -> Vec<GradientStop> {
    let a = peak_alpha as f32;
    vec![
        GradientStop::new(0.0, Color::from_rgba8(col[0], col[1], col[2], peak_alpha)),
        GradientStop::new(0.30, Color::from_rgba8(col[0], col[1], col[2], (a * 0.65) as u8)),
        GradientStop::new(0.60, Color::from_rgba8(col[0], col[1], col[2], (a * 0.28) as u8)),
        GradientStop::new(0.85, Color::from_rgba8(col[0], col[1], col[2], (a * 0.08) as u8)),
        GradientStop::new(1.0, Color::from_rgba8(col[0], col[1], col[2], 0)),
    ]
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
    let stops = build_glow_stops(col, peak_alpha);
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
        fill_path_solid(pm, &p, col, true);
    }
}

pub fn draw_line(pm: &mut PixmapMut, p1: (f32, f32), p2: (f32, f32), width: f32, col: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(p1.0, p1.1);
    pb.line_to(p2.0, p2.1);
    if let Some(l) = pb.finish() {
        stroke_path_solid(pm, &l, width, LineCap::Round, col);
    }
}


pub fn stroke_focus_ring(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), radius: f32, scale: DpiScale) {
    let focus = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve).focus_ring;
    stroke_rr(pm, rect, radius, scale.dpf(1.5), focus);
}

fn snapped_divider_rect(p1: (f32, f32), p2: (f32, f32)) -> Option<tiny_skia::Rect> {
    let dx = (p2.0 - p1.0).abs();
    let dy = (p2.1 - p1.1).abs();
    if dy <= 1.0 && dx > 0.0 {
        tiny_skia::Rect::from_xywh(p1.0.min(p2.0).round(), p1.1.round(), dx.round().max(1.0), 1.0)
    } else if dx <= 1.0 && dy > 0.0 {
        tiny_skia::Rect::from_xywh(p1.0.round(), p1.1.min(p2.1).round(), 1.0, dy.round().max(1.0))
    } else {
        None
    }
}

/// Pixel-snapped 1px divider (horizontal or vertical) to prevent subpixel anti-aliasing blur.
pub fn draw_divider_1px(pm: &mut PixmapMut, p1: (f32, f32), p2: (f32, f32), col: [u8; 4]) {
    if let Some(r) = snapped_divider_rect(p1, p2) {
        let paint = solid_paint(col, false);
        pm.fill_rect(r, &paint, Transform::identity(), None);
    } else {
        draw_line(pm, p1, p2, 1.0, col);
    }
}

/// Flat surface panel: rounded fill + 1px border (no accent stripe, no card-in-card).
/// `scale` and `accent_bar` are kept only for caller compatibility.
pub fn draw_prts_panel(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    rad: f32,
    _scale: DpiScale,
    bg: [u8; 4],
    border: [u8; 4],
    _accent_bar: [u8; 4],
) {
    fill_rr_border(pm, rect, rad, bg, border);
}

fn dashed_stroke(width: f32, dash: f32, gap: f32) -> Stroke {
    Stroke {
        width,
        dash: tiny_skia::StrokeDash::new(vec![dash.max(2.0), gap.max(2.0)], 0.0),
        ..Default::default()
    }
}

/// Dashed rounded border (used for empty Squad Formation slots).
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
        let paint = solid_paint(col, true);
        let st = dashed_stroke(width, dash, gap);
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}
