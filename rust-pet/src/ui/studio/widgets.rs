use std::path::Path;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::engine::catalog::CatalogVariant;
use crate::platform::gfx::{
    blit_rgba_premul_clipped, fill_rr, fill_rr_border, fill_rr_vgrad, stroke_top_rim, RectI,
};

use super::icons::{draw_icon, IconKind};
use super::theme::*;
use super::{HitCmd, HitZone, StudioWindow};

#[derive(Clone, Copy)]
pub(super) enum BtnTone {
    PrimaryCta,
    AccentOutline,
    SoftActive,
    SoftSuccess,
    Secondary,
}

impl StudioWindow {
    pub(super) fn with_pm(&mut self, f: impl FnOnce(&mut PixmapMut)) {
        if let Some(mut pm) =
            PixmapMut::from_bytes(&mut self.canvas, self.win_w as u32, self.win_h as u32)
        {
            f(&mut pm);
        }
    }

    pub(super) fn zone(&mut self, rect: RectI, cmd: HitCmd) {
        self.zones.push(HitZone { rect, cmd });
    }

    pub(super) fn measure(&self, font: HFONT, text: &str) -> (i32, i32) {
        self.tmask.measure(font, text)
    }

    pub(super) fn truncate(&self, font: HFONT, text: &str, max_w: i32) -> String {
        self.tmask.truncate(font, text, max_w)
    }

    pub(super) fn draw_text_clipped(
        &mut self,
        font: HFONT,
        text: &str,
        dst_x: i32,
        dst_y: i32,
        color: [u8; 4],
        clip: RectI,
    ) {
        self.tmask.draw_text_clipped(
            &mut self.canvas,
            (self.win_w as usize, self.win_h as usize),
            (font, color),
            text,
            (dst_x, dst_y),
            clip,
        );
    }

    pub(super) fn draw_text(
        &mut self,
        font: HFONT,
        text: &str,
        dst_x: i32,
        dst_y: i32,
        color: [u8; 4],
    ) {
        self.tmask.draw_text(
            &mut self.canvas,
            (self.win_w as usize, self.win_h as usize),
            font,
            text,
            (dst_x, dst_y),
            color,
        );
    }

    pub(super) fn blit_rgba_clipped(
        &mut self,
        src: &[u8],
        sw: usize,
        sh: usize,
        dst_x: i32,
        dst_y: i32,
        clip: RectI,
    ) {
        blit_rgba_premul_clipped(
            &mut self.canvas,
            (self.win_w as usize, self.win_h as usize),
            src,
            (sw, sh),
            (dst_x, dst_y),
            clip,
        );
    }

    pub(super) fn load_thumb_44(&mut self, v: &CatalogVariant) -> Option<Vec<u8>> {
        if let Some(entry) = self.thumb_cache.get(&v.id) {
            return entry.clone();
        }
        let path = v.avatar_path.as_ref()?;
        let loaded = decode_scaled_png_rgba(path, 44);
        self.thumb_cache.insert(v.id.clone(), loaded.clone());
        loaded
    }

    pub(super) fn draw_icon_btn(&mut self, r: &RectI, ico: IconKind, col: [u8; 4]) {
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            if hov {
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 5.0, BG_BTN_HOV);
            }
            draw_icon(
                pm,
                ico,
                r.x as f32 + r.w as f32 * 0.5,
                r.y as f32 + r.h as f32 * 0.5,
                12.5,
                col,
            );
        });
    }

    pub(super) fn draw_pill_btn(
        &mut self,
        r: &RectI,
        label: &str,
        tone: BtnTone,
        ico: Option<IconKind>,
    ) {
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let rect_f = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
        self.with_pm(|pm| match tone {
            BtnTone::PrimaryCta => {
                let top = if hov { [89, 154, 252, 255] } else { ACCENT_TOP };
                let bot = if hov { [46, 111, 242, 255] } else { ACCENT_BOT };
                fill_rr_vgrad(pm, rect_f, 8.0, top, bot);
                stroke_top_rim(pm, rect_f, 8.0, TOP_RIM_CTA);
            }
            BtnTone::AccentOutline => {
                let bg = if hov { [38, 56, 88, 250] } else { [28, 40, 64, 245] };
                let brd = if hov { [96, 165, 250, 210] } else { [96, 165, 250, 135] };
                fill_rr_border(pm, rect_f, 8.0, bg, brd);
                stroke_top_rim(pm, rect_f, 8.0, TOP_RIM_CTA);
            }
            BtnTone::SoftActive => {
                fill_rr(pm, rect_f, 7.0, if hov { ACCENT_SOFT_HOV } else { ACCENT_SOFT_BG });
            }
            BtnTone::SoftSuccess => {
                fill_rr(pm, rect_f, 8.0, OK_SOFT_BG);
            }
            BtnTone::Secondary => {
                fill_rr(pm, rect_f, 7.0, if hov { BG_BTN_HOV } else { BG_BTN });
                if hov {
                    stroke_top_rim(pm, rect_f, 7.0, TOP_RIM);
                }
            }
        });

        let fg = match tone {
            BtnTone::PrimaryCta | BtnTone::AccentOutline => [255, 255, 255, 255],
            BtnTone::SoftActive => ACCENT_SOFT_FG,
            BtnTone::SoftSuccess => OK_FG,
            BtnTone::Secondary => {
                if hov {
                    INK_PRIMARY
                } else {
                    INK_SECONDARY
                }
            }
        };
        let ico_gap = if ico.is_some() { 18 } else { 0 };
        let trunc = self.truncate(self.font_small, label, (r.w - ico_gap - 12).max(16));
        let (tw, th) = self.measure(self.font_small, &trunc);
        let total_w = tw + ico_gap;
        let start_x = r.x + ((r.w - total_w) / 2).max(6);
        if let Some(ic) = ico {
            self.with_pm(|pm| {
                draw_icon(
                    pm,
                    ic,
                    start_x as f32 + 7.0,
                    r.y as f32 + r.h as f32 * 0.5,
                    13.0,
                    fg,
                )
            });
        }
        self.draw_text_clipped(
            self.font_small,
            &trunc,
            start_x + ico_gap,
            r.y + ((r.h - th) / 2).max(2),
            fg,
            *r,
        );
    }
}

fn decode_scaled_png_rgba(path: &Path, target: usize) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(file);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let mut out = vec![0u8; target * target * 4];
    for dy in 0..target {
        let sy = (dy * h) / target;
        for dx in 0..target {
            let sx = (dx * w) / target;
            let (r, g, b, a) = match info.color_type {
                png::ColorType::Rgba => {
                    let i = (sy * w + sx) * 4;
                    (buf[i], buf[i + 1], buf[i + 2], buf[i + 3])
                }
                png::ColorType::Rgb => {
                    let i = (sy * w + sx) * 3;
                    (buf[i], buf[i + 1], buf[i + 2], 255)
                }
                _ => return None,
            };
            let di = (dy * target + dx) * 4;
            let au = a as u32;
            out[di] = ((r as u32 * au + 127) / 255) as u8;
            out[di + 1] = ((g as u32 * au + 127) / 255) as u8;
            out[di + 2] = ((b as u32 * au + 127) / 255) as u8;
            out[di + 3] = a;
        }
    }
    Some(out)
}
