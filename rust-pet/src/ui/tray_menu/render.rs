use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use super::{HitAction, HitZone, MenuPage};
use crate::platform::gfx::{
    draw_line, fill_circle, fill_rr, fill_rr_border, GdiTextMask,
    RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{with_alpha, DpiScale, ThemePalette, RAD_CTRL};

pub(super) const fn rgb(c: [u8; 4]) -> [u8; 3] {
    [c[0], c[1], c[2]]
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
    pub palette: ThemePalette,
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

    pub(super) fn csize(&self) -> (usize, usize) {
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
        let p = self.palette;
        let pad = sc.dpf(10.0);
        let hdr_h = sc.dpf(34.0);
        let rad = sc.dpf(RAD_CTRL);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            let bg = if hovered {
                with_alpha(p.bg_surface1, 245)
            } else {
                with_alpha(p.bg_surface0, 245)
            };
            fill_rr_border(
                &mut pm,
                (pad, pad, self.win_w as f32 - pad * 2.0, hdr_h),
                rad,
                bg,
                p.border_subtle,
            );
            draw_icon(
                &mut pm,
                IconKind::Back,
                sc.dpf(24.0),
                sc.dpf(27.0),
                sc.dpf(14.5),
                with_alpha(p.accent_soft_fg, 240),
            );
        }
        self.draw_text(self.fonts.title, title, (sc.dp(40), sc.dp(18)), p.ink_primary);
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
        p: ThemePalette,
    ) {
        let r = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
        let ix = (rect.x + scale.dp(14)) as f32;
        let iy = (rect.y + rect.h / 2) as f32;
        let rad = scale.dpf(RAD_CTRL);
        let icon_sz = scale.dpf(14.5);
        if is_accent {
            fill_rr(pm, r, rad, if hovered { p.accent_hov } else { p.accent });
            draw_icon(pm, icon, ix, iy, icon_sz, with_alpha(p.ink_on_accent, 245));
            return;
        }
        let bg = if hovered {
            with_alpha(p.bg_surface1, 250)
        } else {
            with_alpha(p.bg_surface0, 245)
        };
        let border = if hovered {
            p.border_control
        } else {
            p.border_subtle
        };
        fill_rr_border(pm, r, rad, bg, border);
        draw_icon(pm, icon, ix, iy, icon_sz, with_alpha(p.accent_soft_fg, 240));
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
        let p = self.palette;
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            Self::draw_header_pill_bg(&mut pm, rect, icon, is_accent, hovered, scale, p);
        }
        let txt = self.tmask.truncate(self.fonts.sub, label, rect.w - self.dp(28));
        let txt_col = if is_accent {
            p.ink_on_accent
        } else {
            with_alpha(p.ink_primary, 245)
        };
        self.draw_text(
            self.fonts.sub,
            &txt,
            (rect.x + self.dp(25), rect.y + self.dp(7)),
            txt_col,
        );
        self.zones.push(HitZone { rect, action });
    }

    fn draw_right_badge(&mut self, y: i32, right_txt: &str) {
        if right_txt.is_empty() {
            return;
        }
        let p = self.palette;
        let (font, ty) = if right_txt == "›" {
            (self.fonts.title, y + self.dp(4))
        } else {
            (self.fonts.mono, y + self.dp(7))
        };
        let (rw, _) = self.tmask.measure(font, right_txt);
        let rcol = if right_txt == "ON" {
            p.status_ok
        } else {
            with_alpha(p.ink_muted, 230)
        };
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
        let p = self.palette;
        let row_h = sc.dp(30);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            if hovered {
                fill_rr(
                    &mut pm,
                    (
                        sc.dpf(10.0),
                        y as f32,
                        self.win_w as f32 - sc.dpf(20.0),
                        row_h as f32,
                    ),
                    sc.dpf(RAD_CTRL),
                    p.hover_row_bg,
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
        let col = if hovered {
            p.ink_primary
        } else {
            with_alpha(p.ink_primary, 240)
        };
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
        let p = self.palette;
        let row_h = sc.dp(30);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            if hovered || active {
                let col = if active {
                    p.accent_soft_bg
                } else {
                    p.hover_row_bg
                };
                fill_rr(
                    &mut pm,
                    (
                        sc.dpf(10.0),
                        y as f32,
                        self.win_w as f32 - sc.dpf(20.0),
                        row_h as f32,
                    ),
                    sc.dpf(RAD_CTRL),
                    col,
                );
            }
            if active {
                fill_rr(
                    &mut pm,
                    (sc.dpf(12.0), y as f32 + sc.dpf(7.0), sc.dpf(3.0), sc.dpf(16.0)),
                    sc.dpf(1.5),
                    p.accent,
                );
            }
        }
        let txt = self.tmask.truncate(self.fonts.item, label, self.win_w - sc.dp(96));
        let col = if active {
            p.ink_primary
        } else {
            with_alpha(p.ink_secondary, 240)
        };
        self.draw_text(self.fonts.item, &txt, (sc.dp(34), y + sc.dp(7)), col);
        if !badge.is_empty() {
            let (bw, _) = self.tmask.measure(self.fonts.badge, badge);
            let bcol = if active {
                p.status_ok
            } else {
                with_alpha(p.ink_muted, 230)
            };
            self.draw_text(
                self.fonts.badge,
                badge,
                (self.win_w - sc.dp(20) - bw, y + sc.dp(9)),
                bcol,
            );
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
        let p = self.palette;
        let row_h = sc.dp(30);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            if hovered {
                fill_rr(
                    &mut pm,
                    (
                        sc.dpf(10.0),
                        y as f32,
                        self.win_w as f32 - sc.dpf(20.0),
                        row_h as f32,
                    ),
                    sc.dpf(RAD_CTRL),
                    p.hover_row_bg,
                );
            }
            let sw_x = self.win_w as f32 - sc.dpf(50.0);
            let sw_y = (y + sc.dp(7)) as f32;
            let track_col = if on {
                p.toggle_on_bg
            } else {
                with_alpha(p.bg_surface1, 240)
            };
            fill_rr(
                &mut pm,
                (sw_x, sw_y, sc.dpf(32.0), sc.dpf(16.0)),
                sc.dpf(8.0),
                track_col,
            );
            let knob_cx = if on {
                sw_x + sc.dpf(24.0)
            } else {
                sw_x + sc.dpf(8.0)
            };
            let knob_col = if on { p.ink_on_accent } else { p.ink_secondary };
            fill_circle(&mut pm, knob_cx, sw_y + sc.dpf(8.0), sc.dpf(5.5), knob_col);
        }
        let txt = self.tmask.truncate(self.fonts.item, label, self.win_w - sc.dp(76));
        self.draw_text(
            self.fonts.item,
            &txt,
            (sc.dp(18), y + sc.dp(7)),
            with_alpha(p.ink_primary, 245),
        );
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, self.win_w - sc.dp(20), row_h),
            action,
        });
    }

    pub fn draw_seg_pill(&mut self, rect: RectI, label: &str, active: bool, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let p = self.palette;
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            let col = if active {
                p.accent_soft_hov
            } else if hovered {
                with_alpha(p.bg_surface1, 240)
            } else {
                with_alpha(p.bg_surface0, 240)
            };
            fill_rr(
                &mut pm,
                (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32),
                sc.dpf(RAD_CTRL),
                col,
            );
        }
        let (tw, _) = self.tmask.measure(self.fonts.sub, label);
        let col = if active {
            p.accent_soft_fg
        } else {
            with_alpha(p.ink_muted, 240)
        };
        self.draw_text(
            self.fonts.sub,
            label,
            (rect.x + (rect.w - tw) / 2, rect.y + sc.dp(6)),
            col,
        );
        self.zones.push(HitZone { rect, action });
    }

    pub fn draw_danger_row(&mut self, y: i32, icon: IconKind, label: &str, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let p = self.palette;
        let row_h = sc.dp(30);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            if hovered {
                fill_rr(
                    &mut pm,
                    (
                        sc.dpf(10.0),
                        y as f32,
                        self.win_w as f32 - sc.dpf(20.0),
                        row_h as f32,
                    ),
                    sc.dpf(RAD_CTRL),
                    with_alpha(p.err_bg, 150),
                );
            }
            draw_icon(
                &mut pm,
                icon,
                sc.dpf(24.0),
                (y + row_h / 2) as f32,
                sc.dpf(14.5),
                with_alpha(p.rarity_boss, 240),
            );
        }
        self.draw_text(
            self.fonts.item,
            label,
            (sc.dp(39), y + sc.dp(7)),
            with_alpha(p.status_danger, 245),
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
        let p = self.palette;
        let track_y = sc.dpf(50.0);
        let track_h = (self.win_h as f32 - sc.dpf(60.0)).max(sc.dpf(32.0));
        let total = (track_h + max_scroll as f32).max(1.0);
        let thumb_h = ((track_h / total) * track_h).clamp(sc.dpf(24.0), track_h);
        let frac = (scroll_y.clamp(0, max_scroll) as f32) / (max_scroll.max(1) as f32);
        let thumb_y = track_y + frac * (track_h - thumb_h);
        let bar_w = sc.dpf(4.0);
        let bar_rad = sc.dpf(2.0);
        let bar_x = (self.win_w - sc.dp(8)) as f32;
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            fill_rr(&mut pm, (bar_x, track_y, bar_w, track_h), bar_rad, p.bg_crust);
            fill_rr(
                &mut pm,
                (bar_x, thumb_y, bar_w, thumb_h),
                bar_rad,
                with_alpha(p.ink_muted, 140),
            );
        }
    }

    pub fn draw_separator(&mut self, y: i32) {
        let sc = self.scale;
        let p = self.palette;
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            draw_line(
                &mut pm,
                (sc.dpf(16.0), y as f32),
                ((self.win_w - sc.dp(16)) as f32, y as f32),
                1.0,
                p.border_subtle,
            );
        }
    }

}
