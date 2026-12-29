use tiny_skia::PixmapMut;

use crate::platform::gfx::{blend_premul_pixel, fill_circle, fill_rr, stroke_rr};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{with_alpha, CatppuccinFlavor, ThemePalette, UiAccent};

fn blit_tray_avatar_row(
    rgba: &mut [u8],
    py: usize,
    avatar_rgba: &[u8],
    s: usize,
    sy: usize,
    cx0: f32,
    crop_s: f32,
) -> bool {
    let pad = 3usize;
    let dst = 32 - pad * 2;
    let mut has_px = false;
    for px in 0..dst {
        let sx = ((cx0 + (px as f32 + 0.5) / dst as f32 * crop_s) as usize).min(s - 1);
        let si = (sy * s + sx) * 4;
        if avatar_rgba[si + 3] > 12 {
            has_px = true;
        }
        let di = ((py + pad) * 32 + (px + pad)) * 4;
        blend_premul_pixel(&mut rgba[di..di + 4], &avatar_rgba[si..si + 4]);
    }
    has_px
}

fn blit_tray_avatar(rgba: &mut [u8], avatar_rgba: &[u8], avatar_side: usize) -> bool {
    if avatar_side == 0 || avatar_rgba.len() < avatar_side * avatar_side * 4 {
        return false;
    }
    let dst = 26usize;
    let crop_s = (avatar_side as f32 * 0.70).max(16.0);
    let cx0 = ((avatar_side as f32) - crop_s) * 0.5;
    let cy0 = (avatar_side as f32) * 0.05;
    let mut has_pet_px = false;
    for py in 0..dst {
        let sy = ((cy0 + (py as f32 + 0.5) / dst as f32 * crop_s) as usize).min(avatar_side - 1);
        if blit_tray_avatar_row(rgba, py, avatar_rgba, avatar_side, sy, cx0, crop_s) {
            has_pet_px = true;
        }
    }
    has_pet_px
}

/// Renders a crisp 32x32 premultiplied RGBA icon for Windows System Tray & App Window.
/// Uses the active pet avatar inside a dark squircle badge with accent rim + live status dot,
/// or falls back cleanly to the paw vector emblem.
pub fn render_tray_icon_rgba(avatar_rgba: &[u8], avatar_side: usize, online: bool) -> Vec<u8> {
    let p = ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve);
    let side = 32u32;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    if let Some(mut pm) = PixmapMut::from_bytes(&mut rgba, side, side) {
        let rim = if online {
            with_alpha(p.focus_ring, 210)
        } else {
            with_alpha(p.status_offline_dot, 210)
        };
        fill_rr(&mut pm, (1.0, 1.0, 30.0, 30.0), 8.0, p.bg_mantle);
        stroke_rr(&mut pm, (1.0, 1.0, 30.0, 30.0), 8.0, 1.6, rim);
    }

    let has_pet_px = blit_tray_avatar(&mut rgba, avatar_rgba, avatar_side);

    if let Some(mut pm) = PixmapMut::from_bytes(&mut rgba, side, side) {
        if !has_pet_px {
            draw_icon(
                &mut pm,
                IconKind::Paw,
                16.0,
                16.0,
                15.0,
                with_alpha(p.accent, 240),
            );
        }
        fill_circle(&mut pm, 25.5, 25.5, 4.6, p.avatar_ring_bg);
        let c = if online { p.status_ok } else { p.ink_muted };
        fill_circle(&mut pm, 25.5, 25.5, 3.2, c);
    }
    rgba
}
