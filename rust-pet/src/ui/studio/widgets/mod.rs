pub(in crate::ui::studio) mod anim;
mod controls;
pub(in crate::ui::studio) mod debug_overlay;
mod edit;
pub(in crate::ui::studio) mod overlay_state;
pub(crate) mod view_model;
pub(in crate::ui::studio) use popovers::CmdPaletteEntry;
pub(in crate::ui::studio) mod popovers;
mod settings_card;
mod sidebar;
mod status_badge;
pub(in crate::ui::studio) mod text_cache;
pub(in crate::ui::studio) mod toast_host;
pub(in crate::ui::studio) use anim::TIMER_STUDIO_ANIM;
pub(in crate::ui::studio) use settings_card::SettingsCardSpec;
pub(in crate::ui::studio) use status_badge::BadgeTone;

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

use tiny_skia::PixmapMut;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::core::thumb_io::{decode_png_rgba, write_unpremul_rgba_png, DecodedImage};
use crate::engine::catalog::CatalogVariant;
use crate::engine::poses::CustomPoseStore;
use crate::engine::PetPlayer;
use crate::platform::gfx::{
    blit_rgba_premul_clipped, fill_circle, fill_rr, fill_rr_border, RectI,
};

use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};
use super::{CatalogArtMode, HitCmd, HitZone, ScrollTarget, ScrollbarHit, StudioWindow, WM_APP_THUMB_READY};

#[derive(Clone, Copy)]
pub(super) enum BtnTone {
    PrimaryCta,
    AccentOutline,
    SoftActive,
    StopAction,
    Secondary,
}

impl StudioWindow {
    #[inline]
    pub(in crate::ui::studio) fn intersect_rect(r: RectI, clip: RectI) -> Option<RectI> {
        let x0 = r.x.max(clip.x);
        let y0 = r.y.max(clip.y);
        let x1 = (r.x + r.w).min(clip.x + clip.w);
        let y1 = (r.y + r.h).min(clip.y + clip.h);
        (x1 > x0 && y1 > y0).then_some(RectI::new(x0, y0, x1 - x0, y1 - y0))
    }

    pub(super) fn with_pm(&mut self, f: impl FnOnce(&mut PixmapMut)) {
        let bw = self.surf.w.max(self.win_w).max(1) as u32;
        let bh = self.surf.h.max(self.win_h).max(1) as u32;
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.canvas, bw, bh) {
            f(&mut pm);
        }
    }

    pub(super) fn zone(&mut self, rect: RectI, cmd: HitCmd) {
        if !self.preserve_zones_on_partial {
            self.zones.push(HitZone { rect, cmd });
        }
    }

    #[inline]
    fn font_slot_id(&self, font: HFONT) -> u8 {
        if font == self.font_h1 {
            0
        } else if font == self.font_h2 {
            1
        } else if font == self.font_body {
            2
        } else if font == self.font_small {
            3
        } else if font == self.font_badge {
            4
        } else if font == self.font_mono {
            5
        } else {
            u8::MAX
        }
    }

    pub(super) fn measure(&self, font: HFONT, text: &str) -> (i32, i32) {
        let fid = self.font_slot_id(font);
        self.text_cache
            .borrow_mut()
            .measure_or_insert(fid, text, || self.tmask.measure(font, text))
    }

    /// Active theme preset + accent palette for this Studio window.
    pub(in crate::ui::studio) fn palette(&self) -> ThemePalette {
        ThemePalette::for_theme(self.effective_theme(), self.settings.ui_accent)
    }

    pub(super) fn draw_scrollbar(
        &mut self,
        target: ScrollTarget,
        area: RectI,
        scroll: i32,
        max_scroll: i32,
        view_h: i32,
    ) {
        if max_scroll <= 0 || area.h < self.dpi_scale.dp(40) {
            return;
        }
        let sc = self.dpi_scale;
        let p = self.palette();
        let track = RectI::new(area.x + area.w - sc.dp(10), area.y + sc.dp(4), sc.dp(6), area.h - sc.dp(8));
        let total_h = (view_h + max_scroll).max(1) as f32;
        let thumb_h = ((view_h as f32 / total_h) * track.h as f32).clamp(sc.dpf(28.0).min(track.h as f32), track.h as f32);
        let avail = (track.h as f32 - thumb_h).max(1.0);
        let frac = (scroll.clamp(0, max_scroll) as f32) / (max_scroll.max(1) as f32);
        let thumb_y = track.y as f32 + frac * avail;
        let thumb = RectI::new(
            track.x - sc.dp(2),
            thumb_y.round() as i32,
            track.w + sc.dp(4),
            thumb_h.round() as i32,
        );
        let is_drag = self.scroll_drag.is_some_and(|sd| sd.target == target);
        let hov = thumb.contains(self.hover_pt.0, self.hover_pt.1)
            || RectI::new(track.x - sc.dp(4), track.y, track.w + sc.dp(8), track.h)
                .contains(self.hover_pt.0, self.hover_pt.1);
        let thumb_col = if is_drag {
            p.accent
        } else if hov {
            p.accent_soft_fg
        } else {
            p.ink_muted
        };
        let srad = sc.dpf(RAD_CTRL);
        self.with_pm(|pm| {
            fill_rr(pm, (track.x as f32, track.y as f32, track.w as f32, track.h as f32), srad, p.bg_base);
            fill_rr(pm, (track.x as f32, thumb_y, track.w as f32, thumb_h), srad, thumb_col);
        });
        if !self.preserve_zones_on_partial {
        self.scrollbar_tracks.push(ScrollbarHit {
            target,
            track,
            thumb,
            max_scroll,
        });
        }
    }

    pub(super) fn truncate(&self, font: HFONT, text: &str, max_w: i32) -> String {
        let fid = self.font_slot_id(font);
        self.text_cache
            .borrow_mut()
            .truncate_or_insert(fid, max_w, text, || self.tmask.truncate(font, text, max_w))
    }

    #[allow(dead_code, clippy::too_many_arguments)]
    pub(in crate::ui::studio) fn draw_text_truncated(
        &mut self,
        font: HFONT,
        text: &str,
        max_w: i32,
        dst_x: i32,
        dst_y: i32,
        color: [u8; 4],
        clip: RectI,
    ) {
        let (w, _) = self.measure(font, text);
        if w <= max_w {
            self.draw_text_clipped(font, text, dst_x, dst_y, color, clip);
        } else {
            let truncated = self.truncate(font, text, max_w);
            self.draw_text_clipped(font, &truncated, dst_x, dst_y, color, clip);
        }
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
            (self.surf.w.max(self.win_w) as usize, self.surf.h.max(self.win_h) as usize),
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
            (self.surf.w.max(self.win_w) as usize, self.surf.h.max(self.win_h) as usize),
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
            (self.surf.w.max(self.win_w) as usize, self.surf.h.max(self.win_h) as usize),
            src,
            (sw, sh),
            (dst_x, dst_y),
            clip,
        );
    }

    fn load_model_thumb(&mut self, v: &CatalogVariant, chibi_path: &Path, target: usize) -> Option<Arc<[u8]>> {
        if chibi_path.is_file() {
            return decode_scaled_png_rgba_fit(chibi_path, target, false).map(Arc::from);
        }
        if let Some(av) = v.avatar_path.as_ref() {
            if let Some(img) = decode_png_rgba(av) {
                if !is_portrait_decoded(&img) {
                    return scale_decoded_rgba_fit(&img, target, false).map(Arc::from);
                }
            }
        }
        if v.is_baked {
            self.enqueue_chibi_thumb(v);
        }
        None
    }

    fn load_portrait_thumb(&mut self, v: &CatalogVariant, chibi_path: &Path, target: usize) -> Option<Arc<[u8]>> {
        if let Some(p) = v.portrait_path.as_deref() {
            return decode_scaled_png_rgba_fit(p, target, true).map(Arc::from);
        }
        if let Some(av) = v.avatar_path.as_deref() {
            let av_img = decode_png_rgba(av);
            if let Some(ref img) = av_img {
                if is_portrait_decoded(img) {
                    return scale_decoded_rgba_fit(img, target, true).map(Arc::from);
                }
            }
            if chibi_path.is_file() {
                return decode_scaled_png_rgba_fit(chibi_path, target, true).map(Arc::from);
            }
            if let Some(ref img) = av_img {
                return scale_decoded_rgba_fit(img, target, true).map(Arc::from);
            }
        } else if chibi_path.is_file() {
            return decode_scaled_png_rgba_fit(chibi_path, target, true).map(Arc::from);
        }
        if v.is_baked {
            self.enqueue_chibi_thumb(v);
        }
        None
    }

    /// Loads a cached transparent chibi model thumbnail strictly under the `|m|` key.
    /// Stores `None` when not yet baked so `WM_APP_THUMB_READY` evicts it and swaps in the chibi PNG.
    pub(in crate::ui::studio) fn load_model_thumb_cached(
        &mut self,
        v: &CatalogVariant,
        target: usize,
    ) -> Option<Arc<[u8]>> {
        let key = format!("{}|m|{}", v.id, target);
        if let Some(entry) = self.thumb_cache.get(&key) {
            let hit = entry.clone();
            Self::touch_thumb_lru(&mut self.thumb_cache_order, &key);
            return hit;
        }
        let chibi_path = self
            .rig_data
            .join("ark-models")
            .join("thumbs_chibi")
            .join(format!("{}.png", v.safe_key));
        let loaded = self.load_model_thumb(v, &chibi_path, target);
        Self::insert_thumb_with_budget(
            &mut self.thumb_cache,
            &mut self.thumb_cache_order,
            &mut self.thumb_cache_bytes,
            key,
            loaded.clone(),
        );
        loaded
    }

    pub(super) fn load_catalog_thumb(&mut self, v: &CatalogVariant, target: usize) -> Option<Arc<[u8]>> {
        let mode_tag = match self.cat_art_mode {
            CatalogArtMode::Model => "m",
            CatalogArtMode::Portrait => "p",
        };
        let key = format!("{}|{}|{}", v.id, mode_tag, target);
        if let Some(entry) = self.thumb_cache.get(&key) {
            let hit = entry.clone();
            Self::touch_thumb_lru(&mut self.thumb_cache_order, &key);
            return hit;
        }

        let chibi_path = self
            .rig_data
            .join("ark-models")
            .join("thumbs_chibi")
            .join(format!("{}.png", v.safe_key));

        let loaded = match self.cat_art_mode {
            CatalogArtMode::Model => self.load_model_thumb(v, &chibi_path, target),
            CatalogArtMode::Portrait => self.load_portrait_thumb(v, &chibi_path, target),
        };

        Self::insert_thumb_with_budget(
            &mut self.thumb_cache,
            &mut self.thumb_cache_order,
            &mut self.thumb_cache_bytes,
            key,
            loaded.clone(),
        );
        loaded
    }

    fn enqueue_chibi_thumb(&mut self, v: &CatalogVariant) {
        if !self.pending_chibi.insert(v.id.clone()) {
            return;
        }
        if self.chibi_tx.is_none() && !self.hwnd.is_null() {
            self.chibi_tx = Some(spawn_chibi_worker(
                self.cache_root.clone(),
                self.rig_data.join("ark-models").join("thumbs_chibi"),
                Arc::clone(&self.poses),
                self.hwnd as usize,
            ));
        }
        if let Some(tx) = &self.chibi_tx {
            let _ = tx.send((v.id.clone(), v.safe_key.clone()));
        }
    }

    pub(super) fn draw_icon_btn(&mut self, r: &RectI, ico: IconKind, col: [u8; 4]) {
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let hf = self.anim_hover_factor(r);
        let sc = self.dpi_scale;
        let mut hc = self.palette().bg_surface1;
        self.with_pm(|pm| {
            if hov {
                hc[3] = (hc[3] as f32 * hf).round().clamp(0.0, 255.0) as u8;
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), hc);
            }
            draw_icon(
                pm,
                ico,
                r.x as f32 + r.w as f32 * 0.5,
                r.y as f32 + r.h as f32 * 0.5,
                sc.dpf(12.5),
                col,
            );
        });
    }

    fn draw_pill_btn_bg(&mut self, r: &RectI, tone: BtnTone, hov: bool) -> [u8; 4] {
        let rect_f = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
        let rad_card = self.dpi_scale.dpf(RAD_CARD);
        let rad_ctrl = self.dpi_scale.dpf(RAD_CTRL);
        let hf = if hov { self.anim_hover_factor(r) } else { 0.0 };
        let p = self.palette();
        let mix = Self::lerp_rgba;
        self.with_pm(|pm| match tone {
            BtnTone::PrimaryCta => {
                fill_rr(pm, rect_f, rad_card, mix(p.accent, p.accent_hov, hf));
            }
            BtnTone::AccentOutline => {
                let bg = mix(p.accent_soft_bg, p.accent_soft_hov, hf);
                let brd = mix(p.accent_ring, p.accent_hov, hf);
                fill_rr_border(pm, rect_f, rad_card, bg, brd);
            }
            BtnTone::SoftActive => {
                fill_rr_border(pm, rect_f, rad_ctrl, mix(p.accent_soft_bg, p.accent_soft_hov, hf), p.accent_ring);
            }
            BtnTone::StopAction => {
                let brd = mix(p.border_control, p.status_danger, hf);
                fill_rr_border(pm, rect_f, rad_ctrl, mix(p.bg_surface0, p.danger_soft_bg, hf), brd);
            }
            BtnTone::Secondary => {
                let bg = mix(p.bg_surface0, p.bg_surface1, hf);
                let brd = mix(p.border_subtle, p.border_control, hf);
                fill_rr_border(pm, rect_f, rad_ctrl, bg, brd);
            }
        });
        match tone {
            BtnTone::PrimaryCta => p.ink_on_accent,
            BtnTone::AccentOutline => p.accent_soft_fg,
            BtnTone::SoftActive => p.accent_soft_fg,
            BtnTone::StopAction => if hov { p.status_danger } else { p.ink_secondary },
            BtnTone::Secondary => if hov { p.ink_primary } else { p.ink_secondary },
        }
    }

    pub(super) fn draw_pill_btn(
        &mut self,
        r: &RectI,
        label: &str,
        tone: BtnTone,
        ico: Option<IconKind>,
    ) {
        self.draw_pill_btn_clipped(r, label, tone, ico, None);
    }

    pub(super) fn draw_pill_btn_clipped(
        &mut self,
        r: &RectI,
        label: &str,
        tone: BtnTone,
        ico: Option<IconKind>,
        clip: Option<RectI>,
    ) {
        let vis = match clip {
            Some(c) => {
                let x0 = r.x.max(c.x);
                let y0 = r.y.max(c.y);
                let x1 = (r.x + r.w).min(c.x + c.w);
                let y1 = (r.y + r.h).min(c.y + c.h);
                if x1 <= x0 || y1 <= y0 {
                    return;
                }
                RectI::new(x0, y0, x1 - x0, y1 - y0)
            }
            None => *r,
        };
        let hov = vis.contains(self.hover_pt.0, self.hover_pt.1);
        let sc = self.dpi_scale;
        let fg = self.draw_pill_btn_bg(&vis, tone, hov);
        let ico_gap = if ico.is_some() { sc.dp(18) } else { 0 };
        let trunc = self.truncate(self.font_small, label, (r.w - ico_gap - sc.dp(12)).max(sc.dp(16)));
        let (tw, th) = self.measure(self.font_small, &trunc);
        let total_w = tw + ico_gap;
        let start_x = r.x + ((r.w - total_w) / 2).max(sc.dp(6));
        if let Some(ic) = ico {
            let ic_x = start_x + sc.dp(7);
            let ic_y = r.y + r.h / 2;
            let ic_pad = sc.dp(6);
            if ic_x - ic_pad >= vis.x && ic_x + ic_pad <= vis.x + vis.w && ic_y - ic_pad >= vis.y && ic_y + ic_pad <= vis.y + vis.h {
                self.with_pm(|pm| {
                    draw_icon(pm, ic, ic_x as f32, r.y as f32 + r.h as f32 * 0.5, sc.dpf(13.0), fg)
                });
            }
        }
        self.draw_text_clipped(
            self.font_small,
            &trunc,
            start_x + ico_gap,
            r.y + ((r.h - th) / 2).max(2),
            fg,
            vis,
        );
    }

    /// Draws a thin tiny_skia click-to-jump slider with a cyan knob dot and optional fine-step `-`/`+` buttons.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_slider_row(
        &mut self,
        row: RectI,
        clip: RectI,
        label: &str,
        value_txt: &str,
        ratio: f32,
        cmd: HitCmd,
        step_cmds: Option<(HitCmd, HitCmd)>,
    ) {
        if row.y < clip.y + 2 || row.y + row.h > clip.y + clip.h - 2 {
            return;
        }
        let sc = self.dpi_scale;
        let val_w = sc.dp(46);
        let step_w = sc.dp(22);
        let gap = sc.dp(4);
        let val_x = row.x + row.w - val_w - sc.dp(12);
        let has_steps = step_cmds.is_some();
        let plus_x = val_x - if has_steps { step_w + gap } else { 0 };
        let track_w = sc.dp(if has_steps { 104 } else { 132 }).min((row.w - sc.dp(190)).max(sc.dp(64)));
        let track_x = plus_x - track_w - gap;
        let left_bound = if has_steps { track_x - step_w - gap } else { track_x };
        if let Some((minus_cmd, plus_cmd)) = step_cmds {
            let bh = sc.dp(22).min(row.h - sc.dp(6));
            let by = row.y + (row.h - bh) / 2;
            let mr = RectI::new(left_bound, by, step_w, bh);
            let pr = RectI::new(plus_x, by, step_w, bh);
            self.draw_pill_btn(&mr, "-", BtnTone::Secondary, None);
            self.zone(mr, minus_cmd);
            self.draw_pill_btn(&pr, "+", BtnTone::Secondary, None);
            self.zone(pr, plus_cmd);
        }
        let lbl_tr = self.truncate(self.font_small, label, (left_bound - row.x - sc.dp(20)).max(40));
        let (_, lh) = self.measure(self.font_small, &lbl_tr);
        self.draw_text_clipped(
            self.font_small,
            &lbl_tr,
            row.x + sc.dp(14),
            row.y + (row.h - lh) / 2,
            self.palette().ink_primary,
            clip,
        );
        let hit_r = RectI::new(track_x, row.y + sc.dp(4), track_w, (row.h - sc.dp(8)).max(sc.dp(18)));
        let hov = hit_r.contains(self.hover_pt.0, self.hover_pt.1);
        let clamped = ratio.clamp(0.0, 1.0);
        let th = sc.dpf(4.0);
        let ty = row.y as f32 + (row.h as f32 - th) * 0.5;
        let knob_r = sc.dpf(if hov { 6.5 } else { 5.5 });
        let knob_x = track_x as f32 + knob_r + clamped * (track_w as f32 - knob_r * 2.0).max(1.0);
        let knob_y = row.y as f32 + row.h as f32 * 0.5;
        let fill_w = (knob_x - track_x as f32).max(th);
        let p = self.palette();
        self.with_pm(|pm| {
            fill_rr(pm, (track_x as f32, ty, track_w as f32, th), th * 0.5, p.bg_surface1);
            fill_rr(pm, (track_x as f32, ty, fill_w, th), th * 0.5, p.accent);
            fill_circle(pm, knob_x, knob_y, knob_r, if hov { p.accent_hov } else { p.accent });
            fill_circle(pm, knob_x, knob_y, knob_r * 0.42, p.ink_on_accent);
        });
        self.zone(hit_r, cmd);
        let (vw, vh) = self.measure(self.font_mono, value_txt);
        self.draw_text_clipped(
            self.font_mono,
            value_txt,
            val_x + (val_w - vw).max(0),
            row.y + (row.h - vh) / 2,
            self.palette().ink_secondary,
            clip,
        );
    }
}

/// Distinguishes square bust portraits (`180x180`, opaque bottom edge) from transparent Chibi crops.
fn is_portrait_decoded(img: &DecodedImage) -> bool {
    if img.w != img.h || img.w < 170 {
        return false;
    }
    let bot_idx = ((img.h - 2) * img.w + (img.w / 2)) * 4 + 3;
    img.rgba.get(bot_idx).copied().unwrap_or(0) >= 180
}

fn sample_premul_bilinear(img: &DecodedImage, fx: f32, fy: f32) -> [f32; 4] {
    let max_x = (img.w - 1) as f32;
    let max_y = (img.h - 1) as f32;
    let cx = fx.clamp(0.0, max_x);
    let cy = fy.clamp(0.0, max_y);
    let x0 = cx.floor() as usize;
    let y0 = cy.floor() as usize;
    let x1 = (x0 + 1).min(img.w - 1);
    let y1 = (y0 + 1).min(img.h - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;

    let read_premul = |x: usize, y: usize| -> [f32; 4] {
        let i = (y * img.w + x) * 4;
        let a = img.rgba[i + 3] as f32;
        let af = a / 255.0;
        [
            img.rgba[i] as f32 * af,
            img.rgba[i + 1] as f32 * af,
            img.rgba[i + 2] as f32 * af,
            a,
        ]
    };

    let p00 = read_premul(x0, y0);
    let p10 = read_premul(x1, y0);
    let p01 = read_premul(x0, y1);
    let p11 = read_premul(x1, y1);
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * tx;
        let bot = p01[c] + (p11[c] - p01[c]) * tx;
        out[c] = top + (bot - top) * ty;
    }
    out
}

fn rounded_rect_alpha(x: usize, y: usize, side: usize, radius: f32) -> f32 {
    let fx = x as f32 + 0.5;
    let fy = y as f32 + 0.5;
    let s = side as f32;
    if (fx >= radius && fx <= s - radius) || (fy >= radius && fy <= s - radius) {
        return 1.0;
    }
    let cx = fx.clamp(radius, s - radius);
    let cy = fy.clamp(radius, s - radius);
    let dx = fx - cx;
    let dy = fy - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    if dist <= radius - 0.5 {
        1.0
    } else if dist >= radius + 0.5 {
        0.0
    } else {
        (radius + 0.5 - dist).clamp(0.0, 1.0)
    }
}

fn scale_decoded_rgba_fit(img: &DecodedImage, target: usize, rounded: bool) -> Option<Vec<u8>> {
    if target == 0 {
        return None;
    }
    let scale = (target as f32 / img.w as f32).min(target as f32 / img.h as f32);
    let dst_w = ((img.w as f32 * scale).round() as usize).clamp(1, target);
    let dst_h = ((img.h as f32 * scale).round() as usize).clamp(1, target);
    let ox = (target - dst_w) / 2;
    let oy = (target - dst_h) / 2;
    let radius = (target as f32 * 0.16).max(4.0);

    let mut out = vec![0u8; target * target * 4];
    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * img.h as f32 / dst_h as f32) - 0.5;
        let ty = oy + dy;
        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) * img.w as f32 / dst_w as f32) - 0.5;
            let tx = ox + dx;
            let mut px = sample_premul_bilinear(img, sx, sy);
            if rounded {
                let mask = rounded_rect_alpha(tx, ty, target, radius);
                for c in &mut px {
                    *c *= mask;
                }
            }
            let di = (ty * target + tx) * 4;
            out[di] = px[0].round().clamp(0.0, 255.0) as u8;
            out[di + 1] = px[1].round().clamp(0.0, 255.0) as u8;
            out[di + 2] = px[2].round().clamp(0.0, 255.0) as u8;
            out[di + 3] = px[3].round().clamp(0.0, 255.0) as u8;
        }
    }
    Some(out)
}

pub(crate) fn decode_scaled_png_rgba_fit(path: &Path, target: usize, rounded: bool) -> Option<Vec<u8>> {
    let img = decode_png_rgba(path)?;
    scale_decoded_rgba_fit(&img, target, rounded)
}

fn spawn_chibi_worker(
    cache_root: PathBuf,
    chibi_dir: PathBuf,
    poses: Arc<CustomPoseStore>,
    notify_hwnd: usize,
) -> mpsc::Sender<(String, String)> {
    let (tx, rx) = mpsc::channel::<(String, String)>();
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&chibi_dir);
        let mut rgba = Vec::new();
        while let Ok((vid, safe_key)) = rx.recv() {
            let out_path = chibi_dir.join(format!("{safe_key}.png"));
            if !out_path.is_file() {
                let mut player = PetPlayer::load_by_id(&vid, &cache_root, &poses);
                if !matches!(player, PetPlayer::None) {
                    player.step_and_render_rgba("idle", 0.05, false, 128, 128, &mut rgba);
                    let _ = write_unpremul_rgba_png(&out_path, 128, 128, &rgba);
                }
            }
            if notify_hwnd != 0 {
                unsafe {
                    PostMessageW(notify_hwnd as HWND, WM_APP_THUMB_READY, 0, 0);
                }
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_decode_scaled_png_rgba_fit_preserves_aspect_ratio() {
        let path = std::env::temp_dir().join(format!("rust_pet_aspect_{}.png", std::process::id()));
        // 10x20 tall opaque sprite should fit centered horizontally (x in 5..15) inside 20x20.
        let straight = vec![255u8; 10 * 20 * 4];
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 10, 20);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&straight).unwrap();

        let fitted = decode_scaled_png_rgba_fit(&path, 20, false).unwrap();
        assert_eq!(fitted.len(), 20 * 20 * 4);
        assert_eq!(fitted[3], 0); // top-left padding must stay transparent
        assert_eq!(fitted[(10 * 20 + 10) * 4 + 3], 255); // center must be opaque
        let _ = std::fs::remove_file(&path);
    }
}
