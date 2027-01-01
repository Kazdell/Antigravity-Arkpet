use serde_json::Value;
use tiny_skia::PixmapMut;
use windows_sys::Win32::Graphics::Gdi::HFONT;

use crate::platform::gfx::{
    fill_rr, fill_rr_border, fill_rr_shadow, DibSurface,
    GdiTextMask, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{DpiScale, ThemePalette, RAD_CARD, RAD_CTRL, RAD_WINDOW};

pub const CARD_W_APPROVAL: i32 = 536;
pub const CARD_W_WAITING: i32 = 378;

#[derive(Default)]
pub struct CardRects {
    pub copy: RectI,
    pub close: RectI,
    pub allow: RectI,
    pub always: RectI,
    pub deny: RectI,
    pub ask: RectI,
    pub folder: RectI,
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
    pub scale: DpiScale,
    pub palette: ThemePalette,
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

fn countdown_bar_color(rem_sec: i32, p: &ThemePalette) -> [u8; 4] {
    if rem_sec <= 6 {
        p.status_danger
    } else if rem_sec <= 15 {
        p.status_warn
    } else {
        p.accent
    }
}

fn approval_card_title(lang: &str, is_risky: bool) -> &'static str {
    if is_risky {
        crate::core::i18n::tr(lang, "Xác nhận thao tác rủi ro", "Risky Action Approval", "高风险操作确认")
    } else {
        crate::core::i18n::tr(lang, "Xác nhận chạy lệnh", "Tool Approval", "工具执行确认")
    }
}

fn is_mcp_readonly(req: &Value) -> bool {
    let is_mcp = req.get("source").and_then(|x| x.as_str()) == Some("mcp");
    let tool = req.get("tool").and_then(|x| x.as_str()).unwrap_or("");
    is_mcp && crate::core::assistant::tool_supports_folder_rule(tool)
}

fn paint_header_buttons(
    pm: &mut PixmapMut<'_>,
    w: i32,
    rects: &mut CardRects,
    hover_pt: (i32, i32),
    scale: DpiScale,
    p: &ThemePalette,
) {
    let (btn, gap, y, pad) = (scale.dp(28), scale.dp(4), scale.dp(12), scale.dp(18));
    let rad = scale.dpf(RAD_CTRL);
    let ico_sz = scale.dpf(13.0);
    rects.close = RectI::new(w - pad - btn, y, btn, btn);
    rects.copy = RectI::new(rects.close.x - gap - btn, y, btn, btn);
    fill_rr(
        pm,
        (
            (rects.copy.x - scale.dp(50)) as f32,
            (y + scale.dp(2)) as f32,
            scale.dpf(44.0),
            scale.dpf(24.0),
        ),
        rad,
        p.bg_base,
    );
    for (r, ico, is_cls) in [(rects.copy, IconKind::Copy, false), (rects.close, IconKind::Close, true)] {
        let hov = r.contains(hover_pt.0, hover_pt.1);
        if hov {
            let bg = if is_cls { p.err_bg } else { p.bg_surface1 };
            fill_rr(pm, (r.x as f32, r.y as f32, r.w as f32, r.h as f32), rad, bg);
        }
        draw_icon(
            pm,
            ico,
            r.x as f32 + r.w as f32 * 0.5,
            r.y as f32 + r.h as f32 * 0.5,
            ico_sz,
            if hov { p.ink_primary } else { p.ink_secondary },
        );
    }
}

fn paint_action_buttons(pm: &mut PixmapMut<'_>, w: i32, rects: &mut CardRects, ctx: &ApprovalRenderCtx<'_>) {
    let s = ctx.scale;
    let p = &ctx.palette;
    let is_mcp = ctx.req.get("source").and_then(|x| x.as_str()) == Some("mcp");
    let show_folder = is_mcp_readonly(ctx.req);
    let (pad, gap, btn_y, btn_h) = (s.dp(18), s.dp(6), s.dp(178), s.dp(32));
    let rad = s.dpf(RAD_CTRL);
    if !is_mcp {
        rects.ask = RectI::new(pad, btn_y, s.dp(92), btn_h);
        rects.folder = RectI::default();
    } else if show_folder {
        rects.ask = RectI::default();
        rects.folder = RectI::new(pad, btn_y, s.dp(94), btn_h);
    } else {
        rects.ask = RectI::default();
        rects.folder = RectI::default();
    }
    let allow_w = s.dp(102);
    let always_w = s.dp(130);
    let deny_w = s.dp(90);
    rects.allow = RectI::new(w - pad - allow_w, btn_y, allow_w, btn_h);
    rects.always = RectI::new(rects.allow.x - gap - always_w, btn_y, always_w, btn_h);
    rects.deny = RectI::new(rects.always.x - gap - deny_w, btn_y, deny_w, btn_h);

    if rects.ask.w > 0 {
        let ask_hov = rects.ask.contains(ctx.hover_pt.0, ctx.hover_pt.1);
        fill_rr(pm, (rects.ask.x as f32, rects.ask.y as f32, rects.ask.w as f32, rects.ask.h as f32), rad, if ask_hov { p.bg_surface1 } else { p.bg_surface0 });
    }

    if rects.folder.w > 0 {
        let fld_hov = rects.folder.contains(ctx.hover_pt.0, ctx.hover_pt.1);
        fill_rr_border(
            pm,
            (rects.folder.x as f32, rects.folder.y as f32, rects.folder.w as f32, rects.folder.h as f32),
            rad,
            if fld_hov { p.accent_soft_hov } else { p.accent_soft_bg },
            p.accent_ring,
        );
    }

    let deny_hov = rects.deny.contains(ctx.hover_pt.0, ctx.hover_pt.1);
    fill_rr_border(
        pm,
        (rects.deny.x as f32, rects.deny.y as f32, rects.deny.w as f32, rects.deny.h as f32),
        rad,
        if deny_hov { p.err_bg } else { p.bg_surface0 },
        p.status_danger,
    );

    let alws_hov = rects.always.contains(ctx.hover_pt.0, ctx.hover_pt.1);
    fill_rr_border(
        pm,
        (rects.always.x as f32, rects.always.y as f32, rects.always.w as f32, rects.always.h as f32),
        rad,
        if alws_hov { p.accent_soft_hov } else { p.accent_soft_bg },
        p.accent_ring,
    );

    let alw_hov = rects.allow.contains(ctx.hover_pt.0, ctx.hover_pt.1);
    let alw_rect = (rects.allow.x as f32, rects.allow.y as f32, rects.allow.w as f32, rects.allow.h as f32);
    fill_rr(pm, alw_rect, rad, if alw_hov { p.accent_hov } else { p.accent });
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
    let s = ctx.scale;
    let p = &ctx.palette;
    let win_rad = s.dpf(RAD_WINDOW);
    let card_rad = s.dpf(RAD_CARD);
    let ctrl_rad = s.dpf(RAD_CTRL);
    let card_r = (s.dpf(6.0), s.dpf(4.0), (w - s.dp(12)) as f32, (h - s.dp(10)) as f32);
    fill_rr_shadow(&mut pm, card_r, win_rad, 115);
    fill_rr_border(&mut pm, card_r, win_rad, p.bg_mantle, p.border_subtle);
    let hdr_tint = if ctx.is_risky { p.danger_soft_bg } else { p.warn_soft_bg };
    fill_rr(&mut pm, (card_r.0 + 1.0, card_r.1 + 1.0, (card_r.2 - 2.0).max(1.0), s.dpf(36.0)), card_rad, hdr_tint);

    paint_header_buttons(&mut pm, w, rects, ctx.hover_pt, s, p);

    let pill_col = if ctx.is_risky { p.err_bg } else { p.accent_soft_bg };
    let pad = s.dpf(18.0);
    let inner_w = (w - s.dp(36)) as f32;
    fill_rr(&mut pm, (pad, s.dpf(44.0), s.dpf(76.0), s.dpf(20.0)), ctrl_rad, pill_col);
    fill_rr_border(&mut pm, (pad, s.dpf(68.0), inner_w, s.dpf(90.0)), card_rad, p.bg_base, p.border_subtle);
    fill_rr(&mut pm, (pad, s.dpf(166.0), inner_w, s.dpf(4.0)), s.dpf(2.0), p.border_subtle);
    fill_rr(&mut pm, (pad, s.dpf(166.0), (inner_w * frac).max(s.dpf(4.0)), s.dpf(4.0)), s.dpf(2.0), countdown_bar_color(rem_sec, p));

    paint_action_buttons(&mut pm, w, rects, ctx);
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
    let s = ctx.scale;
    let p = &ctx.palette;
    let cs = (w as usize, h as usize);
    let title = approval_card_title(ctx.lang, ctx.is_risky);
    mask.draw_text(rgba, cs, fonts.title, title, (s.dp(18), s.dp(15)), p.ink_primary);
    if ctx.q_total > 1 {
        mask.draw_text(rgba, cs, fonts.mono, &format!("1/{}", ctx.q_total), (rects.copy.x - s.dp(88), s.dp(16)), p.accent_soft_fg);
    }
    mask.draw_text(rgba, cs, fonts.mono, &format!("{rem_sec}s"), (rects.copy.x - s.dp(42), s.dp(18)), p.ink_primary);

    let pill_txt_col = if ctx.is_risky { p.status_danger } else { p.accent_soft_fg };
    mask.draw_text(rgba, cs, fonts.meta, &ctx.risk_lbl.to_ascii_uppercase(), (s.dp(26), s.dp(47)), pill_txt_col);
    let summary = ctx.req.get("summary").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or(tool);
    let meta_txt = mask.truncate(fonts.meta, summary, w - s.dp(116));
    mask.draw_text(rgba, cs, fonts.meta, &meta_txt, (s.dp(102), s.dp(47)), p.ink_secondary);

    for (i, line) in detail.lines().take(4).enumerate() {
        let clipped = mask.truncate(fonts.mono, line, w - s.dp(52));
        mask.draw_text(rgba, cs, fonts.mono, &clipped, (s.dp(26), s.dp(75) + (i as i32) * s.dp(19)), p.ink_primary);
    }

    let lbl_ask = crate::core::i18n::tr(ctx.lang, "Mở App (Esc)", "App (Esc)", "打开应用 (Esc)");
    let lbl_deny = crate::core::i18n::tr(ctx.lang, "Từ chối (N)", "Deny (N)", "拒绝 (N)");
    let lbl_always = crate::core::i18n::tr(ctx.lang, "Luôn phép (A)", "Always (A)", "永久允许 (A)");
    let lbl_allow = crate::core::i18n::tr(ctx.lang, "Cho phép (Y)", "Allow (Y)", "允许 (Y)");
    let lbl_folder = crate::core::i18n::tr(ctx.lang, "Thư mục (F)", "Folder (F)", "文件夹 (F)");
    let btn_ty = s.dp(8);
    if rects.ask.w > 0 {
        mask.draw_text(rgba, cs, fonts.btn, lbl_ask, (rects.ask.x + s.dp(8), rects.ask.y + btn_ty), p.ink_primary);
    }
    if rects.folder.w > 0 {
        mask.draw_text(rgba, cs, fonts.btn, lbl_folder, (rects.folder.x + s.dp(10), rects.folder.y + btn_ty), p.accent_soft_fg);
    }
    mask.draw_text(rgba, cs, fonts.btn, lbl_deny, (rects.deny.x + s.dp(10), rects.deny.y + btn_ty), p.err_fg);
    mask.draw_text(rgba, cs, fonts.btn, lbl_always, (rects.always.x + s.dp(10), rects.always.y + btn_ty), p.accent_soft_fg);
    mask.draw_text(rgba, cs, fonts.btn, lbl_allow, (rects.allow.x + s.dp(10), rects.allow.y + btn_ty), p.ink_on_accent);
}

pub fn draw_approval_card(
    rgba: &mut Vec<u8>,
    mask: &mut GdiTextMask,
    fonts: &CardFonts,
    rects: &mut CardRects,
    ctx: &ApprovalRenderCtx<'_>,
) -> (i32, i32) {
    let w = ctx.scale.dp(CARD_W_APPROVAL);
    let h = ctx.scale.dp(228);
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

    let created = ctx
        .req
        .get("createdAt")
        .and_then(|x| x.as_f64())
        .map(super::normalize_expires_ms)
        .filter(|&v| v > 0.0)
        .unwrap_or(ctx.t_ms);
    let expires = ctx
        .req
        .get("expiresAt")
        .and_then(|x| x.as_f64())
        .map(super::normalize_expires_ms)
        .filter(|&v| v > 0.0)
        .unwrap_or(created + 55_000.0);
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

#[allow(clippy::too_many_arguments)]
pub fn draw_waiting_card(
    rgba: &mut Vec<u8>,
    mask: &mut GdiTextMask,
    fonts: &CardFonts,
    rects: &mut CardRects,
    pending: &Value,
    lang: &str,
    scale: DpiScale,
    palette: ThemePalette,
) -> (i32, i32) {
    let w = scale.dp(CARD_W_WAITING);
    let h = scale.dp(192);
    rects.folder = RectI::default();
    rects.always = RectI::default();
    rgba.resize((w * h * 4) as usize, 0);
    rgba.fill(0);

    let p = &palette;
    let cat = pending.get("category").and_then(|x| x.as_str()).unwrap_or("native_confirm");
    let detail = pending.get("detail").and_then(|x| x.as_str()).unwrap_or("");

    if let Some(mut pm) = PixmapMut::from_bytes(rgba, w as u32, h as u32) {
        let win_rad = scale.dpf(RAD_WINDOW);
        let card_rad = scale.dpf(RAD_CARD);
        let ctrl_rad = scale.dpf(RAD_CTRL);
        let card_r = (scale.dpf(6.0), scale.dpf(4.0), (w - scale.dp(12)) as f32, (h - scale.dp(10)) as f32);
        fill_rr_shadow(&mut pm, card_r, win_rad, 110);
        fill_rr_border(&mut pm, card_r, win_rad, p.bg_mantle, p.border_subtle);
        fill_rr(&mut pm, (card_r.0 + 1.0, card_r.1 + 1.0, (card_r.2 - 2.0).max(1.0), scale.dpf(36.0)), card_rad, p.warn_soft_bg);

        let cls_sz = scale.dp(28);
        rects.close = RectI::new(w - scale.dp(18) - cls_sz, scale.dp(12), cls_sz, cls_sz);
        draw_icon(
            &mut pm,
            IconKind::Close,
            rects.close.x as f32 + rects.close.w as f32 * 0.5,
            rects.close.y as f32 + rects.close.h as f32 * 0.5,
            scale.dpf(13.0),
            p.ink_secondary,
        );
        fill_rr_border(&mut pm, (scale.dpf(18.0), scale.dpf(60.0), (w - scale.dp(36)) as f32, scale.dpf(74.0)), card_rad, p.bg_base, p.border_subtle);

        let btn_y = scale.dp(144);
        let btn_h = scale.dp(32);
        let foc_w = scale.dp(102);
        let dis_w = scale.dp(92);
        let gap = scale.dp(8);
        rects.focus = RectI::new(w - scale.dp(18) - foc_w, btn_y, foc_w, btn_h);
        rects.dismiss = RectI::new(rects.focus.x - gap - dis_w, btn_y, dis_w, btn_h);
        fill_rr(&mut pm, (rects.dismiss.x as f32, rects.dismiss.y as f32, rects.dismiss.w as f32, rects.dismiss.h as f32), ctrl_rad, p.bg_surface0);
        let foc_rect = (rects.focus.x as f32, rects.focus.y as f32, rects.focus.w as f32, rects.focus.h as f32);
        fill_rr(&mut pm, foc_rect, ctrl_rad, p.accent);
    } else {
        return (w, h);
    }

    let cs = (w as usize, h as usize);
    let title = crate::core::i18n::tr(
        lang,
        "Antigravity đang chờ bạn",
        "Antigravity is waiting",
        "Antigravity 正在等待确认",
    );
    mask.draw_text(rgba, cs, fonts.title, title, (scale.dp(18), scale.dp(15)), p.status_warn);
    let cat_lbl = crate::core::i18n::tr(lang, "Loại", "Category", "类型");
    mask.draw_text(rgba, cs, fonts.meta, &format!("{cat_lbl}: {cat}"), (scale.dp(18), scale.dp(38)), p.ink_secondary);

    for (i, line) in detail.lines().take(3).enumerate() {
        let clipped = mask.truncate(fonts.mono, line, w - scale.dp(52));
        mask.draw_text(rgba, cs, fonts.mono, &clipped, (scale.dp(26), scale.dp(68) + (i as i32) * scale.dp(19)), p.ink_primary);
    }

    let lbl_dis = crate::core::i18n::tr(lang, "Bỏ qua", "Dismiss", "忽略");
    let lbl_foc = crate::core::i18n::tr(lang, "Mở App", "Focus App", "聚焦应用");
    let btn_ty = scale.dp(8);
    mask.draw_text(rgba, cs, fonts.btn, lbl_dis, (rects.dismiss.x + scale.dp(20), rects.dismiss.y + btn_ty), p.ink_primary);
    mask.draw_text(rgba, cs, fonts.btn, lbl_foc, (rects.focus.x + scale.dp(22), rects.focus.y + btn_ty), p.ink_on_accent);

    (w, h)
}
