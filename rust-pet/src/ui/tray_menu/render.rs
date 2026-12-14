use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows_sys::Win32::Graphics::Gdi::HFONT;

use super::{HitAction, HitZone, MenuPage, TrayMenuSnapshot};
use crate::platform::gfx::{
    blend_premul_pixel, circle, draw_line, fill_circle, fill_rr, fill_rr_vgrad, rrect, stroke_rr,
    stroke_top_rim, GdiTextMask, RectI,
};

#[derive(Debug, Clone, Copy)]
pub(super) enum IconKind {
    Chat,
    Clipboard,
    Clock,
    Ide,
    Sparkle,
    Star,
    Shuffle,
    Mask,
    Users,
    Sliders,
    Close,
    Back,
    Eye,
    Studio,
}

pub(super) struct TrayFonts {
    pub title: HFONT,
    pub item: HFONT,
    pub sub: HFONT,
    pub badge: HFONT,
}

pub(super) struct TrayRenderCtx<'a> {
    pub canvas: &'a mut Vec<u8>,
    pub win_w: i32,
    pub win_h: i32,
    pub hover_idx: Option<usize>,
    pub zones: &'a mut Vec<HitZone>,
    pub tmask: &'a mut GdiTextMask,
    pub fonts: &'a TrayFonts,
}

impl<'a> TrayRenderCtx<'a> {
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
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            let bg = if hovered { [39, 47, 67, 245] } else { [23, 27, 38, 245] };
            fill_rr(&mut pm, (10.0, 10.0, self.win_w as f32 - 20.0, 34.0), 8.0, bg);
            stroke_top_rim(&mut pm, (10.0, 10.0, self.win_w as f32 - 20.0, 34.0), 8.0, [255, 255, 255, 16]);
            draw_icon(&mut pm, IconKind::Back, 24.0, 27.0, [164, 198, 245]);
        }
        self.draw_text(self.fonts.title, title, (40, 18), [232, 237, 245, 255]);
        self.zones.push(HitZone {
            rect: RectI::new(10, 10, self.win_w - 20, 34),
            action: HitAction::GoPage(MenuPage::Main),
        });
    }

    pub fn draw_header_pill(
        &mut self,
        rect: RectI,
        icon: IconKind,
        label: &str,
        accent: [u8; 3],
        action: HitAction,
    ) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            let r = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
            let is_accent = accent[0] > 180; // Pet Studio CTA pill
            if is_accent {
                let top = if hovered { [89, 154, 252, 255] } else { [75, 143, 248, 255] };
                let bot = if hovered { [46, 111, 242, 255] } else { [37, 99, 235, 255] };
                fill_rr_vgrad(&mut pm, r, 7.0, top, bot);
                stroke_top_rim(&mut pm, r, 7.0, [255, 255, 255, 44]);
                draw_icon(&mut pm, icon, (rect.x + 14) as f32, (rect.y + rect.h / 2) as f32, [255, 255, 255]);
            } else {
                let bg = if hovered { [39, 47, 67, 250] } else { [29, 35, 50, 245] };
                fill_rr(&mut pm, r, 7.0, bg);
                if hovered { stroke_top_rim(&mut pm, r, 7.0, [255, 255, 255, 20]); }
                draw_icon(&mut pm, icon, (rect.x + 14) as f32, (rect.y + rect.h / 2) as f32, [164, 198, 245]);
            }
        }
        let txt = self.tmask.truncate(self.fonts.sub, label, rect.w - 28);
        let txt_col = if accent[0] > 180 { [255, 255, 255, 255] } else { [226, 232, 240, 250] };
        self.draw_text(self.fonts.sub, &txt, (rect.x + 25, rect.y + 6), txt_col);
        self.zones.push(HitZone { rect, action });
    }

    fn draw_right_badge(&mut self, y: i32, right_txt: &str) {
        if right_txt.is_empty() {
            return;
        }
        let (font, ty) = if right_txt == "›" {
            (self.fonts.title, y + 4)
        } else {
            (self.fonts.sub, y + 8)
        };
        let (rw, _) = self.tmask.measure(font, right_txt);
        let rcol = if right_txt == "ON" { [74, 222, 128, 255] } else { [148, 163, 184, 230] };
        self.draw_text(font, right_txt, (self.win_w - 20 - rw, ty), rcol);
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
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered {
                fill_rr(&mut pm, (10.0, y as f32, self.win_w as f32 - 20.0, 30.0), 8.0, [255, 255, 255, 13]);
            }
            draw_icon(&mut pm, icon, 24.0, (y + 15) as f32, icon_col);
        }
        let max_lw = if right_txt.is_empty() { self.win_w - 52 } else { self.win_w - 110 };
        let txt = self.tmask.truncate(self.fonts.item, label, max_lw);
        let col = if hovered { [248, 250, 252, 255] } else { [226, 232, 240, 245] };
        self.draw_text(self.fonts.item, &txt, (39, y + 7), col);
        self.draw_right_badge(y, right_txt);
        self.zones.push(HitZone {
            rect: RectI::new(10, y, self.win_w - 20, 30),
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
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered || active {
                let col = if active { [56, 98, 168, 44] } else { [255, 255, 255, 12] };
                fill_rr(&mut pm, (10.0, y as f32, self.win_w as f32 - 20.0, 30.0), 8.0, col);
            }
            if active {
                fill_rr(&mut pm, (12.0, y as f32 + 7.0, 3.0, 16.0), 1.5, [75, 143, 248, 255]);
            }
        }
        let txt = self.tmask.truncate(self.fonts.item, label, self.win_w - 96);
        let col = if active { [248, 250, 252, 255] } else { [214, 224, 238, 240] };
        self.draw_text(self.fonts.item, &txt, (34, y + 7), col);
        if !badge.is_empty() {
            let (bw, _) = self.tmask.measure(self.fonts.badge, badge);
            self.draw_text(self.fonts.badge, badge, (self.win_w - 20 - bw, y + 9), [74, 222, 128, 255]);
        }
        self.zones.push(HitZone {
            rect: RectI::new(10, y, self.win_w - 20, 30),
            action,
        });
    }

    pub fn draw_toggle_row(&mut self, y: i32, label: &str, on: bool, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered {
                fill_rr(&mut pm, (10.0, y as f32, self.win_w as f32 - 20.0, 30.0), 8.0, [255, 255, 255, 12]);
            }
            let sw_x = self.win_w as f32 - 50.0;
            let sw_y = (y + 7) as f32;
            let track_col = if on { [62, 102, 168, 235] } else { [46, 54, 72, 240] };
            fill_rr(&mut pm, (sw_x, sw_y, 32.0, 16.0), 8.0, track_col);
            let knob_cx = if on { sw_x + 24.0 } else { sw_x + 8.0 };
            fill_circle(&mut pm, knob_cx, sw_y + 8.0, 5.5, [248, 250, 252, 255]);
        }
        let txt = self.tmask.truncate(self.fonts.item, label, self.win_w - 76);
        self.draw_text(self.fonts.item, &txt, (18, y + 7), [226, 232, 240, 245]);
        self.zones.push(HitZone {
            rect: RectI::new(10, y, self.win_w - 20, 30),
            action,
        });
    }

    pub fn draw_seg_pill(&mut self, rect: RectI, label: &str, active: bool, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            let col = if active {
                [56, 98, 168, 56]
            } else if hovered {
                [39, 47, 67, 240]
            } else {
                [23, 27, 38, 240]
            };
            fill_rr(&mut pm, (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32), 6.0, col);
        }
        let (tw, _) = self.tmask.measure(self.fonts.sub, label);
        let col = if active { [164, 198, 245, 255] } else { [154, 165, 184, 240] };
        self.draw_text(self.fonts.sub, label, (rect.x + (rect.w - tw) / 2, rect.y + 5), col);
        self.zones.push(HitZone { rect, action });
    }

    pub fn draw_danger_row(&mut self, y: i32, icon: IconKind, label: &str, action: HitAction) {
        let zidx = self.zones.len();
        let hovered = self.hover_idx == Some(zidx);
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            if hovered {
                fill_rr(&mut pm, (10.0, y as f32, self.win_w as f32 - 20.0, 30.0), 8.0, [127, 29, 29, 150]);
            }
            draw_icon(&mut pm, icon, 24.0, (y + 15) as f32, [248, 113, 113]);
        }
        self.draw_text(self.fonts.item, label, (39, y + 7), [252, 165, 165, 245]);
        self.zones.push(HitZone {
            rect: RectI::new(10, y, self.win_w - 20, 30),
            action,
        });
    }

    pub fn draw_separator(&mut self, y: i32) {
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            draw_line(&mut pm, (16.0, y as f32), ((self.win_w - 16) as f32, y as f32), 1.0, [255, 255, 255, 14]);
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
        let pad = 3i32;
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
        if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
            fill_rr(&mut pm, (dx as f32, dy as f32, box_sz as f32, box_sz as f32), 9.0, [9, 11, 16, 255]);
            stroke_rr(&mut pm, (dx as f32, dy as f32, box_sz as f32, box_sz as f32), 9.0, 1.0, [255, 255, 255, 20]);
        }
        if !self.try_blit_avatar_crop(dx, dy, box_sz, snap) {
            if let Some(mut pm) = PixmapMut::from_bytes(self.canvas, self.win_w as u32, self.win_h as u32) {
                draw_icon(&mut pm, IconKind::Sparkle, dx as f32 + box_sz as f32 * 0.5, dy as f32 + box_sz as f32 * 0.5, [164, 198, 245]);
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
/// or falls back cleanly to the Antigravity 4-point star vector emblem.
pub fn render_tray_icon_rgba(avatar_rgba: &[u8], avatar_side: usize, online: bool) -> Vec<u8> {
    let side = 32u32;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    if let Some(mut pm) = PixmapMut::from_bytes(&mut rgba, side, side) {
        let rim = if online { [96, 165, 250, 210] } else { [100, 116, 139, 210] };
        fill_rr(&mut pm, (1.0, 1.0, 30.0, 30.0), 8.0, [22, 28, 44, 255]);
        stroke_rr(&mut pm, (1.0, 1.0, 30.0, 30.0), 8.0, 1.6, rim);
    }

    let has_pet_px = blit_tray_avatar(&mut rgba, avatar_rgba, avatar_side);

    if let Some(mut pm) = PixmapMut::from_bytes(&mut rgba, side, side) {
        if !has_pet_px {
            draw_icon(&mut pm, IconKind::Sparkle, 16.0, 16.0, [103, 152, 238]);
        }
        fill_circle(&mut pm, 25.5, 25.5, 4.6, [18, 23, 36, 255]);
        let c = if online { [74, 222, 128, 255] } else { [148, 163, 184, 255] };
        fill_circle(&mut pm, 25.5, 25.5, 3.2, c);
    }
    rgba
}

pub(super) fn draw_icon(pm: &mut PixmapMut, kind: IconKind, cx: f32, cy: f32, col: [u8; 3]) {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(col[0], col[1], col[2], 240));
    p.anti_alias = true;
    let st = Stroke {
        width: 1.4,
        line_cap: LineCap::Round,
        ..Default::default()
    };

    match kind {
        IconKind::Sparkle | IconKind::Chat | IconKind::Clipboard | IconKind::Clock | IconKind::Ide | IconKind::Star => {
            draw_primary_icon(pm, kind, cx, cy, &p, &st);
        }
        _ => {
            draw_secondary_icon(pm, kind, cx, cy, &p, &st);
        }
    }
}

fn draw_icon_sparkle(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - 6.0);
    pb.quad_to(cx + 1.0, cy - 1.0, cx + 6.0, cy);
    pb.quad_to(cx + 1.0, cy + 1.0, cx, cy + 6.0);
    pb.quad_to(cx - 1.0, cy + 1.0, cx - 6.0, cy);
    pb.quad_to(cx - 1.0, cy - 1.0, cx, cy - 6.0);
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_icon_clipboard(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    if let Some(b) = rrect(cx - 4.5, cy - 5.0, 9.0, 10.5, 1.5) {
        pm.stroke_path(&b, p, st, Transform::identity(), None);
    }
    if let Some(top) = rrect(cx - 2.5, cy - 6.0, 5.0, 2.5, 1.0) {
        pm.fill_path(&top, p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_icon_clock(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    if let Some(c) = circle(cx, cy, 5.5) {
        pm.stroke_path(&c, p, st, Transform::identity(), None);
    }
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - 3.0);
    pb.line_to(cx, cy);
    pb.line_to(cx + 2.5, cy + 1.5);
    if let Some(hand) = pb.finish() {
        pm.stroke_path(&hand, p, st, Transform::identity(), None);
    }
}

fn draw_icon_ide(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 2.0, cy - 3.5);
    pb.line_to(cx - 5.5, cy);
    pb.line_to(cx - 2.0, cy + 3.5);
    pb.move_to(cx + 2.0, cy - 3.5);
    pb.line_to(cx + 5.5, cy);
    pb.line_to(cx + 2.0, cy + 3.5);
    if let Some(br) = pb.finish() {
        pm.stroke_path(&br, p, st, Transform::identity(), None);
    }
}

fn draw_icon_star(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint) {
    let mut pb = PathBuilder::new();
    for i in 0..10 {
        let rad = if i % 2 == 0 { 6.0 } else { 2.7 };
        let ang = (i as f32) * std::f32::consts::PI / 5.0 - std::f32::consts::FRAC_PI_2;
        let (px, py) = (cx + rad * ang.cos(), cy + rad * ang.sin());
        if i == 0 { pb.move_to(px, py); } else { pb.line_to(px, py); }
    }
    pb.close();
    if let Some(path) = pb.finish() {
        pm.fill_path(&path, p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_primary_icon(pm: &mut PixmapMut, kind: IconKind, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    match kind {
        IconKind::Sparkle => draw_icon_sparkle(pm, cx, cy, p),
        IconKind::Chat => {
            if let Some(b) = rrect(cx - 6.0, cy - 5.0, 12.0, 8.5, 2.5) {
                pm.stroke_path(&b, p, st, Transform::identity(), None);
            }
        }
        IconKind::Clipboard => draw_icon_clipboard(pm, cx, cy, p, st),
        IconKind::Clock => draw_icon_clock(pm, cx, cy, p, st),
        IconKind::Ide => draw_icon_ide(pm, cx, cy, p, st),
        IconKind::Star => draw_icon_star(pm, cx, cy, p),
        _ => {}
    }
}

fn draw_icon_box_dot(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    if let Some(b) = rrect(cx - 5.2, cy - 5.2, 10.4, 10.4, 3.0) {
        pm.stroke_path(&b, p, st, Transform::identity(), None);
    }
    if let Some(d) = circle(cx, cy, 2.0) {
        pm.fill_path(&d, p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_icon_users(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint) {
    if let Some(h1) = circle(cx - 2.0, cy - 2.2, 2.3) {
        pm.fill_path(&h1, p, FillRule::Winding, Transform::identity(), None);
    }
    if let Some(h2) = circle(cx + 3.0, cy - 1.5, 1.8) {
        pm.fill_path(&h2, p, FillRule::Winding, Transform::identity(), None);
    }
    if let Some(b) = rrect(cx - 5.5, cy + 1.2, 7.0, 3.5, 1.8) {
        pm.fill_path(&b, p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_icon_sliders(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    let mut pb = PathBuilder::new();
    for dy in [-3.5f32, 0.0, 3.5] {
        pb.move_to(cx - 5.5, cy + dy);
        pb.line_to(cx + 5.5, cy + dy);
    }
    if let Some(lines) = pb.finish() {
        pm.stroke_path(&lines, p, st, Transform::identity(), None);
    }
    for (dx, dy) in [(-2.0f32, -3.5f32), (2.2, 0.0), (-1.0, 3.5)] {
        if let Some(dot) = circle(cx + dx, cy + dy, 1.8) {
            pm.fill_path(&dot, p, FillRule::Winding, Transform::identity(), None);
        }
    }
}

fn draw_icon_close(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 4.0, cy - 4.0);
    pb.line_to(cx + 4.0, cy + 4.0);
    pb.move_to(cx + 4.0, cy - 4.0);
    pb.line_to(cx - 4.0, cy + 4.0);
    if let Some(x) = pb.finish() {
        pm.stroke_path(&x, p, st, Transform::identity(), None);
    }
}

fn draw_icon_back(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx + 2.0, cy - 4.5);
    pb.line_to(cx - 3.0, cy);
    pb.line_to(cx + 2.0, cy + 4.5);
    if let Some(arr) = pb.finish() {
        pm.stroke_path(&arr, p, st, Transform::identity(), None);
    }
}

fn draw_icon_eye(pm: &mut PixmapMut, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 6.0, cy);
    pb.quad_to(cx, cy - 4.8, cx + 6.0, cy);
    pb.quad_to(cx, cy + 4.8, cx - 6.0, cy);
    if let Some(eye) = pb.finish() {
        pm.stroke_path(&eye, p, st, Transform::identity(), None);
    }
    if let Some(pupil) = circle(cx, cy, 1.8) {
        pm.fill_path(&pupil, p, FillRule::Winding, Transform::identity(), None);
    }
}

fn draw_secondary_icon(pm: &mut PixmapMut, kind: IconKind, cx: f32, cy: f32, p: &Paint, st: &Stroke) {
    match kind {
        IconKind::Shuffle | IconKind::Mask | IconKind::Studio => draw_icon_box_dot(pm, cx, cy, p, st),
        IconKind::Users => draw_icon_users(pm, cx, cy, p),
        IconKind::Sliders => draw_icon_sliders(pm, cx, cy, p, st),
        IconKind::Close => draw_icon_close(pm, cx, cy, p, st),
        IconKind::Back => draw_icon_back(pm, cx, cy, p, st),
        IconKind::Eye => draw_icon_eye(pm, cx, cy, p, st),
        _ => {}
    }
}
