//! Crisp 16px vector SVG-style icons rendered directly with tiny-skia paths.

use tiny_skia::{Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform};

#[derive(Debug, Clone, Copy)]
pub enum IconKind {
    Search,
    Grid,
    Sparkles,
    Users,
    Activity,
    Sliders,
    FolderPlus,
    Star(bool),
    Check,
    Close,
    Minimize,
    Maximize(bool),
    Copy,
    Eye(bool),
    Chat,
    Clock,
    Pin(bool),
    Trash,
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

/// Draws a centered vector icon (`size` ~ 14..18 px) at `(cx, cy)`.
pub fn draw_icon(pm: &mut PixmapMut, kind: IconKind, cx: f32, cy: f32, size: f32, col: [u8; 4]) {
    let s = size / 16.0;
    let x0 = cx - 8.0 * s;
    let y0 = cy - 8.0 * s;
    let pt = |vx: f32, vy: f32| (x0 + vx * s, y0 + vy * s);
    let paint = paint_solid(col);
    let st = stroke_15((1.55 * s).max(1.2));

    let mut pb = PathBuilder::new();
    let mut filled = false;

    match kind {
        IconKind::Search => {
            let (rx, ry) = pt(7.0, 7.0);
            let r = 4.5 * s;
            pb.push_circle(rx, ry, r);
            let (a, b) = pt(10.3, 10.3);
            let (c, d) = pt(13.8, 13.8);
            pb.move_to(a, b);
            pb.line_to(c, d);
        }
        IconKind::Grid => {
            for (gx, gy) in [(2.2, 2.2), (9.0, 2.2), (2.2, 9.0), (9.0, 9.0)] {
                let (x, y) = pt(gx, gy);
                if let Some(rc) = tiny_skia::Rect::from_xywh(x, y, 4.8 * s, 4.8 * s) {
                    pb.push_rect(rc);
                }
            }
        }
        IconKind::Sparkles => {
            let pts = [(8.0, 1.8), (9.6, 6.4), (14.2, 8.0), (9.6, 9.6), (8.0, 14.2), (6.4, 9.6), (1.8, 8.0), (6.4, 6.4)];
            for (i, &(vx, vy)) in pts.iter().enumerate() {
                let (px, py) = pt(vx, vy);
                if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
            }
            pb.close();
        }
        IconKind::Users => {
            let (cx1, cy1) = pt(6.2, 5.2);
            pb.push_circle(cx1, cy1, 2.5 * s);
            let (a, b) = pt(2.0, 13.5);
            let (c, d) = pt(10.4, 13.5);
            let (q1, q2) = pt(6.2, 9.0);
            pb.move_to(a, b);
            pb.quad_to(q1, q2, c, d);
            let (cx2, cy2) = pt(11.3, 6.0);
            pb.push_circle(cx2, cy2, 1.9 * s);
            let (e, f) = pt(11.5, 9.6);
            let (g, h) = pt(14.2, 13.5);
            let (q3, q4) = pt(13.8, 10.0);
            pb.move_to(e, f);
            pb.quad_to(q3, q4, g, h);
        }
        IconKind::Activity => {
            let seq = [(1.5, 8.5), (4.5, 8.5), (6.4, 3.0), (9.6, 13.0), (11.5, 8.5), (14.5, 8.5)];
            for (i, &(vx, vy)) in seq.iter().enumerate() {
                let (px, py) = pt(vx, vy);
                if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
            }
        }
        IconKind::Sliders => {
            for (y, kx) in [(4.2, 5.2), (8.0, 10.6), (11.8, 6.8)] {
                let (lx1, ly) = pt(2.0, y);
                let (lx2, _) = pt(14.0, y);
                pb.move_to(lx1, ly);
                pb.line_to(lx2, ly);
                let (cxk, cyk) = pt(kx, y);
                pb.push_circle(cxk, cyk, 1.5 * s);
            }
        }
        IconKind::FolderPlus => {
            let segs = [(1.8, 3.5), (6.2, 3.5), (7.6, 5.2), (14.2, 5.2), (14.2, 13.0), (1.8, 13.0)];
            for (i, &(vx, vy)) in segs.iter().enumerate() {
                let (px, py) = pt(vx, vy);
                if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
            }
            pb.close();
            let (h1, h2) = pt(6.2, 9.1);
            let (h3, _) = pt(9.8, 9.1);
            pb.move_to(h1, h2);
            pb.line_to(h3, h2);
            let (v1, v2) = pt(8.0, 7.3);
            let (_, v3) = pt(8.0, 10.9);
            pb.move_to(v1, v2);
            pb.line_to(v1, v3);
        }
        IconKind::Star(on) => {
            filled = on;
            for i in 0..10 {
                let r = if i % 2 == 0 { 6.2 } else { 2.6 };
                let ang = -90.0f32.to_radians() + (i as f32) * 36.0f32.to_radians();
                let (px, py) = pt(8.0 + r * ang.cos(), 8.2 + r * ang.sin());
                if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
            }
            pb.close();
        }
        IconKind::Check => {
            let (a, b) = pt(3.0, 8.4);
            let (c, d) = pt(6.5, 12.0);
            let (e, f) = pt(13.2, 4.4);
            pb.move_to(a, b);
            pb.line_to(c, d);
            pb.line_to(e, f);
        }
        IconKind::Close => {
            let (a, b) = pt(4.0, 4.0);
            let (c, d) = pt(12.0, 12.0);
            pb.move_to(a, b);
            pb.line_to(c, d);
            let (e, f) = pt(12.0, 4.0);
            let (g, h) = pt(4.0, 12.0);
            pb.move_to(e, f);
            pb.line_to(g, h);
        }
        IconKind::Minimize => {
            let (a, b) = pt(3.5, 8.5);
            let (c, d) = pt(12.5, 8.5);
            pb.move_to(a, b);
            pb.line_to(c, d);
        }
        IconKind::Maximize(is_max) => {
            if is_max {
                if let Some(rc) = tiny_skia::Rect::from_xywh(pt(3.5, 5.5).0, pt(3.5, 5.5).1, 7.0 * s, 7.0 * s) {
                    pb.push_rect(rc);
                }
                let (a, b) = pt(5.5, 3.5);
                let (c, d) = pt(12.5, 3.5);
                let (e, f) = pt(12.5, 10.5);
                pb.move_to(a, b);
                pb.line_to(c, d);
                pb.line_to(e, f);
            } else if let Some(rc) = tiny_skia::Rect::from_xywh(pt(3.5, 3.5).0, pt(3.5, 3.5).1, 9.0 * s, 9.0 * s) {
                pb.push_rect(rc);
            }
        }
        IconKind::Copy => {
            if let Some(rc) = tiny_skia::Rect::from_xywh(pt(5.5, 5.5).0, pt(5.5, 5.5).1, 7.2 * s, 7.8 * s) {
                pb.push_rect(rc);
            }
            let (a, b) = pt(3.5, 10.2);
            let (c, d) = pt(3.5, 3.5);
            let (e, f) = pt(9.8, 3.5);
            pb.move_to(a, b);
            pb.line_to(c, d);
            pb.line_to(e, f);
        }
        IconKind::Eye(visible) => {
            let (a, b) = pt(1.5, 8.0);
            let (c, d) = pt(14.5, 8.0);
            let (q1, q2) = pt(8.0, 2.4);
            let (q3, q4) = pt(8.0, 13.6);
            pb.move_to(a, b);
            pb.quad_to(q1, q2, c, d);
            pb.quad_to(q3, q4, a, b);
            let (ex, ey) = pt(8.0, 8.0);
            pb.push_circle(ex, ey, 2.0 * s);
            if !visible {
                let (s1, s2) = pt(2.6, 13.4);
                let (s3, s4) = pt(13.4, 2.6);
                pb.move_to(s1, s2);
                pb.line_to(s3, s4);
            }
        }
        IconKind::Chat => {
            let segs = [(2.2, 3.0), (13.8, 3.0), (13.8, 11.2), (6.5, 11.2), (3.4, 13.8), (3.8, 11.2), (2.2, 11.2)];
            for (i, &(vx, vy)) in segs.iter().enumerate() {
                let (px, py) = pt(vx, vy);
                if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
            }
            pb.close();
        }
        IconKind::Clock => {
            let (ex, ey) = pt(8.0, 8.0);
            pb.push_circle(ex, ey, 5.8 * s);
            let (t1, t2) = pt(8.0, 4.6);
            let (t3, t4) = pt(8.0, 8.2);
            let (t5, t6) = pt(10.6, 9.8);
            pb.move_to(t1, t2);
            pb.line_to(t3, t4);
            pb.line_to(t5, t6);
        }
        IconKind::Pin(on) => {
            filled = on;
            let (ex, ey) = pt(8.0, 5.2);
            pb.push_circle(ex, ey, 3.2 * s);
            let (a, b) = pt(8.0, 8.4);
            let (c, d) = pt(8.0, 14.0);
            pb.move_to(a, b);
            pb.line_to(c, d);
        }
        IconKind::Trash => {
            let (a, b) = pt(3.0, 4.5);
            let (c, d) = pt(13.0, 4.5);
            pb.move_to(a, b);
            pb.line_to(c, d);
            let segs = [(4.4, 4.5), (5.0, 13.5), (11.0, 13.5), (11.6, 4.5)];
            for (i, &(vx, vy)) in segs.iter().enumerate() {
                let (px, py) = pt(vx, vy);
                if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
            }
            let (h1, h2) = pt(6.2, 2.5);
            let (h3, _) = pt(9.8, 2.5);
            pb.move_to(h1, h2);
            pb.line_to(h3, h2);
        }
    }

    if let Some(path) = pb.finish() {
        if filled {
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        } else {
            pm.stroke_path(&path, &paint, &st, Transform::identity(), None);
        }
    }
}
