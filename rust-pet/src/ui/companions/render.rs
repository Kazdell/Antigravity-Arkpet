use tiny_skia::{Color, FillRule, Paint, PixmapMut, Transform};
use windows_sys::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, HFONT};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::core::persona::ReactionParticle;
use crate::platform::gfx::{
    blit_rgba_premul, compute_alpha_bbox, ellipse, fill_circle, fill_rr, stroke_rr, DibSurface,
    GdiTextMask,
};
use crate::ui::theme::{CatppuccinFlavor, ThemePalette, UiAccent};

#[derive(Default)]
pub struct CachedBadge {
    pub label: String,
    pub status: String,
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

pub fn status_rgb(status: &str) -> Option<(u8, u8, u8)> {
    match status {
        "thinking" => Some((56, 189, 248)),
        "coding" | "running" => Some((52, 211, 153)),
        "waiting" => Some((251, 191, 36)),
        _ => None,
    }
}

fn stamp_halo_around_pixel(
    canvas: &mut [u8],
    csize: (usize, usize),
    base: (i32, i32),
    halo_rgba: [u8; 4],
) {
    const OFFSETS: [(i32, i32); 8] = [
        (-2, 0),
        (2, 0),
        (0, -2),
        (0, 2),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];
    let (cw, ch) = (csize.0 as i32, csize.1 as i32);
    for (ox, oy) in OFFSETS {
        let dx = base.0 + ox;
        let dy = base.1 + oy;
        if dx < 0 || dx >= cw || dy < 0 || dy >= ch {
            continue;
        }
        let di = (dy as usize * csize.0 + dx as usize) * 4;
        if canvas[di + 3] < halo_rgba[3] {
            canvas[di..di + 4].copy_from_slice(&halo_rgba);
        }
    }
}

fn draw_sprite_halo(
    canvas: &mut [u8],
    csize: (usize, usize),
    sprite: &[u8],
    ssize: (usize, usize),
    dst: (i32, i32),
    (hr, hg, hb): (u8, u8, u8),
) {
    let alpha_val = 155u32;
    let halo_rgba = [
        ((hr as u32 * alpha_val + 127) / 255) as u8,
        ((hg as u32 * alpha_val + 127) / 255) as u8,
        ((hb as u32 * alpha_val + 127) / 255) as u8,
        alpha_val as u8,
    ];
    let (sw, sh) = ssize;
    let Some(bbox) = compute_alpha_bbox(sprite, sw, sh) else {
        return;
    };
    let x0 = bbox.x.max(0) as usize;
    let y0 = bbox.y.max(0) as usize;
    let x1 = ((bbox.x + bbox.w) as usize).min(sw);
    let y1 = ((bbox.y + bbox.h) as usize).min(sh);
    let row_stride = sw * 4;
    for sy in y0..y1 {
        let row_off = sy * row_stride;
        for sx in x0..x1 {
            if sprite[row_off + sx * 4 + 3] < 64 {
                continue;
            }
            let is_edge = sx == 0
                || sx + 1 == sw
                || sy == 0
                || sy + 1 == sh
                || sprite[row_off + (sx - 1) * 4 + 3] < 64
                || sprite[row_off + (sx + 1) * 4 + 3] < 64
                || sprite[(sy - 1) * row_stride + sx * 4 + 3] < 64
                || sprite[(sy + 1) * row_stride + sx * 4 + 3] < 64;
            if is_edge {
                stamp_halo_around_pixel(canvas, csize, (dst.0 + sx as i32, dst.1 + sy as i32), halo_rgba);
            }
        }
    }
}

pub fn blit_rgba_premul_with_halo(
    canvas: &mut [u8],
    csize: (usize, usize),
    sprite: &[u8],
    ssize: (usize, usize),
    dst: (i32, i32),
    halo_rgb: Option<(u8, u8, u8)>,
) {
    if let Some(rgb) = halo_rgb {
        draw_sprite_halo(canvas, csize, sprite, ssize, dst, rgb);
    }

    blit_rgba_premul(canvas, csize, sprite, ssize, dst);
}

pub fn draw_shadow_ellipse(
    canvas: &mut [u8],
    csize: (u32, u32),
    cx: f32,
    foot_y: f32,
    pet_w: f32,
    altitude: f32,
) {
    let Some(mut pixmap) = PixmapMut::from_bytes(canvas, csize.0, csize.1) else {
        return;
    };
    let factor = (1.0 - altitude / 420.0).clamp(0.32, 1.0);
    let rx = (pet_w * 0.28 * factor).max(12.0);
    let ry = (5.0 * factor).max(2.5);
    let alpha = (0.34 * factor).clamp(0.08, 0.36);

    if let Some(path) = ellipse(cx, foot_y, rx, ry) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0, 0, 0, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8));
        paint.anti_alias = true;
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn draw_badge_pill(
    canvas: &mut [u8],
    csize: (u32, u32),
    mask: &mut GdiTextMask,
    font_badge: HFONT,
    label: &str,
    status: &str,
) {
    let truncated: String = label.chars().take(18).collect();
    if truncated.is_empty() {
        return;
    }
    let (cw, ch) = csize;
    let (tw, th) = mask.measure(font_badge, &truncated);
    let bw = (tw as f32 + 22.0).min((cw as f32) - 8.0).max(40.0);
    let bh = 18.0f32;
    let bx = ((cw as f32) - bw) * 0.5;
    let by = 4.0f32;
    let dot_col = status_rgb(status).unwrap_or((52, 211, 153));

    let p = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve);
    if let Some(mut pixmap) = PixmapMut::from_bytes(canvas, cw, ch) {
        let badge_bg = [p.avatar_ring_bg[0], p.avatar_ring_bg[1], p.avatar_ring_bg[2], 228];
        fill_rr(&mut pixmap, (bx, by, bw, bh), 9.0, badge_bg);
        stroke_rr(&mut pixmap, (bx, by, bw, bh), 9.0, 1.0, [dot_col.0, dot_col.1, dot_col.2, 180]);
        fill_circle(&mut pixmap, bx + 9.0, by + bh * 0.5, 3.0, [dot_col.0, dot_col.1, dot_col.2, 255]);
    }

    let text_x = (bx + 15.0).round() as i32;
    let text_y = (by + (bh - th as f32) * 0.5).round() as i32;
    mask.draw_text(
        canvas,
        (cw as usize, ch as usize),
        font_badge,
        &truncated,
        (text_x, text_y),
        p.ink_primary,
    );
}

pub fn draw_cached_badge_pill(
    canvas: &mut [u8],
    csize: (u32, u32),
    mask: &mut GdiTextMask,
    font_badge: HFONT,
    label: &str,
    status: &str,
    cache: &mut Option<CachedBadge>,
) {
    const BADGE_H: usize = 26;
    let cw = csize.0 as usize;
    let needs_rebuild = match cache.as_ref() {
        Some(c) => c.w != cw || c.label != label || c.status != status,
        None => true,
    };
    if needs_rebuild {
        let mut buf = cache.take().map(|c| c.rgba).unwrap_or_default();
        buf.resize(cw * BADGE_H * 4, 0);
        buf.fill(0);
        draw_badge_pill(&mut buf, (csize.0, BADGE_H as u32), mask, font_badge, label, status);
        *cache = Some(CachedBadge {
            label: label.to_string(),
            status: status.to_string(),
            w: cw,
            h: BADGE_H,
            rgba: buf,
        });
    }
    if let Some(c) = cache.as_ref() {
        blit_rgba_premul(canvas, (cw, csize.1 as usize), &c.rgba, (c.w, c.h), (0, 0));
    }
}

pub struct SlotRenderCtx<'a> {
    pub win_size: (i32, i32),
    pub win_pos: (i32, i32),
    pub pet_size: i32,
    pub sprite_size: (usize, usize),
    pub foot_off: i32,
    pub sprite_y: i32,
    pub altitude: f32,
    pub show_shadow: bool,
    pub halo_rgb: Option<(u8, u8, u8)>,
    pub badge_label: &'a str,
    pub swarm_status: &'a str,
    pub particles: &'a [ReactionParticle],
    pub font_badge: HFONT,
    pub alpha: u8,
    pub pair_highlight: bool,
}

pub fn render_companion_frame(
    hwnd: HWND,
    surface: &mut DibSurface,
    canvas_rgba: &mut [u8],
    sprite_rgba: &[u8],
    mask: &mut GdiTextMask,
    cached_badge: &mut Option<CachedBadge>,
    ctx: &SlotRenderCtx<'_>,
) {
    let (ww, wh) = ctx.win_size;
    let (cw, ch) = (ww as usize, wh as usize);
    let (sw, sh) = ctx.sprite_size;
    canvas_rgba.fill(0);

    if ctx.show_shadow {
        draw_shadow_ellipse(
            canvas_rgba,
            (cw as u32, ch as u32),
            (ww as f32) * 0.5,
            (ctx.foot_off - 2) as f32,
            ctx.pet_size as f32,
            ctx.altitude,
        );
    }

    let sprite_x = (ww - sw as i32) / 2;
    blit_rgba_premul_with_halo(
        canvas_rgba,
        (cw, ch),
        sprite_rgba,
        (sw, sh),
        (sprite_x, ctx.sprite_y),
        ctx.halo_rgb,
    );

    if !ctx.badge_label.is_empty() {
        draw_cached_badge_pill(
            canvas_rgba,
            (cw as u32, ch as u32),
            mask,
            ctx.font_badge,
            ctx.badge_label,
            ctx.swarm_status,
            cached_badge,
        );
    }

    crate::ui::particles::draw_reaction_particles(canvas_rgba, (cw, ch), ctx.particles);

    if ctx.pair_highlight {
        if let Some(mut pixmap) = PixmapMut::from_bytes(canvas_rgba, cw as u32, ch as u32) {
            stroke_rr(
                &mut pixmap,
                (6.0, 26.0, (ww - 12).max(24) as f32, (wh - 32).max(24) as f32),
                14.0,
                2.0,
                [0, 229, 255, 220],
            );
        }
    }

    present_layered_slot(hwnd, surface, canvas_rgba, ctx.win_pos, ctx.alpha);
}

pub fn present_layered_slot(
    hwnd: HWND,
    surface: &mut DibSurface,
    canvas_rgba: &[u8],
    pos: (i32, i32),
    alpha: u8,
) {
    surface.present_rgba(canvas_rgba);
    let pt_dst = POINT { x: pos.0, y: pos.1 };
    let sz = SIZE { cx: surface.w, cy: surface.h };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            std::ptr::null_mut(),
            &pt_dst,
            &sz,
            surface.hdc,
            &pt_src,
            0 as COLORREF,
            &blend,
            ULW_ALPHA,
        );
    }
}
