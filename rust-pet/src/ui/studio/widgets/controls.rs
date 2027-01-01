use crate::platform::gfx::{draw_divider_1px, fill_circle, fill_rr, fill_rr_border, stroke_rr, RectI};
use crate::ui::theme::RAD_CTRL;
use super::super::{HitCmd, StudioWindow};

impl StudioWindow {
    pub(in crate::ui::studio) fn draw_settings_seg_compact(&mut self, row: RectI, clip: RectI, label: &str, seg_w: i32, items: &[(&str, bool, HitCmd)]) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let (x0, y, cw) = (row.x, row.y, row.w);
        if y < clip.y + sc.dp(2) || y + row.h > clip.y + clip.h - sc.dp(2) { return; }
        let seg_h = row.h.min(sc.dp(26)).max(sc.dp(22));
        let seg_y = y + (row.h - seg_h) / 2;
        let sw = seg_w.min((cw - sc.dp(140)).max(sc.dp(150)));
        let (_, lh) = self.measure(self.font_small, label);
        let lbl_tr = self.truncate(self.font_small, label, (cw - sw - sc.dp(28)).max(sc.dp(90)));
        self.draw_text_clipped(self.font_small, &lbl_tr, x0 + sc.dp(14), y + (row.h - lh) / 2, p.ink_primary, clip);
        let sx = x0 + cw - sw - sc.dp(12);
        self.with_pm(|pm| fill_rr(pm, (sx as f32, seg_y as f32, sw as f32, seg_h as f32), sc.dpf(RAD_CTRL), p.bg_base));
        let iw = (sw - sc.dp(6)) / items.len().max(1) as i32;
        for (i, (lbl, active, cmd)) in items.iter().enumerate() {
            let r = RectI::new(sx + sc.dp(2) + i as i32 * (iw + sc.dp(1)), seg_y + sc.dp(2), iw, seg_h - sc.dp(4));
            let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
            if *active || hov {
                self.with_pm(|pm| {
                    let rf = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
                    let rr = sc.dpf(RAD_CTRL);
                    if *active {
                        fill_rr_border(pm, rf, rr, p.bg_surface1, p.border_control);
                    } else {
                        fill_rr(pm, rf, rr, p.bg_surface1);
                    }
                });
            }
            let (tw, th) = self.measure(self.font_badge, lbl);
            self.draw_text_clipped(self.font_badge, lbl, r.x + (r.w - tw) / 2, r.y + (r.h - th) / 2, if *active { p.ink_primary } else { p.ink_secondary }, clip);
            self.zone(r, cmd.clone());
        }
    }
    fn draw_toggle_row_styled(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd, clean: bool) {
        let sc = self.dpi_scale;
        let p = self.palette();
        let pad = if clean { sc.dp(2) } else { sc.dp(4) };
        if r.y < clip.y + pad || r.y + r.h > clip.y + clip.h - pad {
            return;
        }
        let hov = r.contains(self.hover_pt.0, self.hover_pt.1);
        let sw_w = sc.dp(34);
        let sw_h = sc.dp(18);
        let sw_x = (r.x + r.w - sw_w - sc.dp(12)) as f32;
        let sw_y = (r.y + (r.h - sw_h) / 2) as f32;
        let rad = sw_h as f32 * 0.5;
        let knob_r = sc.dpf(6.0);
        let slide_t = self.anim_toggle_progress(label, val);
        self.ensure_anim_timer();
        let hf = self.anim_hover_factor(&r);
        self.with_pm(|pm| {
            if !clean {
                draw_divider_1px(pm, (r.x as f32 + sc.dpf(8.0), r.y as f32), ((r.x + r.w - sc.dp(8)) as f32, r.y as f32), p.border_subtle);
            }
            if hov {
                let mut hc = p.hover_row_bg;
                hc[3] = (hc[3] as f32 * hf).round().clamp(0.0, 255.0) as u8;
                fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), sc.dpf(RAD_CTRL), hc);
            }
            let rect = (sw_x, sw_y, sw_w as f32, sw_h as f32);
            let track_col = Self::lerp_rgba(p.bg_base, p.toggle_on_bg, slide_t);
            let brd_col = Self::lerp_rgba(p.border_control, p.accent, slide_t);
            fill_rr_border(pm, rect, rad, track_col, brd_col);
            let knob_cx = sw_x + rad + (sw_w as f32 - 2.0 * rad) * slide_t;
            let knob_col = Self::lerp_rgba(p.ink_secondary, p.ink_primary, slide_t);
            fill_circle(pm, knob_cx, sw_y + rad + 1.0, knob_r, [0, 0, 0, 72]);
            fill_circle(pm, knob_cx, sw_y + rad, knob_r, knob_col);
        });
        let font = if clean { self.font_small } else { self.font_body };
        let (_, th) = self.measure(font, label);
        let lx = r.x + if clean { sc.dp(10) } else { sc.dp(12) };
        let lbl = self.truncate(font, label, (r.w - sw_w - sc.dp(40)).max(sc.dp(80)));
        self.draw_text_clipped(font, &lbl, lx, r.y + (r.h - th) / 2, p.ink_primary, clip);
        self.zone(r, cmd);
    }
    pub(in crate::ui::studio) fn draw_clean_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        self.draw_toggle_row_styled(r, clip, label, val, cmd, true);
    }
    pub(in crate::ui::studio) fn draw_toggle_row(&mut self, r: RectI, clip: RectI, label: &str, val: bool, cmd: HitCmd) {
        self.draw_toggle_row_styled(r, clip, label, val, cmd, false);
    }
    pub(in crate::ui::studio) fn draw_focus_outline(&mut self, r: RectI, radius: f32) {
        let scale = self.dpi_scale;
        let ring = self.palette().focus_ring;
        self.with_pm(|pm| {
            stroke_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), radius, scale.dpf(1.5), ring);
        });
    }
    /// Shared Fluent 2 segmented bar (bg_base container, bg_surface0 active pill, 1px border_subtle).
    pub(in crate::ui::studio) fn draw_segmented_bar(
        &mut self,
        bar: RectI,
        clip: RectI,
        items: &[(&str, bool, HitCmd)],
    ) {
        if items.is_empty() || bar.w <= 0 || bar.h <= 0 {
            return;
        }
        let sc = self.dpi_scale;
        let p = self.palette();
        let pad = sc.dp(2);
        let gap = sc.dp(2);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32),
                sc.dpf(RAD_CTRL),
                p.bg_base,
                p.border_subtle,
            );
        });
        let n = items.len() as i32;
        let avail_w = (bar.w - pad * 2 - gap * (n - 1)).max(n);
        let seg_w = avail_w / n;
        let seg_h = (bar.h - pad * 2).max(1);
        let mut sx = bar.x + pad;
        for (idx, (lbl, active, cmd)) in items.iter().enumerate() {
            let w = if idx + 1 == items.len() {
                (bar.x + bar.w - pad - sx).max(1)
            } else {
                seg_w
            };
            let sr = RectI::new(sx, bar.y + pad, w, seg_h);
            let hov = sr.contains(self.hover_pt.0, self.hover_pt.1);
            if *active || hov {
                self.with_pm(|pm| {
                    let rf = (sr.x as f32, sr.y as f32, sr.w as f32, sr.h as f32);
                    let rr = sc.dpf(RAD_CTRL);
                    if *active {
                        fill_rr_border(pm, rf, rr, p.bg_surface0, p.border_subtle);
                    } else {
                        fill_rr(pm, rf, rr, p.hover_row_bg);
                    }
                });
            }
            let tr = self.truncate(self.font_badge, lbl, (sr.w - sc.dp(8)).max(12));
            let (tw, th) = self.measure(self.font_badge, &tr);
            self.draw_text_clipped(
                self.font_badge,
                &tr,
                sr.x + (sr.w - tw) / 2,
                sr.y + (sr.h - th) / 2,
                if *active { p.ink_primary } else { p.ink_secondary },
                clip,
            );
            if let Some(hit) = Self::intersect_rect(sr, clip) {
                self.zone(hit, cmd.clone());
            }
            sx += w + gap;
        }
    }

    pub(in crate::ui::studio) fn draw_section_kicker(&mut self, rect: RectI, clip: RectI, text: &str) {
        if rect.y + rect.h <= clip.y + 2 || rect.y >= clip.y + clip.h - 2 {
            return;
        }
        let sc = self.dpi_scale;
        let (_, th) = self.measure(self.font_badge, text);
        self.draw_text_clipped(
            self.font_badge,
            text,
            rect.x + sc.dp(14),
            rect.y + ((rect.h - th) / 2).max(0),
            self.palette().ink_muted,
            clip,
        );
    }
}
