//! Split helpers for TrayRenderCtx: DND banners/rows, 3-button quick footer & avatar blitting.

use tiny_skia::PixmapMut;

use crate::platform::gfx::{blend_premul_pixel, fill_rr, fill_rr_border, stroke_rr, RectI};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{with_alpha, RAD_CARD, RAD_CTRL};

use super::render::TrayRenderCtx;
use super::{HitAction, HitZone, MenuPage, TrayAction, TrayMenuSnapshot};

impl<'a> TrayRenderCtx<'a> {
    pub fn draw_dnd_active_banner(&mut self, y: i32, status_lbl: &str, resume_lbl: &str) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        let sc = self.scale;
        let p = self.palette;
        let h = sc.dp(34);
        let x0 = sc.dp(10);
        let w = self.win_w - sc.dp(20);
        let rad = sc.dpf(RAD_CTRL);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            let bg = if hovered {
                p.accent_soft_hov
            } else {
                p.accent_soft_bg
            };
            let r = (x0 as f32, y as f32, w as f32, h as f32);
            fill_rr_border(&mut pm, r, rad, bg, p.border_subtle);
            fill_rr(
                &mut pm,
                (
                    x0 as f32 + sc.dpf(2.0),
                    y as f32 + sc.dpf(7.0),
                    sc.dpf(3.0),
                    sc.dpf(20.0),
                ),
                sc.dpf(1.5),
                p.status_warn,
            );
            draw_icon(
                &mut pm,
                IconKind::Eye(false),
                sc.dpf(24.0),
                (y + h / 2) as f32,
                sc.dpf(14.5),
                p.status_warn,
            );
        }
        let (rw, _) = self.tmask.measure(self.fonts.badge, resume_lbl);
        let max_lw = w - sc.dp(46) - rw - sc.dp(12);
        let txt = self.tmask.truncate(self.fonts.item, status_lbl, max_lw);
        self.draw_text(self.fonts.item, &txt, (sc.dp(39), y + sc.dp(9)), p.ink_primary);
        self.draw_text(
            self.fonts.badge,
            resume_lbl,
            (self.win_w - sc.dp(18) - rw, y + sc.dp(10)),
            p.status_ok,
        );
        self.zones.push(HitZone {
            rect: RectI::new(x0, y, w, h),
            action: HitAction::Emit(TrayAction::SetMeetingDnd(-1), true),
        });
    }

    pub fn draw_dnd_off_row(&mut self, y: i32, label: &str, pills: [(&str, i32); 3]) {
        let sc = self.scale;
        let p = self.palette;
        let row_h = sc.dp(30);
        let pill_w = sc.dp(40);
        let pill_h = sc.dp(28);
        let gap = sc.dp(6);
        let right_edge = self.win_w - sc.dp(14);
        let pills_total_w = pill_w * 3 + gap * 2;
        let pills_x0 = right_edge - pills_total_w;

        let left_zidx = self.zones.len();
        let left_hovered = self.hover_idx == Some(left_zidx);
        let left_w = (pills_x0 - sc.dp(14)).max(sc.dp(80));
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            if left_hovered {
                fill_rr(
                    &mut pm,
                    (sc.dpf(10.0), y as f32, left_w as f32, row_h as f32),
                    sc.dpf(RAD_CTRL),
                    p.hover_row_bg,
                );
            }
            draw_icon(
                &mut pm,
                IconKind::Clock,
                sc.dpf(24.0),
                (y + row_h / 2) as f32,
                sc.dpf(14.5),
                with_alpha(p.ink_secondary, 240),
            );
        }
        let txt = self.tmask.truncate(self.fonts.item, label, left_w - sc.dp(34));
        let col = if left_hovered {
            p.ink_primary
        } else {
            with_alpha(p.ink_secondary, 245)
        };
        self.draw_text(self.fonts.item, &txt, (sc.dp(39), y + sc.dp(7)), col);
        self.zones.push(HitZone {
            rect: RectI::new(sc.dp(10), y, left_w, row_h),
            action: HitAction::GoPage(MenuPage::MeetingDnd),
        });

        let pill_y = y + sc.dp(1);
        for (i, (plabel, mins)) in pills.iter().enumerate() {
            let px = pills_x0 + i as i32 * (pill_w + gap);
            let zidx = self.zones.len();
            let hovered = self.hover_idx == Some(zidx);
            if let Some(mut pm) =
                PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
            {
                let bg = if hovered {
                    p.bg_surface1
                } else {
                    p.bg_surface0
                };
                let border = if hovered {
                    p.border_control
                } else {
                    p.border_subtle
                };
                let r = (px as f32, pill_y as f32, pill_w as f32, pill_h as f32);
                fill_rr_border(&mut pm, r, sc.dpf(RAD_CTRL), bg, border);
            }
            let (tw, _) = self.tmask.measure(self.fonts.mono, plabel);
            let pcol = if hovered {
                p.accent_soft_fg
            } else {
                p.ink_secondary
            };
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

    fn try_blit_avatar_crop(
        &mut self,
        dx: i32,
        dy: i32,
        box_sz: i32,
        snap: &TrayMenuSnapshot,
    ) -> bool {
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
            self.blit_avatar_row(
                (dx + pad, ty, dst_s),
                &snap.avatar_rgba,
                (s, sy),
                (crop_x0, crop_s),
            );
        }
        true
    }

    /// U2.5: 3 quick-action buttons (Dọn RAM an toàn, Click-through, Mở Studio) using WCAG AA tokens.
    pub fn draw_quick_action_footer_3(&mut self, y: i32, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let p = self.palette;
        let pad = sc.dp(10);
        let gap = sc.dp(6);
        let bw = (self.win_w - pad * 2 - gap * 2) / 3;
        let bh = sc.dp(28);
        let items: [(&str, bool, HitAction); 3] = [
            (
                crate::core::i18n::tr(&snap.lang, "Dọn RAM", "Clean RAM", "清理内存"),
                false,
                HitAction::Emit(TrayAction::FlushRam(crate::platform::sys::memory::FlushMode::P0), true),
            ),
            (
                crate::core::i18n::tr(&snap.lang, "Xuyên chuột", "Ghost", "穿透"),
                snap.ghost_mode,
                HitAction::Emit(TrayAction::ToggleGhost, false),
            ),
            (
                crate::core::i18n::tr(&snap.lang, "Mở Studio", "Studio", "工坊"),
                true,
                HitAction::Emit(TrayAction::OpenStudio, true),
            ),
        ];
        for (i, (lbl, accent, action)) in items.into_iter().enumerate() {
            let bx = pad + i as i32 * (bw + gap);
            let zidx = self.zones.len();
            let hov = self.hover_idx == Some(zidx);
            if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
                let r = (bx as f32, y as f32, bw as f32, bh as f32);
                if accent {
                    fill_rr(&mut pm, r, sc.dpf(RAD_CTRL), if hov { p.accent_hov } else { p.accent });
                } else {
                    fill_rr_border(
                        &mut pm,
                        r,
                        sc.dpf(RAD_CTRL),
                        if hov { p.bg_surface1 } else { p.bg_surface0 },
                        if hov { p.border_control } else { p.border_subtle },
                    );
                }
            }
            let txt = self.tmask.truncate(self.fonts.badge, lbl, bw - sc.dp(8));
            let (tw, _) = self.tmask.measure(self.fonts.badge, &txt);
            self.draw_text(
                self.fonts.badge,
                &txt,
                (bx + (bw - tw) / 2, y + sc.dp(7)),
                if accent { p.ink_on_accent } else { p.ink_primary },
            );
            self.zones.push(HitZone { rect: RectI::new(bx, y, bw, bh), action });
        }
    }

    pub fn blit_avatar_badge(&mut self, dx: i32, dy: i32, box_sz: i32, snap: &TrayMenuSnapshot) {
        let sc = self.scale;
        let p = self.palette;
        let rad = sc.dpf(RAD_CARD - 1.0);
        if let Some(mut pm) =
            PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
        {
            fill_rr(
                &mut pm,
                (dx as f32, dy as f32, box_sz as f32, box_sz as f32),
                rad,
                p.bg_crust,
            );
            stroke_rr(
                &mut pm,
                (dx as f32, dy as f32, box_sz as f32, box_sz as f32),
                rad,
                1.0,
                p.border_subtle,
            );
        }
        if !self.try_blit_avatar_crop(dx, dy, box_sz, snap) {
            if let Some(mut pm) =
                PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32)
            {
                draw_icon(
                    &mut pm,
                    IconKind::Paw,
                    dx as f32 + box_sz as f32 * 0.5,
                    dy as f32 + box_sz as f32 * 0.5,
                    sc.dpf(15.0),
                    with_alpha(p.accent_soft_fg, 240),
                );
            }
        }
    }
}
