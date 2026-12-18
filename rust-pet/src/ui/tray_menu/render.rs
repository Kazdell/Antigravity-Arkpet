use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use super::{HitAction, HitZone, MenuPage, TrayAction, TrayMenuSnapshot};
use crate::platform::gfx::{
    blend_premul_pixel, draw_line, fill_circle, fill_rr, fill_rr_vgrad, stroke_rr,
    stroke_top_rim, GdiTextMask, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    DpiScale, ACCENT_BOT, ACCENT_SOFT_BG, ACCENT_SOFT_FG, ACCENT_SOFT_HOV, ACCENT_TOP,
    AVATAR_RING_BG, BG_BTN, BG_BTN_HOV, BG_CARD, BG_CARD_SEL, BG_INSET, ERR_BG, FOCUS_RING,
    HAIRLINE, HOVER_ROW_BG, INK_MUTED, INK_ON_ACCENT, INK_PRIMARY, INK_SECONDARY, OK_FG, RAD_CARD,
    RAD_CTRL, RARITY_BOSS, SEMANTIC_DANGER, STATUS_OFFLINE_DOT, TOGGLE_ON_BG, TOP_RIM, TOP_RIM_CTA,
    WARN_FG,
};

pub(super) const fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
}

pub(super) const fn with_alpha(c: [u8; 4], a: u8) -> [u8; 4] {
    [c[0], c[1], c[2], a]
}

pub(super) struct TrayFonts {
    pub title: HFONT,
    pub item: HFONT,
    pub sub: HFONT,
    pub mono: HFONT,
    pub badge: HFONT,
}

pub(super) struct TrayRenderCtx<'a> {
    pub canvas: &'a mut Vec<u8>,
    pub win_w: i32,
    pub win_h: i32,
    pub scale: DpiScale,
    pub hover_idx: Option<usize>,
    pub zones: &'a mut Vec<HitZone>,
    pub tmask: &'a mut GdiTextMask,
    pub fonts: &'a TrayFonts,
}

impl<'a> TrayRenderCtx<'a> {
    #[inline]
    pub fn dp(&self, v: i32) -> i32 {
        self.scale.dp(v)
    }

    fn csize(&self) -> (usize, usize) {
        (self.win_w as usize, self.win_h as usize)
    }

    pub fn draw_text(&mut self, font: HFONT, text: &str, pos: (i32, i32), color: [u8; 4]) {
        let cs = self.csize();
        self.tmask.draw_text(self.canvas, cs, font, text, pos, color);
    }

    pub fn draw_subpage_header(&mut self, title: &str) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let pad = sc.dpf(10.0);
        let hdr_h = sc.dpf(34.0);
        let rad = sc.dpf(RAD_CTRL);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            let bg = if hovered { with_alpha(BG_BTN_HOV, 245) } else { with_alpha(BG_CARD, 245) };
            fill_rr(&mut pm, (pad, pad, self.win_w as f32 - pad * 2.0, hdr_h), rad, bg);
            stroke_top_rim(&mut pm, (pad, pad, self.win_w as f32 - pad * 2.0, hdr_h), rad, TOP_RIM);
            draw_icon(
                &mut pm,
                IconKind::Back,
                sc.dpf(24.0),
                sc.dpf(27.0),
                sc.dpf(14.5),
                with_alpha(ACCENT_SOFT_FG, 240),
            );
        }
        self.draw_text(self.fonts.title, title, (sc.dp(40), sc.dp(18)), INK_PRIMARY);
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), sc.dp(10), self.win_w - sc.dp(20), sc.dp(34)),
            action: HitAction::GoPage(MenuPage::Main),
        });
    }

    fn draw_header_pill_bg(
        pm: &mut PixmapMut,
        rect: RectI,
        icon: IconKind,
        is_accent: bool,
        hovered: bool,
        scale: DpiScale,
    ) {
        let r = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
        let ix = (rect.x + scale.dp(14)) as f32;
        let iy = (rect.y + rect.h / 2) as f32;
        let rad = scale.dpf(RAD_CTRL);
        let icon_sz = scale.dpf(14.5);
        if is_accent {
            let top = if hovered { FOCUS_RING } else { ACCENT_TOP };
            let bot = if hovered { ACCENT_TOP } else { ACCENT_BOT };
            fill_rr_vgrad(pm, r, rad, top, bot);
            stroke_top_rim(pm, r, rad, TOP_RIM_CTA);
            draw_icon(pm, icon, ix, iy, icon_sz, with_alpha(INK_ON_ACCENT, 245));
            return;
        }
        let bg = if hovered { with_alpha(BG_BTN_HOV, 250) } else { with_alpha(BG_BTN, 245) };
        fill_rr(pm, r, rad, bg);
        if hovered {
            stroke_top_rim(pm, r, rad, TOP_RIM);
        }
        draw_icon(pm, icon, ix, iy, icon_sz, with_alpha(ACCENT_SOFT_FG, 240));
    }

    pub fn draw_header_pill(
        &mut self,
        rect: RectI,
        icon: IconKind,
        label: &str,
        is_accent: bool,
        action: HitAction,
    ) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let scale = self.scale;
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            Self::draw_header_pill_bg(&mut pm, rect, icon, is_accent, hovered, scale);
        }
        let txt = self.tmask.truncate(self.fonts.sub, label, rect.w - self.dp(28));
        let txt_col = if is_accent { INK_ON_ACCENT } else { with_alpha(INK_PRIMARY, 245) };
        self.draw_text(self.fonts.sub, &txt, (rect.x + self.dp(25), rect.y + self.dp(7)), txt_col);
        self.zones.push(HitZone { rect, action });
    }

    pub fn draw_dnd_active_banner(&mut self, y: i32, status_lbl: &str, resume_lbl: &str) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let h = sc.dp(34);
        let x0 = sc.dp(10);
        let w = self.win_w - sc.dp(20);
        let rad = sc.dpf(RAD_CTRL);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            let bg = if hovered { ACCENT_SOFT_HOV } else { ACCENT_SOFT_BG };
            let r = (x0 as f32, y as f32, w as f32, h as f32);
            fill_rr(&mut pm, r, rad, bg);
            stroke_top_rim(&mut pm, r, rad, TOP_RIM);
            fill_rr(
                &mut pm,
                (x0 as f32 + sc.dpf(2.0), y as f32 + sc.dpf(7.0), sc.dpf(3.0), sc.dpf(20.0)),
                sc.dpf(1.5),
                WARN_FG,
            );
            draw_icon(
                &mut pm,
                IconKind::Eye(false),
                sc.dpf(24.0),
                (y + h / 2) as f32,
                sc.dpf(14.5),
                WARN_FG,
            );
        }
        let (rw, _) = self.tmask.measure(self.fonts.badge, resume_lbl);
        let max_lw = w - sc.dp(46) - rw - sc.dp(12);
        let txt = self.tmask.truncate(self.fonts.item, status_lbl, max_lw);
        self.draw_text(self.fonts.item, &txt, (sc.dp(39), y + sc.dp(9)), INK_PRIMARY);
        self.draw_text(
            self.fonts.badge,
            resume_lbl,
            (self.win_w - sc.dp(18) - rw, y + sc.dp(10)),
            OK_FG,
        );
        self.zones.push(HitZone {
            rect: RectI::new(x0, y, w, h),
            action: HitAction::Emit(TrayAction::SetMeetingDnd(-1), true),
        });
    }

    pub fn draw_dnd_off_row(&mut self, y: i32, label: &str, pills: [(&str, i32); 3]) {
        let sc = self.scale;
        let row_h = sc.dp(30);
        let pill_w = sc.dp(40);
        let pill_h = sc.dp(28);
        let gap = sc.dp(6);
        let right_edge = self.win_w - sc.dp(14);
        let pills_total_w = pill_w * 3 + gap * 2;
        let pills_x0 = right_edge - pills_total_w;

        // Left clickable zone opens MenuPage::MeetingDnd
        let left_zidx = self.zones.len();
        let left_hovered = self.hover_idx == Some(left_zidx);
        let left_w = (pills_x0 - sc.dp(14)).max(sc.dp(80));
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if left_hovered {
                fill_rr(
                    &mut pm,
                    (sc.dpf(10.0), y as f32, left_w as f32, row_h as f32),
                    sc.dpf(RAD_CTRL),
                    HOVER_ROW_BG,
                );
            }
            draw_icon(
                &mut pm,
                IconKind::Clock,
                sc.dpf(24.0),
                (y + row_h / 2) as f32,
                sc.dpf(14.5),
                with_alpha(INK_SECONDARY, 240),
            );
        }
        let txt = self.tmask.truncate(self.fonts.item, label, left_w - sc.dp(34));
        let col = if left_hovered { INK_PRIMARY } else { with_alpha(INK_SECONDARY, 245) };
        self.draw_text(self.fonts.item, &txt, (sc.dp(39), y + sc.dp(7)), col);
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, left_w, row_h),
            action: HitAction::GoPage(MenuPage::MeetingDnd),
        });

        // 3 inline quick-action pills (>= 28dp hit target, >= 6dp gap)
        let pill_y = y + sc.dp(1);
        for (i, (plabel, mins)) in pills.iter().enumerate() {
            let px = pills_x0 + i as i32 * (pill_w + gap);
            let zidx = self.zones.len();
            let hovered = self.hover_idx == Some(zidx);
            if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
                let bg = if hovered { BG_BTN_HOV } else { BG_BTN };
                let r = (px as f32, pill_y as f32, pill_w as f32, pill_h as f32);
                fill_rr(&mut pm, r, sc.dpf(RAD_CTRL), bg);
                stroke_top_rim(&mut pm, r, sc.dpf(RAD_CTRL), TOP_RIM);
            }
            let (tw, _) = self.tmask.measure(self.fonts.mono, plabel);
            let pcol = if hovered { ACCENT_SOFT_FG } else { INK_SECONDARY };
            self.draw_text(
                self.fonts.mono,
                plabel,
                (px + (pill_w - tw) / 2, pill_y + sc.dp(7)),
                pcol,
            );
            self.zones.push(HitZone {
                rect: RectI::new(px, pill_y, pill_w, pill_h),
                action: HitAction::Emit(TrayAction::SetMeetingDnd(*mins), true),
            });
        }
    }

    fn draw_right_badge(&mut self, y: i32, right_txt: &str) {
        if right_txt.is_empty() {
            return;
        }
        let (font, ty) = if right_txt == "›" {
            (self.fonts.title, y + self.dp(4))
        } else {
            (self.fonts.mono, y + self.dp(7))
        };
        let (rw, _) = self.tmask.measure(font, right_txt);
        let rcol = if right_txt == "ON" { OK_FG } else { with_alpha(INK_MUTED, 230) };
        self.draw_text(font, right_txt, (self.win_w - self.dp(20) - rw, ty), rcol);
    }

    pub fn draw_menu_row(
        &mut self,
        y: i32,
        icon: IconKind,
        icon_col: [u8; 3],
        label: &str,
        right_txt: &str,
        action: HitAction,
    ) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let row_h = sc.dp(30);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered {
                fill_rr(
                    &mut pm,
                    (sc.dpf(10.0), y as f32, self.win_w as f32 - sc.dpf(20.0), row_h as f32),
                    sc.dpf(RAD_CTRL),
                    HOVER_ROW_BG,
                );
            }
            draw_icon(
                &mut pm,
                icon,
                sc.dpf(24.0),
                (y + row_h / 2) as f32,
                sc.dpf(14.5),
                [icon_col[0], icon_col[1], icon_col[2], 240],
            );
        }
        let max_lw = if right_txt.is_empty() {
            self.win_w - sc.dp(52)
        } else {
            self.win_w - sc.dp(110)
        };
        let txt = self.tmask.truncate(self.fonts.item, label, max_lw);
        let col = if hovered { INK_PRIMARY } else { with_alpha(INK_PRIMARY, 240) };
        self.draw_text(self.fonts.item, &txt, (sc.dp(39), y + sc.dp(7)), col);
        self.draw_right_badge(y, right_txt);
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, self.win_w - sc.dp(20), row_h),
            action,
        });
    }

    pub fn draw_selectable_row(
        &mut self,
        y: i32,
        label: &str,
        badge: &str,
        active: bool,
        action: HitAction,
    ) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let row_h = sc.dp(30);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered || active {
                let col = if active { ACCENT_SOFT_BG } else { HOVER_ROW_BG };
                fill_rr(
                    &mut pm,
                    (sc.dpf(10.0), y as f32, self.win_w as f32 - sc.dpf(20.0), row_h as f32),
                    sc.dpf(RAD_CTRL),
                    col,
                );
            }
            if active {
                fill_rr(
                    &mut pm,
                    (sc.dpf(12.0), y as f32 + sc.dpf(7.0), sc.dpf(3.0), sc.dpf(16.0)),
                    sc.dpf(1.5),
                    ACCENT_TOP,
                );
            }
        }
        let txt = self.tmask.truncate(self.fonts.item, label, self.win_w - sc.dp(96));
        let col = if active { INK_PRIMARY } else { with_alpha(INK_SECONDARY, 240) };
        self.draw_text(self.fonts.item, &txt, (sc.dp(34), y + sc.dp(7)), col);
        if !badge.is_empty() {
            let (bw, _) = self.tmask.measure(self.fonts.badge, badge);
            let bcol = if active { OK_FG } else { with_alpha(INK_MUTED, 230) };
            self.draw_text(self.fonts.badge, badge, (self.win_w - sc.dp(20) - bw, y + sc.dp(9)), bcol);
        }
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, self.win_w - sc.dp(20), row_h),
            action,
        });
    }

    pub fn draw_toggle_row(&mut self, y: i32, label: &str, on: bool, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let row_h = sc.dp(30);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered {
                fill_rr(
                    &mut pm,
                    (sc.dpf(10.0), y as f32, self.win_w as f32 - sc.dpf(20.0), row_h as f32),
                    sc.dpf(RAD_CTRL),
                    HOVER_ROW_BG,
                );
            }
            let sw_x = self.win_w as f32 - sc.dpf(50.0);
            let sw_y = (y + sc.dp(7)) as f32;
            let track_col = if on { TOGGLE_ON_BG } else { with_alpha(BG_CARD_SEL, 240) };
            fill_rr(&mut pm, (sw_x, sw_y, sc.dpf(32.0), sc.dpf(16.0)), sc.dpf(8.0), track_col);
            let knob_cx = if on { sw_x + sc.dpf(24.0) } else { sw_x + sc.dpf(8.0) };
            fill_circle(&mut pm, knob_cx, sw_y + sc.dpf(8.0), sc.dpf(5.5), if on { INK_ON_ACCENT } else { INK_SECONDARY });
        }
        let txt = self.tmask.truncate(self.fonts.item, label, self.win_w - sc.dp(76));
        self.draw_text(self.fonts.item, &txt, (sc.dp(18), y + sc.dp(7)), with_alpha(INK_PRIMARY, 245));
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, self.win_w - sc.dp(20), row_h),
            action,
        });
    }

    pub fn draw_seg_pill(&mut self, rect: RectI, label: &str, active: bool, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            let col = if active {
                ACCENT_SOFT_HOV
            } else if hovered {
                with_alpha(BG_BTN_HOV, 240)
            } else {
                with_alpha(BG_CARD, 240)
            };
            fill_rr(
                &mut pm,
                (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32),
                sc.dpf(RAD_CTRL),
                col,
            );
        }
        let (tw, _) = self.tmask.measure(self.fonts.sub, label);
        let col = if active { ACCENT_SOFT_FG } else { with_alpha(INK_MUTED, 240) };
        self.draw_text(self.fonts.sub, label, (rect.x + (rect.w - tw) / 2, rect.y + sc.dp(6)), col);
        self.zones.push(HitZone { rect, action });
    }

    pub fn draw_danger_row(&mut self, y: i32, icon: IconKind, label: &str, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let row_h = sc.dp(30);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered {
                fill_rr(
                    &mut pm,
                    (sc.dpf(10.0), y as f32, self.win_w as f32 - sc.dpf(20.0), row_h as f32),
                    sc.dpf(RAD_CTRL),
                    with_alpha(ERR_BG, 150),
                );
            }
            draw_icon(
                &mut pm,
                icon,
                sc.dpf(24.0),
                (y + row_h / 2) as f32,
                sc.dpf(14.5),
                with_alpha(RARITY_BOSS, 240),
            );
        }
        self.draw_text(
            self.fonts.item,
            label,
            (sc.dp(39), y + sc.dp(7)),
            with_alpha(SEMANTIC_DANGER, 245),
        );
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, self.win_w - sc.dp(20), row_h),
            action,
        });
    }

    pub fn draw_scrollbar_hint(&mut self, scroll_y: i32, max_scroll: i32) {
        if max_scroll <= 0 {
            return;
        }
        let sc = self.scale;
        let track_y = sc.dpf(50.0);
        let track_h = (self.win_h as f32 - sc.dpf(60.0)).max(sc.dpf(32.0));
        let total = (track_h + max_scroll as f32).max(1.0);
        let thumb_h = ((track_h / total) * track_h).clamp(sc.dpf(24.0), track_h);
        let frac = (scroll_y.clamp(0, max_scroll) as f32) / (max_scroll.max(1) as f32);
        let thumb_y = track_y + frac * (track_h - thumb_h);
        let bar_w = sc.dpf(4.0);
        let bar_rad = sc.dpf(2.0);
        let bar_x = (self.win_w - sc.dp(8)) as f32;
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            fill_rr(&mut pm, (bar_x, track_y, bar_w, track_h), bar_rad, BG_INSET);
            fill_rr(&mut pm, (bar_x, thumb_y, bar_w, thumb_h), bar_rad, with_alpha(INK_MUTED, 140));
        }
    }

    pub fn draw_separator(&mut self, y: i32) {
        let sc = self.scale;
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            draw_line(
                &mut pm,
                (sc.dpf(16.0), y as f32),
                ((self.win_w - sc.dp(16)) as f32, y as f32),
                1.0,
                HAIRLINE,
            );
        }
    }

    fn blit_avatar_row(
        &mut self,
        dst: (i32, i32, i32),
        src: &[u8],
        src_dim: (usize, usize),
        crop: (f32, f32),
    ) {
        let (x0, ty, dst_s) = dst;
        let (s, sy) = src_dim;
        let (crop_x0, crop_s) = crop;
        let cw = self.win_w as usize;
        for px in 0..dst_s {
            let tx = x0 + px;
            if !(0..cw as i32).contains(&tx) {
                continue;
            }
            let sx = ((crop_x0 + (px as f32 + 0.5) / dst_s as f32 * crop_s) as usize).min(s - 1);
            let si = (sy * s + sx) * 4;
            let di = (ty as usize * cw + tx as usize) * 4;
            blend_premul_pixel(&mut self.canvas[di..di + 4], &src[si..si + 4]);
        }
    }

    fn try_blit_avatar_crop(&mut self, dx: i32, dy: i32, box_sz: i32, snap: &TrayMenuSnapshot) -> bool {
        let s = snap.avatar_side;
        if s == 0 || snap.avatar_rgba.len() < s * s * 4 {
            return false;
        }
        let ch = self.win_h;
        let pad = self.dp(3);
        let dst_s = (box_sz - pad * 2).max(8);
        let crop_s = ((s as f32) * 0.72).max(16.0);
        let crop_x0 = ((s as f32) - crop_s) * 0.5;
        let crop_y0 = (s as f32) * 0.06;
        for py in 0..dst_s {
            let ty = dy + pad + py;
            if !(0..ch).contains(&ty) {
                continue;
            }
            let sy = ((crop_y0 + (py as f32 + 0.5) / dst_s as f32 * crop_s) as usize).min(s - 1);
            self.blit_avatar_row((dx + pad, ty, dst_s), &snap.avatar_rgba, (s, sy), (crop_x0, crop_s));
        }
        true
    }

    pub fn blit_avatar_badge(&mut self, dx: i32, dy: i32, box_sz: i32, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let rad = sc.dpf(RAD_CARD - 1.0);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            fill_rr(&mut pm, (dx as f32, dy as f32, box_sz as f32, box_sz as f32), rad, BG_INSET);
            stroke_rr(&mut pm, (dx as f32, dy as f32, box_sz as f32, box_sz as f32), rad, 1.0, TOP_RIM);
        }
        if !self.try_blit_avatar_crop(dx, dy, box_sz, snap) {
            if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
                draw_icon(
                    &mut pm,
                    IconKind::Paw,
                    dx as f32 + box_sz as f32 * 0.5,
                    dy as f32 + box_sz as f32 * 0.5,
                    sc.dpf(15.0),
                    with_alpha(ACCENT_SOFT_FG, 240),
                );
            }
        }
    }
}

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
    let side = 32u32;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    if let Some(mut pm) = PixmapMut::from_bytes(&mut rgba, side, side) {
        let rim = if online {
            with_alpha(FOCUS_RING, 210)
        } else {
            with_alpha(STATUS_OFFLINE_DOT, 210)
        };
        fill_rr(&mut pm, (1.0, 1.0, 30.0, 30.0), 8.0, BG_CARD);
        stroke_rr(&mut pm, (1.0, 1.0, 30.0, 30.0), 8.0, 1.6, rim);
    }

    let has_pet_px = blit_tray_avatar(&mut rgba, avatar_rgba, avatar_side);

    if let Some(mut pm) = PixmapMut::from_bytes(&mut rgba, side, side) {
        if !has_pet_px {
            draw_icon(&mut pm, IconKind::Paw, 16.0, 16.0, 15.0, with_alpha(ACCENT_TOP, 240));
        }
        fill_circle(&mut pm, 25.5, 25.5, 4.6, AVATAR_RING_BG);
        let c = if online { OK_FG } else { INK_MUTED };
        fill_circle(&mut pm, 25.5, 25.5, 3.2, c);
    }
    rgba
}
