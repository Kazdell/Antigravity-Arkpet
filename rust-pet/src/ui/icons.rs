//! Crisp 16px vector SVG-style icons rendered directly with tiny-skia paths.

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

#[derive(Debug, Clone, Copy)]
pub enum IconKind {
    Search,
    Grid,
    Paw,
    Bot,
    Code,
    Shuffle,
    Layers,
    Users,
    Activity,
    Sliders,
    FolderPlus,
    Star(bool),
    Check,
    Close,
    Back,
    Minimize,
    Maximize(bool),
    Copy,
    Eye(bool),
    Chat,
    Clock,
    Pin(bool),
    Trash,
    Target,
}

fn paint_solid(col: [u8; 4]) -> Paint<'static> {
    Paint {
        shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
        anti_alias: true,
        ..Default::default()
    }
}

fn stroke_15(w: f32) -> Stroke {
    Stroke {
        width: w,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

#[derive(Clone, Copy)]
struct IconGeom {
    x0: f32,
    y0: f32,
    s: f32,
}

impl IconGeom {
    fn pt(self, vx: f32, vy: f32) -> (f32, f32) {
        (self.x0 + vx * self.s, self.y0 + vy * self.s)
    }

    fn line(&self, pb: &mut PathBuilder, a: (f32, f32), b: (f32, f32)) {
        let (ax, ay) = self.pt(a.0, a.1);
        let (bx, by) = self.pt(b.0, b.1);
        pb.move_to(ax, ay);
        pb.line_to(bx, by);
    }

    fn polyline(&self, pb: &mut PathBuilder, pts: &[(f32, f32)], close: bool) {
        for (i, &(vx, vy)) in pts.iter().enumerate() {
            let (px, py) = self.pt(vx, vy);
            if i == 0 {
                pb.move_to(px, py);
            } else {
                pb.line_to(px, py);
            }
        }
        if close {
            pb.close();
        }
    }

    fn rect(&self, pb: &mut PathBuilder, vx: f32, vy: f32, w: f32, h: f32) {
        let (x, y) = self.pt(vx, vy);
        if let Some(rc) = tiny_skia::Rect::from_xywh(x, y, w * self.s, h * self.s) {
            pb.push_rect(rc);
        }
    }

    fn circle(&self, pb: &mut PathBuilder, vx: f32, vy: f32, r: f32) {
        let (cx, cy) = self.pt(vx, vy);
        pb.push_circle(cx, cy, r * self.s);
    }
}

fn build_nav_icon(pb: &mut PathBuilder, g: IconGeom, kind: IconKind) -> bool {
    match kind {
        IconKind::Search => {
            g.circle(pb, 7.0, 7.0, 4.5);
            g.line(pb, (10.3, 10.3), (13.8, 13.8));
        }
        IconKind::Grid => {
            for (gx, gy) in [(2.2, 2.2), (9.0, 2.2), (2.2, 9.0), (9.0, 9.0)] {
                g.rect(pb, gx, gy, 4.8, 4.8);
            }
        }
        IconKind::Code => {
            g.polyline(pb, &[(5.8, 4.2), (2.0, 8.0), (5.8, 11.8)], false);
            g.polyline(pb, &[(10.2, 4.2), (14.0, 8.0), (10.2, 11.8)], false);
        }
        IconKind::Shuffle => {
            g.line(pb, (2.5, 11.5), (13.5, 4.5));
            g.polyline(pb, &[(10.5, 4.2), (13.5, 4.5), (13.0, 7.5)], false);
            g.line(pb, (2.5, 4.5), (13.5, 11.5));
            g.polyline(pb, &[(10.5, 11.8), (13.5, 11.5), (13.0, 8.5)], false);
        }
        IconKind::Layers => {
            g.polyline(pb, &[(8.0, 2.2), (13.8, 5.4), (8.0, 8.6), (2.2, 5.4)], true);
            for dy in [3.0, 5.8] {
                g.polyline(pb, &[(2.2, 5.4 + dy), (8.0, 8.6 + dy), (13.8, 5.4 + dy)], false);
            }
        }
        IconKind::Back => g.polyline(pb, &[(10.2, 3.2), (5.4, 8.0), (10.2, 12.8)], false),
        IconKind::Minimize => g.line(pb, (3.5, 8.5), (12.5, 8.5)),
        IconKind::Maximize(is_max) => {
            if is_max {
                g.rect(pb, 3.5, 5.5, 7.0, 7.0);
                g.polyline(pb, &[(5.5, 3.5), (12.5, 3.5), (12.5, 10.5)], false);
            } else {
                g.rect(pb, 3.5, 3.5, 9.0, 9.0);
            }
        }
        _ => return false,
    }
    true
}

fn build_entity_icon(pb: &mut PathBuilder, g: IconGeom, kind: IconKind) -> Option<bool> {
    match kind {
        IconKind::Paw => {
            for (tx, ty) in [(3.6, 6.4), (6.3, 3.8), (9.7, 3.8), (12.4, 6.4)] {
                g.circle(pb, tx, ty, 1.3);
            }
            let (a, b) = g.pt(5.0, 10.6);
            let (q1x, q1y) = g.pt(8.0, 7.2);
            let (c, d) = g.pt(11.0, 10.6);
            let (q2x, q2y) = g.pt(12.2, 13.4);
            let (e, f) = g.pt(8.0, 13.4);
            let (q3x, q3y) = g.pt(3.8, 13.4);
            pb.move_to(a, b);
            pb.quad_to(q1x, q1y, c, d);
            pb.quad_to(q2x, q2y, e, f);
            pb.quad_to(q3x, q3y, a, b);
            pb.close();
            Some(true)
        }
        IconKind::Bot => {
            g.line(pb, (8.0, 2.0), (8.0, 4.4));
            g.rect(pb, 3.0, 4.4, 10.0, 8.6);
            g.circle(pb, 6.0, 8.0, 0.9);
            g.circle(pb, 10.0, 8.0, 0.9);
            g.line(pb, (6.2, 10.6), (9.8, 10.6));
            Some(false)
        }
        IconKind::Users => {
            g.circle(pb, 6.2, 5.2, 2.5);
            let (a, b) = g.pt(2.0, 13.5);
            let (c, d) = g.pt(10.4, 13.5);
            let (q1, q2) = g.pt(6.2, 9.0);
            pb.move_to(a, b);
            pb.quad_to(q1, q2, c, d);
            g.circle(pb, 11.3, 6.0, 1.9);
            let (e, f) = g.pt(11.5, 9.6);
            let (g2, h) = g.pt(14.2, 13.5);
            let (q3, q4) = g.pt(13.8, 10.0);
            pb.move_to(e, f);
            pb.quad_to(q3, q4, g2, h);
            Some(false)
        }
        IconKind::Star(on) => {
            for i in 0..10 {
                let r = if i % 2 == 0 { 6.2 } else { 2.6 };
                let ang = -90.0f32.to_radians() + (i as f32) * 36.0f32.to_radians();
                let (px, py) = g.pt(8.0 + r * ang.cos(), 8.2 + r * ang.sin());
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            pb.close();
            Some(on)
        }
        IconKind::Pin(on) => {
            g.circle(pb, 8.0, 5.2, 3.2);
            g.line(pb, (8.0, 8.4), (8.0, 14.0));
            Some(on)
        }
        _ => None,
    }
}

fn build_action_icon(pb: &mut PathBuilder, g: IconGeom, kind: IconKind) {
    match kind {
        IconKind::Activity => {
            g.polyline(pb, &[(1.5, 8.5), (4.5, 8.5), (6.4, 3.0), (9.6, 13.0), (11.5, 8.5), (14.5, 8.5)], false);
        }
        IconKind::Sliders => {
            for (y, kx) in [(4.2, 5.2), (8.0, 10.6), (11.8, 6.8)] {
                g.line(pb, (2.0, y), (14.0, y));
                g.circle(pb, kx, y, 1.5);
            }
        }
        IconKind::FolderPlus => {
            g.polyline(pb, &[(1.8, 3.5), (6.2, 3.5), (7.6, 5.2), (14.2, 5.2), (14.2, 13.0), (1.8, 13.0)], true);
            g.line(pb, (6.2, 9.1), (9.8, 9.1));
            g.line(pb, (8.0, 7.3), (8.0, 10.9));
        }
        IconKind::Check => g.polyline(pb, &[(3.0, 8.4), (6.5, 12.0), (13.2, 4.4)], false),
        IconKind::Close => {
            g.line(pb, (4.0, 4.0), (12.0, 12.0));
            g.line(pb, (12.0, 4.0), (4.0, 12.0));
        }
        IconKind::Copy => {
            g.rect(pb, 5.5, 5.5, 7.2, 7.8);
            g.polyline(pb, &[(3.5, 10.2), (3.5, 3.5), (9.8, 3.5)], false);
        }
        IconKind::Eye(visible) => {
            let (a, b) = g.pt(1.5, 8.0);
            let (c, d) = g.pt(14.5, 8.0);
            let (q1, q2) = g.pt(8.0, 2.4);
            let (q3, q4) = g.pt(8.0, 13.6);
            pb.move_to(a, b);
            pb.quad_to(q1, q2, c, d);
            pb.quad_to(q3, q4, a, b);
            g.circle(pb, 8.0, 8.0, 2.0);
            if !visible {
                g.line(pb, (2.6, 13.4), (13.4, 2.6));
            }
        }
        IconKind::Chat => {
            g.polyline(pb, &[(2.2, 3.0), (13.8, 3.0), (13.8, 11.2), (6.5, 11.2), (3.4, 13.8), (3.8, 11.2), (2.2, 11.2)], true);
        }
        IconKind::Clock => {
            g.circle(pb, 8.0, 8.0, 5.8);
            g.polyline(pb, &[(8.0, 4.6), (8.0, 8.2), (10.6, 9.8)], false);
        }
        IconKind::Trash => {
            g.line(pb, (3.0, 4.5), (13.0, 4.5));
            g.polyline(pb, &[(4.4, 4.5), (5.0, 13.5), (11.0, 13.5), (11.6, 4.5)], false);
            g.line(pb, (6.2, 2.5), (9.8, 2.5));
        }
        IconKind::Target => {
            g.circle(pb, 8.0, 8.0, 5.6);
            g.circle(pb, 8.0, 8.0, 2.2);
            for (p1, p2) in [((8.0, 1.4), (8.0, 3.6)), ((8.0, 12.4), (8.0, 14.6)), ((1.4, 8.0), (3.6, 8.0)), ((12.4, 8.0), (14.6, 8.0))] {
                g.line(pb, p1, p2);
            }
        }
        _ => {}
    }
}

/// Draws a centered vector icon (`size` ~ 14..18 px) at `(cx, cy)`.
pub fn draw_icon(pm: &mut PixmapMut, kind: IconKind, cx: f32, cy: f32, size: f32, col: [u8; 4]) {
    let s = size / 16.0;
    let g = IconGeom { x0: cx - 8.0 * s, y0: cy - 8.0 * s, s };
    let paint = paint_solid(col);
    let st = stroke_15((1.55 * s).max(1.2));

    let mut pb = PathBuilder::new();
    let filled = if build_nav_icon(&mut pb, g, kind) {
        false
    } else if let Some(f) = build_entity_icon(&mut pb, g, kind) {
        f
    } else {
        build_action_icon(&mut pb, g, kind);
        false
    };

    if let Some(path) = pb.finish() {
        if filled {
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        } else {
            pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
        }
    }
}
