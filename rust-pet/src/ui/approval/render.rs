use serde_json::Value;
use tiny_skia::{Color, Paint, PathBuilder, PixmapMut, Stroke, Transform};
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::platform::gfx::{
    fill_ambient_glow, fill_rr, fill_rr_border, fill_rr_shadow, fill_rr_vgrad,
    stroke_top_rim, DibSurface, GdiTextMask, RectI,
};

pub const CARD_W_APPROVAL: i32 = 414;
pub const CARD_W_WAITING: i32 = 378;
pub const MAX_CARD_H: i32 = 340;

#[derive(Default)]
pub struct CardRects {
    pub copy: RectI,
    pub close: RectI,
    pub allow: RectI,
    pub deny: RectI,
    pub ask: RectI,
    pub dismiss: RectI,
    pub focus: RectI,
}

pub struct CardFonts {
    pub title: HFONT,
    pub meta: HFONT,
    pub mono: HFONT,
    pub btn: HFONT,
}

pub struct ApprovalRenderCtx<'a> {
    pub req: &'a Value,
    pub q_total: usize,
    pub t_ms: f64,
    pub lang: &'a str,
    pub hover_pt: (i32, i32),
    pub is_risky: bool,
    pub risk_lbl: &'a str,
}

pub fn present_card_surface(surface: &mut DibSurface, rgba: &[u8], w: i32, h: i32) {
    if w == surface.w {
        surface.present_rgba(rgba);
        return;
    }
    let dst_stride = (surface.w.max(0) as usize) * 4;
    let src_stride = (w.max(0) as usize) * 4;
    let bgra = surface.as_mut_slice();
    for row in 0..h.max(0) as usize {
        let s_row = &rgba[row * src_stride..(row + 1) * src_stride];
        let d_row = &mut bgra[row * dst_stride..row * dst_stride + src_stride];
        for (src, dst) in s_row.as_chunks::<4>().0.iter().zip(d_row.as_chunks_mut::<4>().0.iter_mut()) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
    }
}

fn countdown_bar_color(rem_sec: i32) -> [u8; 4] {
    if rem_sec <= 6 {
        [239, 68, 68, 255]
    } else if rem_sec <= 15 {
        [245, 158, 11, 255]
    } else {
        [59, 130, 246, 255]
    }
}

fn approval_card_title(lang: &str, is_risky: bool) -> &'static str {
    match (lang == "en", is_risky) {
        (true, true) => "Risky Action Approval",
        (true, false) => "Tool Approval",
        (false, true) => "Xác nhận thao tác rủi ro",
        (false, false) => "Xác nhận chạy lệnh",
    }
}

fn draw_card_icon(pm: &mut PixmapMut, cx: f32, cy: f32, is_close: bool, col: [u8; 4]) {
    let paint = Paint {
        shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
        anti_alias: true,
        ..Default::default()
    };
    let st = Stroke { width: 1.4, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
    let mut pb = PathBuilder::new();
    if is_close {
        pb.move_to(cx - 3.6, cy - 3.6); pb.line_to(cx + 3.6, cy + 3.6);
        pb.move_to(cx + 3.6, cy - 3.6); pb.line_to(cx - 3.6, cy + 3.6);
    } else {
        if let Some(rc) = tiny_skia::Rect::from_xywh(cx - 2.0, cy - 2.0, 5.5, 6.0) { pb.push_rect(rc); }
        pb.move_to(cx - 3.8, cy + 2.0); pb.line_to(cx - 3.8, cy - 3.8); pb.line_to(cx + 1.8, cy - 3.8);
    }
    if let Some(p) = pb.finish() { pm.stroke_path(&p, &paint, &st, Transform::identity(), None); }
}

fn paint_approval_card_shapes(
    rgba: &mut [u8],
    w: i32,
    h: i32,
    rects: &mut CardRects,
    ctx: &ApprovalRenderCtx<'_>,
    frac: f32,
    rem_sec: i32,
) -> bool {
    let Some(mut pm) = PixmapMut::from_bytes(rgba, w as u32, h as u32) else {
        return false;
    };
    let card_r = (6.0, 4.0, (w - 12) as f32, (h - 10) as f32);
    fill_rr_shadow(&mut pm, card_r, 12.0, 115);
    let border_col = if ctx.is_risky { [239, 68, 68, 120] } else { [255, 255, 255, 22] };
    fill_rr_border(&mut pm, card_r, 12.0, [18, 21, 30, 250], border_col);
    stroke_top_rim(&mut pm, card_r, 12.0, [255, 255, 255, 26]);
    let glow_rgb = if ctx.is_risky { [239, 68, 68] } else { [59, 130, 246] };
    fill_ambient_glow(&mut pm, ((w as f32) * 0.25, 24.0), 150.0, card_r, 12.0, glow_rgb, 20);

    fill_rr(&mut pm, ((w - 122) as f32, 14.0, 42.0, 22.0), 6.0, [9, 11, 16, 230]);
    rects.copy = RectI::new(w - 72, 13, 24, 24);
    rects.close = RectI::new(w - 42, 13, 24, 24);
    for (r, is_cls) in [(rects.copy, false), (rects.close, true)] {
        let hov = r.contains(ctx.hover_pt.0, ctx.hover_pt.1);
        if hov {
            let bg = if is_cls { [185, 28, 28, 220] } else { [39, 47, 67, 235] };
            fill_rr(&mut pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), 6.0, bg);
        }
        draw_card_icon(&mut pm, r.x as f32 + 12.0, r.y as f32 + 12.0, is_cls, if hov { [248, 250, 252, 255] } else { [154, 165, 184, 240] });
    }

    let pill_col = if ctx.is_risky { [127, 29, 29, 120] } else { [56, 98, 168, 52] };
    fill_rr(&mut pm, (18.0, 42.0, 76.0, 20.0), 5.0, pill_col);

    fill_rr_border(&mut pm, (18.0, 68.0, (w - 36) as f32, 90.0), 8.0, [9, 11, 16, 255], [255, 255, 255, 16]);

    fill_rr(&mut pm, (18.0, 166.0, (w - 36) as f32, 4.0), 2.0, [255, 255, 255, 16]);
    fill_rr(&mut pm, (18.0, 166.0, ((w - 36) as f32 * frac).max(4.0), 4.0), 2.0, countdown_bar_color(rem_sec));

    rects.ask = RectI::new(18, 178, 112, 32);
    rects.deny = RectI::new(w - 216, 178, 94, 32);
    rects.allow = RectI::new(w - 114, 178, 96, 32);

    let ask_hov = rects.ask.contains(ctx.hover_pt.0, ctx.hover_pt.1);
    fill_rr(&mut pm, (rects.ask.x as f32, rects.ask.y as f32, rects.ask.w as f32, rects.ask.h as f32), 7.0, if ask_hov { [39, 47, 67, 255] } else { [29, 35, 50, 255] });

    let deny_hov = rects.deny.contains(ctx.hover_pt.0, ctx.hover_pt.1);
    fill_rr_border(&mut pm, (rects.deny.x as f32, rects.deny.y as f32, rects.deny.w as f32, rects.deny.h as f32), 7.0, if deny_hov { [153, 27, 27, 240] } else { [108, 28, 34, 210] }, [248, 113, 113, 95]);

    let alw_hov = rects.allow.contains(ctx.hover_pt.0, ctx.hover_pt.1);
    let alw_rect = (rects.allow.x as f32, rects.allow.y as f32, rects.allow.w as f32, rects.allow.h as f32);
    fill_rr_vgrad(&mut pm, alw_rect, 8.0, if alw_hov { [89, 154, 252, 255] } else { [75, 143, 248, 255] }, if alw_hov { [46, 111, 242, 255] } else { [37, 99, 235, 255] });
    stroke_top_rim(&mut pm, alw_rect, 8.0, [255, 255, 255, 48]);
    true
}

#[allow(clippy::too_many_arguments)]
fn draw_approval_card_texts(
    rgba: &mut [u8],
    w: i32,
    h: i32,
    mask: &mut GdiTextMask,
    fonts: &CardFonts,
    rects: &CardRects,
    ctx: &ApprovalRenderCtx<'_>,
    rem_sec: i32,
    tool: &str,
    detail: &str,
) {
    let cs = (w as usize, h as usize);
    let title = approval_card_title(ctx.lang, ctx.is_risky);
    mask.draw_text(rgba, cs, fonts.title, title, (18, 15), [243, 246, 252, 255]);
    if ctx.q_total > 1 {
        mask.draw_text(rgba, cs, fonts.meta, &format!("1/{}", ctx.q_total), (w - 156, 16), [147, 197, 253, 255]);
    }
    mask.draw_text(rgba, cs, fonts.btn, &format!("{rem_sec}s"), (w - 112, 18), [226, 232, 240, 255]);

    let pill_txt_col = if ctx.is_risky { [252, 165, 165, 255] } else { [164, 198, 245, 255] };
    mask.draw_text(rgba, cs, fonts.meta, &ctx.risk_lbl.to_ascii_uppercase(), (26, 45), pill_txt_col);
    let summary = ctx.req.get("summary").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or(tool);
    let meta_txt = mask.truncate(fonts.meta, summary, w - 116);
    mask.draw_text(rgba, cs, fonts.meta, &meta_txt, (102, 45), [154, 165, 184, 255]);

    for (i, line) in detail.lines().take(4).enumerate() {
        let clipped = mask.truncate(fonts.mono, line, w - 52);
        mask.draw_text(rgba, cs, fonts.mono, &clipped, (26, 75 + (i as i32) * 19), [232, 237, 245, 255]);
    }

    let (lbl_ask, lbl_deny, lbl_allow) = if ctx.lang == "en" {
        ("App (Esc)", "Deny (N)", "Allow (Y)")
    } else {
        ("Mở App (Esc)", "Từ chối (N)", "Cho phép (Y)")
    };
    mask.draw_text(rgba, cs, fonts.btn, lbl_ask, (rects.ask.x + 12, rects.ask.y + 8), [203, 213, 225, 255]);
    mask.draw_text(rgba, cs, fonts.btn, lbl_deny, (rects.deny.x + 12, rects.deny.y + 8), [254, 226, 226, 255]);
    mask.draw_text(rgba, cs, fonts.btn, lbl_allow, (rects.allow.x + 10, rects.allow.y + 8), [255, 255, 255, 255]);
}

pub fn draw_approval_card(
    rgba: &mut Vec<u8>,
    mask: &mut GdiTextMask,
    fonts: &CardFonts,
    rects: &mut CardRects,
    ctx: &ApprovalRenderCtx<'_>,
) -> (i32, i32) {
    let w = CARD_W_APPROVAL;
    let h = 228;
    rgba.resize((w * h * 4) as usize, 0);
    rgba.fill(0);

    let tool = ctx.req.get("tool").and_then(|x| x.as_str()).unwrap_or("");
    let target = ctx.req.get("target").and_then(|x| x.as_str()).unwrap_or("");
    let detail = ctx
        .req
        .get("detail")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(if target.is_empty() { tool } else { target });

    let created = ctx.req.get("createdAt").and_then(|x| x.as_f64()).unwrap_or(ctx.t_ms);
    let expires = ctx.req.get("expiresAt").and_then(|x| x.as_f64()).unwrap_or(created + 55_000.0);
    let total_ms = (expires - created).max(1000.0);
    let rem_ms = (expires - ctx.t_ms).max(0.0);
    let rem_sec = ((rem_ms + 999.0) / 1000.0) as i32;
    let frac = (rem_ms / total_ms).clamp(0.0, 1.0) as f32;

    if !paint_approval_card_shapes(rgba, w, h, rects, ctx, frac, rem_sec) {
        return (w, h);
    }
    draw_approval_card_texts(rgba, w, h, mask, fonts, rects, ctx, rem_sec, tool, detail);
    (w, h)
}

pub fn draw_waiting_card(
    rgba: &mut Vec<u8>,
    mask: &mut GdiTextMask,
    fonts: &CardFonts,
    rects: &mut CardRects,
    pending: &Value,
    lang: &str,
) -> (i32, i32) {
    let w = CARD_W_WAITING;
    let h = 192;
    rgba.resize((w * h * 4) as usize, 0);
    rgba.fill(0);

    let cat = pending.get("category").and_then(|x| x.as_str()).unwrap_or("native_confirm");
    let detail = pending.get("detail").and_then(|x| x.as_str()).unwrap_or("");

    if let Some(mut pm) = PixmapMut::from_bytes(rgba, w as u32, h as u32) {
        let card_r = (6.0, 4.0, (w - 12) as f32, (h - 10) as f32);
        fill_rr_shadow(&mut pm, card_r, 12.0, 110);
        fill_rr_border(&mut pm, card_r, 12.0, [18, 21, 30, 250], [245, 158, 11, 115]);
        stroke_top_rim(&mut pm, card_r, 12.0, [255, 255, 255, 24]);
        fill_ambient_glow(&mut pm, ((w as f32) * 0.25, 24.0), 140.0, card_r, 12.0, [245, 158, 11], 18);

        rects.close = RectI::new(w - 42, 13, 24, 24);
        draw_card_icon(&mut pm, rects.close.x as f32 + 12.0, rects.close.y as f32 + 12.0, true, [154, 165, 184, 240]);
        fill_rr_border(&mut pm, (18.0, 60.0, (w - 36) as f32, 74.0), 8.0, [9, 11, 16, 255], [255, 255, 255, 16]);

        rects.dismiss = RectI::new(w - 220, 144, 92, 32);
        rects.focus = RectI::new(w - 120, 144, 102, 32);
        fill_rr(&mut pm, (rects.dismiss.x as f32, rects.dismiss.y as f32, rects.dismiss.w as f32, rects.dismiss.h as f32), 7.0, [29, 35, 50, 255]);
        let foc_rect = (rects.focus.x as f32, rects.focus.y as f32, rects.focus.w as f32, rects.focus.h as f32);
        fill_rr_vgrad(&mut pm, foc_rect, 8.0, [75, 143, 248, 255], [37, 99, 235, 255]);
        stroke_top_rim(&mut pm, foc_rect, 8.0, [255, 255, 255, 48]);
    } else {
        return (w, h);
    }

    let cs = (w as usize, h as usize);
    let title = if lang == "en" { "Antigravity is waiting" } else { "Antigravity đang chờ bạn" };
    mask.draw_text(rgba, cs, fonts.title, title, (18, 15), [252, 211, 77, 255]);
    mask.draw_text(rgba, cs, fonts.meta, &format!("Category: {cat}"), (18, 38), [154, 165, 184, 255]);

    for (i, line) in detail.lines().take(3).enumerate() {
        let clipped = mask.truncate(fonts.mono, line, w - 52);
        mask.draw_text(rgba, cs, fonts.mono, &clipped, (26, 68 + (i as i32) * 19), [232, 237, 245, 255]);
    }

    let (lbl_dis, lbl_foc) = if lang == "en" { ("Dismiss", "Focus App") } else { ("Bỏ qua", "Mở App") };
    mask.draw_text(rgba, cs, fonts.btn, lbl_dis, (rects.dismiss.x + 20, rects.dismiss.y + 8), [203, 213, 225, 255]);
    mask.draw_text(rgba, cs, fonts.btn, lbl_foc, (rects.focus.x + 22, rects.focus.y + 8), [255, 255, 255, 255]);

    (w, h)
}
