//! Pure tiny-skia PRTS annotation renderer (normalized [0..1] coordinates onto a premultiplied RGBA canvas).

use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::DeleteObject;

use crate::platform::gfx::{
    draw_line, draw_prts_panel, fill_circle, fill_rr, fill_rr_border, make_role_font, stroke_rr,
    FontRole, GdiTextMask,
};
use crate::ui::theme::{DpiScale, ThemePalette, RAD_CTRL};
#[cfg(test)]
use crate::ui::theme::{CatppuccinFlavor, UiAccent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionHudBanner {
    pub label: String,
    pub is_amber: bool,
}

/// Annotation primitive. All coordinates are normalized to [0..1] over the capture bounds
/// (except `radius_px`, which is in physical pixels).
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayGraphic {
    Box { x: f32, y: f32, w: f32, h: f32, label: Option<String> },
    Circle { x: f32, y: f32, radius_px: f32, label: Option<String> },
    Arrow { from_x: f32, from_y: f32, to_x: f32, to_y: f32 },
    Label { x: f32, y: f32, text: String },
}

const LABEL_PAD: i32 = 6;
const LABEL_H: i32 = 24;
const MAX_LABEL_W: i32 = 360;

struct Ctx {
    w: f32,
    h: f32,
}

impl Ctx {
    fn px(&self, x: f32, y: f32) -> (f32, f32) {
        (x.clamp(0.0, 1.0) * self.w, y.clamp(0.0, 1.0) * self.h)
    }
}

#[cfg(test)]
/// Clears `rgba` and draws all graphics. `rgba.len()` must be `w * h * 4`.
pub fn render_overlay(rgba: &mut [u8], w: u32, h: u32, graphics: &[OverlayGraphic]) {
    render_overlay_with_banner(rgba, w, h, graphics, None);
}

/// Clears `rgba`, optionally draws persistent Desktop Control border/banner, then graphics.
#[cfg(test)]
pub fn render_overlay_with_banner(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    graphics: &[OverlayGraphic],
    banner: Option<&SessionHudBanner>,
) {
    let p = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve);
    render_overlay_full(rgba, w, h, (0, 0), graphics, banner, &[], &p);
}

/// Clears `rgba`, draws optional Desktop Control banner, annotation graphics, and shared 2D props.
#[allow(clippy::too_many_arguments)]
pub fn render_overlay_full(
    rgba: &mut [u8],
    w: u32,
    h: u32,
    origin: (i32, i32),
    graphics: &[OverlayGraphic],
    banner: Option<&SessionHudBanner>,
    props: &[super::props::PropEntity],
    p: &ThemePalette,
) {
    rgba.fill(0);
    if graphics.is_empty() && banner.is_none() && props.is_empty() {
        return;
    }
    let ctx = Ctx { w: w as f32, h: h as f32 };
    {
        let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) else {
            return;
        };
        if let Some(b) = banner {
            draw_session_frame(&mut pm, w, h, b, p);
        }
        for g in graphics {
            draw_shape(&mut pm, &ctx, g, p);
        }
        if !props.is_empty() {
            super::props::draw_props(&mut pm, origin, props);
        }
    }
    if let Some(b) = banner {
        draw_session_banner_pill(rgba, (w as usize, h as usize), b, p);
    }
    draw_labels(rgba, (w as usize, h as usize), &ctx, graphics, p);
}

fn draw_session_frame(pm: &mut PixmapMut, w: u32, h: u32, b: &SessionHudBanner, p: &ThemePalette) {
    let accent = if b.is_amber { p.status_warn } else { p.accent };
    let ring = [accent[0], accent[1], accent[2], 110];
    let rect = (2.0, 2.0, (w as f32 - 4.0).max(8.0), (h as f32 - 4.0).max(8.0));
    stroke_rr(pm, rect, 6.0, 1.5, ring);
    let inner = (5.0, 5.0, (w as f32 - 10.0).max(8.0), (h as f32 - 10.0).max(8.0));
    stroke_rr(pm, inner, 4.0, 1.0, [accent[0], accent[1], accent[2], 190]);
}

fn draw_session_banner_pill(rgba: &mut [u8], size: (usize, usize), b: &SessionHudBanner, p: &ThemePalette) {
    let (w, h) = (size.0 as i32, size.1 as i32);
    if w < 140 || h < 48 {
        return;
    }
    let font = make_role_font(FontRole::Mono, 12, true);
    let mut mask = GdiTextMask::new(480, 30);
    let max_tw = (w - 44).clamp(80, 420);
    let txt = mask.truncate(font, &b.label, max_tw);
    let (tw, th) = mask.measure(font, &txt);
    let pw = (tw + 34).min(w - 16);
    let ph = 26;
    let px = (w - pw) / 2;
    let py = 8;
    let accent = if b.is_amber { p.status_warn } else { p.accent };
    let bg = [p.bg_mantle[0], p.bg_mantle[1], p.bg_mantle[2], 238];
    let border = [accent[0], accent[1], accent[2], 185];
    if let Some(mut pm) = PixmapMut::from_bytes(rgba, size.0 as u32, size.1 as u32) {
        draw_prts_panel(&mut pm, (px as f32, py as f32, pw as f32, ph as f32), RAD_CTRL, DpiScale::DEFAULT, bg, border, accent);
        fill_circle(&mut pm, px as f32 + 12.0, py as f32 + ph as f32 * 0.5, 3.5, [accent[0], accent[1], accent[2], 255]);
    }
    mask.draw_text(rgba, size, font, &txt, (px + 22, py + (ph - th) / 2), p.ink_primary);
    if !font.is_null() {
        unsafe {
            DeleteObject(font as _);
        }
    }
}

fn draw_shape(pm: &mut PixmapMut, ctx: &Ctx, g: &OverlayGraphic, p: &ThemePalette) {
    match g {
        OverlayGraphic::Box { x, y, w, h, .. } => draw_box(pm, ctx, (*x, *y, *w, *h), p),
        OverlayGraphic::Circle { x, y, radius_px, .. } => draw_ring(pm, ctx, (*x, *y), *radius_px, p),
        OverlayGraphic::Arrow { from_x, from_y, to_x, to_y } => {
            draw_arrow(pm, ctx, (*from_x, *from_y), (*to_x, *to_y), p);
        }
        OverlayGraphic::Label { .. } => {}
    }
}

fn draw_box(pm: &mut PixmapMut, ctx: &Ctx, (x, y, w, h): (f32, f32, f32, f32), p: &ThemePalette) {
    let (x0, y0) = ctx.px(x, y);
    let (x1, y1) = ctx.px(x + w.max(0.0), y + h.max(0.0));
    let rect = (x0, y0, (x1 - x0).max(2.0), (y1 - y0).max(2.0));
    fill_rr(pm, rect, 4.0, p.accent_soft_bg);
    stroke_rr(pm, rect, 4.0, 2.0, p.accent);
}

fn draw_ring(pm: &mut PixmapMut, ctx: &Ctx, c: (f32, f32), radius: f32, p: &ThemePalette) {
    let (cx, cy) = ctx.px(c.0, c.1);
    let r = radius.max(3.0);
    fill_circle(pm, cx, cy, r, p.accent_soft_bg);
    stroke_circle(pm, cx, cy, r, 2.5, p.accent);
    stroke_circle(pm, cx, cy, r + 4.0, 1.0, p.accent_ring);
    fill_circle(pm, cx, cy, 2.5, p.accent);
}

/// Approximates a circle outline with short round-capped segments.
fn stroke_circle(pm: &mut PixmapMut, cx: f32, cy: f32, r: f32, width: f32, col: [u8; 4]) {
    const SEGS: usize = 48;
    let pt = |i: usize| {
        let a = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
        (cx + r * a.cos(), cy + r * a.sin())
    };
    for i in 0..SEGS {
        draw_line(pm, pt(i), pt(i + 1), width, col);
    }
}

fn draw_arrow(pm: &mut PixmapMut, ctx: &Ctx, from: (f32, f32), to: (f32, f32), p: &ThemePalette) {
    let a = ctx.px(from.0, from.1);
    let b = ctx.px(to.0, to.1);
    draw_line(pm, a, b, 3.0, p.accent_ring);
    draw_line(pm, a, b, 1.5, p.accent);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1.0 {
        return;
    }
    let (ux, uy) = (dx / len, dy / len);
    let head = 14.0f32.min(len);
    for sign in [-1.0f32, 1.0] {
        let ang = 0.5 * sign;
        let (s, c) = ang.sin_cos();
        let (hx, hy) = (-(ux * c - uy * s), -(ux * s + uy * c));
        draw_line(pm, b, (b.0 + hx * head, b.1 + hy * head), 2.5, p.accent);
    }
    fill_circle(pm, a.0, a.1, 3.0, p.accent);
}

fn label_anchor<'a>(ctx: &Ctx, g: &'a OverlayGraphic) -> Option<((f32, f32), &'a str)> {
    match g {
        OverlayGraphic::Box { x, y, label: Some(t), .. } => Some((ctx.px(*x, *y), t.as_str())),
        OverlayGraphic::Circle { x, y, radius_px, label: Some(t) } => {
            let (cx, cy) = ctx.px(*x, *y);
            Some(((cx, cy - radius_px.max(3.0) - LABEL_H as f32 - 6.0), t.as_str()))
        }
        OverlayGraphic::Label { x, y, text } => Some((ctx.px(*x, *y), text.as_str())),
        _ => None,
    }
}

fn draw_labels(rgba: &mut [u8], size: (usize, usize), ctx: &Ctx, graphics: &[OverlayGraphic], p: &ThemePalette) {
    let items: Vec<_> = graphics.iter().filter_map(|g| label_anchor(ctx, g)).filter(|(_, t)| !t.is_empty()).collect();
    if items.is_empty() {
        return;
    }
    let font = make_role_font(FontRole::Text, 14, true);
    let mut mask = GdiTextMask::new(MAX_LABEL_W, LABEL_H);
    for ((ax, ay), text) in items {
        let text = mask.truncate(font, text, MAX_LABEL_W - LABEL_PAD * 2);
        let (tw, th) = mask.measure(font, &text);
        let bw = tw + LABEL_PAD * 2;
        let bx = (ax as i32).clamp(0, (size.0 as i32 - bw).max(0));
        let by = (ay as i32).clamp(0, (size.1 as i32 - LABEL_H).max(0));
        {
            let Some(mut pm) = PixmapMut::from_bytes(rgba, size.0 as u32, size.1 as u32) else {
                break;
            };
            fill_rr_border(&mut pm, (bx as f32, by as f32, bw as f32, LABEL_H as f32), 4.0, p.bg_mantle, p.accent_ring);
        }
        let ty = by + (LABEL_H - th) / 2;
        mask.draw_text(rgba, size, font, &text, (bx + LABEL_PAD, ty), p.ink_primary);
    }
    if !font.is_null() {
        unsafe {
            DeleteObject(font as _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_sum(buf: &[u8]) -> u64 {
        buf.iter().skip(3).step_by(4).map(|a| *a as u64).sum()
    }

    #[test]
    fn empty_graphics_leave_canvas_transparent() {
        let mut buf = vec![7u8; 64 * 64 * 4];
        render_overlay(&mut buf, 64, 64, &[]);
        assert_eq!(alpha_sum(&buf), 0);
    }

    #[test]
    fn renders_all_shapes_at_edge_coordinates() {
        let (w, h) = (320u32, 200u32);
        let shapes = vec![
            OverlayGraphic::Box { x: 0.0, y: 0.0, w: 1.5, h: 1.5, label: Some("Edge box".into()) },
            OverlayGraphic::Circle { x: 1.0, y: 1.0, radius_px: 20.0, label: Some("Corner".into()) },
            OverlayGraphic::Arrow { from_x: 0.0, from_y: 1.0, to_x: 1.0, to_y: 0.0 },
            OverlayGraphic::Label { x: 1.0, y: 0.5, text: "Right edge label".into() },
            OverlayGraphic::Box { x: -0.5, y: 0.9, w: 0.0, h: 0.0, label: None },
        ];
        let mut buf = vec![0u8; (w * h * 4) as usize];
        render_overlay(&mut buf, w, h, &shapes);
        assert!(alpha_sum(&buf) > 0);
        for g in &shapes {
            let mut one = vec![0u8; (w * h * 4) as usize];
            render_overlay(&mut one, w, h, std::slice::from_ref(g));
            assert!(alpha_sum(&one) > 0, "{g:?} drew nothing");
        }
    }

    #[test]
    fn renders_session_banner_frame_without_shapes() {
        let (w, h) = (480u32, 240u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let banner = SessionHudBanner {
            label: "DESKTOP CONTROL · LIVE · 3 ACT".into(),
            is_amber: false,
        };
        render_overlay_with_banner(&mut buf, w, h, &[], Some(&banner));
        assert!(alpha_sum(&buf) > 0);
    }
}
