use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::OnceLock;

use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, Paint, Path, PathBuilder, PixmapMut,
    Point, RadialGradient, SpreadMode, Stroke, Transform,
};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    EnumFontFamiliesExW, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject,
    TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, FF_MODERN, FF_SWISS, FIXED_PITCH, FW_BOLD, FW_NORMAL, HBITMAP, HDC, HFONT,
    HGDIOBJ, LOGFONTW, OUT_TT_PRECIS, TEXTMETRICW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::ui::theme::{CatppuccinFlavor, DpiScale, ThemePalette, UiAccent};

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDpiForWindow(hwnd: HWND) -> u32;
}

pub const KAPPA: f32 = 0.552_284_8;

pub fn wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// 32-bpp top-down DIB surface for layered UpdateLayeredWindow or BitBlt painting.
pub struct DibSurface {
    pub hdc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
    surface_gen: u64,
}

impl DibSurface {
    pub fn empty() -> Self {
        Self {
            hdc: std::ptr::null_mut(),
            hbmp: std::ptr::null_mut(),
            old_bmp: std::ptr::null_mut(),
            bits: std::ptr::null_mut(),
            w: 0,
            h: 0,
            surface_gen: 0,
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.hdc.is_null() && !self.bits.is_null() && self.w > 0 && self.h > 0
    }

    pub fn new(w: i32, h: i32) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            let bmi = make_dib_bmi(w, h);
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old_bmp = SelectObject(hdc, hbmp as _);
            Self {
                hdc,
                hbmp,
                old_bmp,
                bits: bits as *mut u8,
                w,
                h,
                surface_gen: 0,
            }
        }
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.surface_gen
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        if self.bits.is_null() {
            return &mut [];
        }
        let len = (self.w.max(0) as usize) * (self.h.max(0) as usize) * 4;
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    pub fn present_rgba(&mut self, rgba: &[u8]) {
        if !self.is_valid() {
            return;
        }
        let bgra = self.as_mut_slice();
        swizzle_rgba_slice_to_bgra(bgra, rgba);
        self.surface_gen = self.surface_gen.wrapping_add(1);
    }

    pub fn present_rgba_rect(&mut self, rgba: &[u8], rect: RectI) -> bool {
        if !self.is_valid() {
            return false;
        }
        let Some((x0, y0, x1, y1)) = clamp_rect_bounds(rect, self.w, self.h) else {
            return false;
        };
        let w_u = self.w.max(0) as usize;
        let stride = w_u * 4;
        let expected_len = stride * (self.h.max(0) as usize);
        let bgra = self.as_mut_slice();
        if bgra.len() < expected_len || rgba.len() < expected_len {
            return false;
        }
        if x0 == 0 && x1 == w_u {
            let start = y0 * stride;
            let end = y1 * stride;
            swizzle_rgba_slice_to_bgra(&mut bgra[start..end], &rgba[start..end]);
        } else {
            let row_start = x0 * 4;
            let row_end = x1 * 4;
            for y in y0..y1 {
                let base = y * stride;
                swizzle_rgba_slice_to_bgra(
                    &mut bgra[base + row_start..base + row_end],
                    &rgba[base + row_start..base + row_end],
                );
            }
        }
        self.surface_gen = self.surface_gen.wrapping_add(1);
        true
    }

    /// Swizzles either only `dirty` rect or the full surface when `dirty` is `None`.
    /// Returns `false` when `dirty` is completely clipped out (skipping unnecessary swizzle).
    pub fn present_rgba_dirty(&mut self, rgba: &[u8], dirty: Option<RectI>) -> bool {
        match dirty {
            Some(rect) => self.present_rgba_rect(rgba, rect),
            None => {
                if !self.is_valid() {
                    return false;
                }
                self.present_rgba(rgba);
                true
            }
        }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.hdc.is_null() {
                if !self.old_bmp.is_null() {
                    SelectObject(self.hdc, self.old_bmp);
                }
                DeleteDC(self.hdc);
            }
            if !self.hbmp.is_null() {
                DeleteObject(self.hbmp as _);
            }
        }
    }
}

#[inline]
pub fn blend_premul_pixel(dst_px: &mut [u8], src_px: &[u8]) {
    let sa = src_px[3];
    if sa == 0 {
        return;
    }
    if sa == 255 || dst_px[3] == 0 {
        dst_px.copy_from_slice(src_px);
        return;
    }
    let inv = 255 - sa as u32;
    for i in 0..4 {
        let v = dst_px[i] as u32 * inv + 127;
        let mul = (v + 1 + (v >> 8)) >> 8;
        dst_px[i] = (src_px[i] as u32 + mul).min(255) as u8;
    }
}

fn make_dib_bmi(w: i32, h: i32) -> BITMAPINFO {
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    bmi
}

#[inline]
fn swizzle_rgba_to_bgra(src: [u8; 4]) -> [u8; 4] {
    let px = u32::from_le_bytes(src);
    let swapped = (px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16);
    swapped.to_le_bytes()
}

#[inline]
pub(crate) fn swizzle_rgba_slice_to_bgra(dst: &mut [u8], src: &[u8]) {
    let len = dst.len().min(src.len()) & !3;
    let (d_chunks, d_rem) = dst[..len].as_chunks_mut::<32>();
    let (s_chunks, s_rem) = src[..len].as_chunks::<32>();
    for (dc, sc) in d_chunks.iter_mut().zip(s_chunks.iter()) {
        for i in 0..8 {
            let off = i * 4;
            let px = [sc[off], sc[off + 1], sc[off + 2], sc[off + 3]];
            let out = swizzle_rgba_to_bgra(px);
            dc[off..off + 4].copy_from_slice(&out);
        }
    }
    for (d, s) in d_rem.as_chunks_mut::<4>().0.iter_mut().zip(s_rem.as_chunks::<4>().0.iter()) {
        *d = swizzle_rgba_to_bgra(*s);
    }
}

pub fn union_opt_rect(a: Option<RectI>, b: Option<RectI>) -> Option<RectI> {
    let valid = |r: RectI| (r.w > 0 && r.h > 0).then_some(r);
    match (a.and_then(valid), b.and_then(valid)) {
        (None, None) => None,
        (Some(r), None) | (None, Some(r)) => Some(r),
        (Some(r1), Some(r2)) => {
            let x0 = r1.x.min(r2.x);
            let y0 = r1.y.min(r2.y);
            let x1 = r1.x.saturating_add(r1.w).max(r2.x.saturating_add(r2.w));
            let y1 = r1.y.saturating_add(r1.h).max(r2.y.saturating_add(r2.h));
            Some(RectI::new(x0, y0, x1 - x0, y1 - y0))
        }
    }
}

pub fn zero_rgba_rect(buf: &mut [u8], w: usize, h: usize, rect: RectI) {
    let Some(stride) = w.checked_mul(4) else {
        return;
    };
    let Some(expected_len) = stride.checked_mul(h) else {
        return;
    };
    if buf.len() < expected_len {
        return;
    }
    let Some((x0, y0, x1, y1)) = clamp_rect_bounds(rect, w as i32, h as i32) else {
        return;
    };
    if x0 == 0 && x1 == w {
        buf[y0 * stride..y1 * stride].fill(0);
    } else {
        let row_start = x0 * 4;
        let row_end = x1 * 4;
        for y in y0..y1 {
            let base = y * stride;
            buf[base + row_start..base + row_end].fill(0);
        }
    }
}

pub fn compute_alpha_bbox(rgba: &[u8], w: usize, h: usize) -> Option<RectI> {
    if w == 0 || h == 0 {
        return None;
    }
    let stride = w.checked_mul(4)?;
    let expected_len = stride.checked_mul(h)?;
    if rgba.len() < expected_len {
        return None;
    }
    let mut min_x = w;
    let mut max_x = 0usize;
    let mut min_y = h;
    let mut max_y = 0usize;
    let mut found = false;
    for y in 0..h {
        let pixels = rgba[y * stride..(y + 1) * stride].as_chunks::<4>().0;
        let Some(row_min) = pixels.iter().position(|px| (u32::from_le_bytes(*px) & 0xFF00_0000) != 0) else {
            continue;
        };
        let row_max = pixels
            .iter()
            .rposition(|px| (u32::from_le_bytes(*px) & 0xFF00_0000) != 0)
            .unwrap_or(row_min);
        if !found {
            min_y = y;
            found = true;
        }
        max_y = y;
        if row_min < min_x {
            min_x = row_min;
        }
        if row_max > max_x {
            max_x = row_max;
        }
    }
    found.then(|| {
        RectI::new(
            min_x as i32,
            min_y as i32,
            (max_x - min_x + 1) as i32,
            (max_y - min_y + 1) as i32,
        )
    })
}

fn clamp_rect_bounds(rect: RectI, w: i32, h: i32) -> Option<(usize, usize, usize, usize)> {
    let (cw, ch) = (w.max(0), h.max(0));
    if cw == 0 || ch == 0 {
        return None;
    }
    let x0 = rect.x.clamp(0, cw) as usize;
    let x1 = rect.x.saturating_add(rect.w).clamp(0, cw) as usize;
    let y0 = rect.y.clamp(0, ch) as usize;
    let y1 = rect.y.saturating_add(rect.h).clamp(0, ch) as usize;
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
}

fn scan_alpha_vbounds(rgba: &[u8], w: usize, h: usize, thresh: u8) -> Option<(usize, usize)> {
    let stride = w * 4;
    let row_hit = |y: usize| -> bool {
        let row = &rgba[y * stride..(y + 1) * stride];
        let mut i = 3;
        while i < stride {
            if row[i] >= thresh {
                return true;
            }
            i += 4;
        }
        false
    };
    let top = (0..h).position(row_hit)?;
    let bot = (top..h).rposition(row_hit).map_or(top + 1, |y| top + y + 1);
    Some((top, bot))
}

pub fn compute_visible_vbounds(rgba: &[u8], w: usize, h: usize) -> (usize, usize) {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return (0, h);
    }
    if let Some((top, bot)) = scan_alpha_vbounds(rgba, w, h, 96) {
        // Guard against semi-transparent models (e.g., Ethan camo) where only a tiny badge exceeds alpha=96.
        if bot - top >= h / 4 {
            return (top, bot);
        }
    }
    scan_alpha_vbounds(rgba, w, h, 24).unwrap_or((0, h))
}

fn scan_alpha_vbounds_bbox(
    rgba: &[u8],
    w: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    thresh: u8,
) -> Option<(usize, usize)> {
    let stride = w * 4;
    let row_hit = |y: usize| {
        let row = &rgba[y * stride..y * stride + x1 * 4];
        (x0 * 4 + 3..x1 * 4).step_by(4).any(|i| row[i] >= thresh)
    };
    let top = (y0..y1).position(row_hit).map(|o| y0 + o)?;
    let bot = (top..y1).rposition(row_hit).map_or(top + 1, |o| top + o + 1);
    Some((top, bot))
}

/// Restricts visible vertical alpha scan to exclusive `bbox` `(x0, y0, x1, y1)` when valid.
pub fn compute_visible_vbounds_in_bbox(
    rgba: &[u8],
    w: usize,
    h: usize,
    bbox: Option<(usize, usize, usize, usize)>,
) -> (usize, usize) {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return (0, h);
    }
    if let Some((rx0, ry0, rx1, ry1)) = bbox {
        let (x0, y0, x1, y1) = (rx0.min(w), ry0.min(h), rx1.min(w), ry1.min(h));
        if x1 > x0 && y1 > y0 {
            if let Some((top, bot)) = scan_alpha_vbounds_bbox(rgba, w, (x0, y0, x1, y1), 96) {
                if bot - top >= h / 4 { return (top, bot); }
            }
            return scan_alpha_vbounds_bbox(rgba, w, (x0, y0, x1, y1), 24).unwrap_or((0, h));
        }
    }
    compute_visible_vbounds(rgba, w, h)
}

/// Dirty-gate for `UpdateLayeredWindow`: skips redundant DWM commits when surface content,
/// destination position, size, and alpha are unchanged from the last presentation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayeredPresentGate {
    hwnd_key: usize,
    last_surface_gen: u64,
    last_pt_x: i32,
    last_pt_y: i32,
    last_w: i32,
    last_h: i32,
    last_alpha: u8,
    has_presented: bool,
}

impl LayeredPresentGate {
    pub fn should_present(
        &mut self,
        hwnd_key: usize,
        surface_gen: u64,
        pt_dst: POINT,
        w: i32,
        h: i32,
        alpha: u8,
    ) -> bool {
        if self.has_presented
            && self.hwnd_key == hwnd_key
            && self.last_surface_gen == surface_gen
            && self.last_pt_x == pt_dst.x
            && self.last_pt_y == pt_dst.y
            && self.last_w == w
            && self.last_h == h
            && self.last_alpha == alpha
        {
            return false;
        }
        self.hwnd_key = hwnd_key;
        self.last_surface_gen = surface_gen;
        self.last_pt_x = pt_dst.x;
        self.last_pt_y = pt_dst.y;
        self.last_w = w;
        self.last_h = h;
        self.last_alpha = alpha;
        self.has_presented = true;
        true
    }
}

pub fn present_layered_surface_alpha(hwnd: HWND, surface: &DibSurface, pt_dst: POINT, alpha: u8) {
    let sz = SIZE {
        cx: surface.w,
        cy: surface.h,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            std::ptr::null_mut(),
            &pt_dst,
            &sz,
            surface.hdc,
            &pt_src,
            0 as COLORREF,
            &blend,
            ULW_ALPHA,
        );
    }
}

pub fn present_layered_surface_if_dirty(
    hwnd: HWND,
    surface: &DibSurface,
    pt_dst: POINT,
    alpha: u8,
    gate: &mut LayeredPresentGate,
) -> bool {
    if !gate.should_present(hwnd as usize, surface.generation(), pt_dst, surface.w, surface.h, alpha) {
        return false;
    }
    present_layered_surface_alpha(hwnd, surface, pt_dst, alpha);
    true
}

pub fn present_layered_surface(hwnd: HWND, surface: &DibSurface, pt_dst: POINT) {
    present_layered_surface_alpha(hwnd, surface, pt_dst, 255);
}

pub fn blit_rgba_premul(
    canvas: &mut [u8],
    csize: (usize, usize),
    src: &[u8],
    ssize: (usize, usize),
    dst: (i32, i32),
) {
    let clip = RectI::new(0, 0, csize.0 as i32, csize.1 as i32);
    blit_rgba_premul_clipped(canvas, csize, src, ssize, dst, clip);
}

fn compute_blit_bounds(
    cw: usize,
    ch: usize,
    sw: usize,
    sh: usize,
    dst: (i32, i32),
    clip: RectI,
) -> Option<(usize, usize, usize, usize)> {
    if clip.w <= 0 || clip.h <= 0 {
        return None;
    }
    let cx0 = clip.x.max(0);
    let cy0 = clip.y.max(0);
    let cx1 = (clip.x + clip.w).min(cw as i32);
    let cy1 = (clip.y + clip.h).min(ch as i32);
    if cx0 >= cx1 || cy0 >= cy1 {
        return None;
    }
    let x_start = (cx0 as i64 - dst.0 as i64).clamp(0, sw as i64) as usize;
    let x_end = (cx1 as i64 - dst.0 as i64).clamp(0, sw as i64) as usize;
    let y_start = (cy0 as i64 - dst.1 as i64).clamp(0, sh as i64) as usize;
    let y_end = (cy1 as i64 - dst.1 as i64).clamp(0, sh as i64) as usize;
    Some((x_start, x_end, y_start, y_end))
}

pub fn blit_rgba_premul_clipped(
    canvas: &mut [u8],
    csize: (usize, usize),
    src: &[u8],
    ssize: (usize, usize),
    dst: (i32, i32),
    clip: RectI,
) {
    let (cw, ch) = csize;
    let (sw, sh) = ssize;
    if src.len() < sw * sh * 4 || canvas.len() < cw * ch * 4 {
        return;
    }
    let Some((x_start, x_end, y_start, y_end)) = compute_blit_bounds(cw, ch, sw, sh, dst, clip) else {
        return;
    };

    for sy in y_start..y_end {
        let dy = (dst.1 as i64 + sy as i64) as usize;
        let srow = &src[sy * sw * 4..(sy + 1) * sw * 4];
        let drow = &mut canvas[dy * cw * 4..(dy + 1) * cw * 4];
        for sx in x_start..x_end {
            let dx = (dst.0 as i64 + sx as i64) as usize;
            let si = sx * 4;
            let di = dx * 4;
            blend_premul_pixel(&mut drow[di..di + 4], &srow[si..si + 4]);
        }
    }
}

pub mod backdrop;
mod draw;
pub mod scratch;
mod dwrite_text;
mod text;

pub use self::draw::*;
pub use self::text::*;

#[cfg(test)]
mod tests {
    use super::{compute_visible_vbounds, stroke_focus_ring, window_dpi_scale};
    use crate::ui::theme::DpiScale;

    #[test]
    fn test_window_dpi_scale_null_and_focus_ring() {
        assert_eq!(window_dpi_scale(std::ptr::null_mut()), DpiScale::DEFAULT);
        let mut pm = tiny_skia::Pixmap::new(32, 32).unwrap();
        let mut mut_pm = pm.as_mut();
        stroke_focus_ring(&mut mut_pm, (4.0, 4.0, 24.0, 24.0), 4.0, DpiScale(1.5));
        assert!(pm.data().as_chunks::<4>().0.iter().any(|px| px[3] > 0));
    }

    #[test]
    fn test_compute_visible_vbounds_offset_and_translucent() {
        let (w, h) = (10, 100);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 20..85 {
            rgba[(y * w + 5) * 4 + 3] = 220;
        }
        assert_eq!(compute_visible_vbounds(&rgba, w, h), (20, 85));

        // Translucent body (alpha=48) with one small opaque pin (alpha=200) must not collapse to the pin.
        let mut camo = vec![0u8; w * h * 4];
        for y in 18..90 {
            camo[(y * w + 5) * 4 + 3] = if (60..63).contains(&y) { 200 } else { 48 };
        }
        assert_eq!(compute_visible_vbounds(&camo, w, h), (18, 90));

        // Empty / all-transparent / zero-dimension inputs fall back to full height.
        let empty = vec![0u8; w * h * 4];
        assert_eq!(compute_visible_vbounds(&empty, w, h), (0, h));
        assert_eq!(compute_visible_vbounds(&[], 0, h), (0, h));
    }

    #[test]
    fn p4_06_07_layered_present_gate_skips_unchanged_and_tracks_changes() {
        use super::{clamp_rect_bounds, LayeredPresentGate, RectI};
        use windows_sys::Win32::Foundation::POINT;
        let mut gate = LayeredPresentGate::default();
        let pt = POINT { x: 100, y: 200 };
        assert!(gate.should_present(1, 1, pt, 300, 300, 255));
        assert!(!gate.should_present(1, 1, pt, 300, 300, 255));
        // Surface content gen changed
        assert!(gate.should_present(1, 2, pt, 300, 300, 255));
        assert!(!gate.should_present(1, 2, pt, 300, 300, 255));
        // Position changed
        assert!(gate.should_present(1, 2, POINT { x: 101, y: 200 }, 300, 300, 255));
        // Alpha changed
        assert!(gate.should_present(1, 2, POINT { x: 101, y: 200 }, 300, 300, 180));
        // Dirty rect clipping
        assert_eq!(clamp_rect_bounds(RectI::new(-5, -5, 20, 20), 100, 100), Some((0, 0, 15, 15)));
        assert_eq!(clamp_rect_bounds(RectI::new(100, 0, 10, 10), 100, 100), None);
    }

    #[test]
    fn test_p2_present_rgba_rect_matches_scalar_swizzle() {
        use super::{DibSurface, RectI};
        let (w, h) = (128, 96);
        let mut rgba = vec![0u8; w * h * 4];
        for (i, b) in rgba.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(37) ^ (i >> 3)) & 0xFF) as u8;
        }
        let mut surf = DibSurface::new(w as i32, h as i32);
        assert!(surf.is_valid());
        surf.as_mut_slice().fill(0xAA);
        let rect = RectI::new(13, 17, 71, 49);
        assert!(surf.present_rgba_rect(&rgba, rect));
        let out = surf.as_mut_slice();
        for y in 0..h {
            for x in 0..w {
                let off = (y * w + x) * 4;
                let inside = (13..84).contains(&x) && (17..66).contains(&y);
                if inside {
                    assert_eq!(&out[off..off + 4], &[rgba[off + 2], rgba[off + 1], rgba[off], rgba[off + 3]]);
                } else {
                    assert_eq!(&out[off..off + 4], &[0xAA, 0xAA, 0xAA, 0xAA]);
                }
            }
        }
    }

    #[test]
    fn test_union_opt_rect_cases() {
        use super::{union_opt_rect, RectI};
        assert_eq!(union_opt_rect(None, None), None);
        assert_eq!(union_opt_rect(Some(RectI::new(0, 0, 0, 10)), None), None);
        assert_eq!(union_opt_rect(None, Some(RectI::new(5, 5, 10, -2))), None);
        let a = RectI::new(10, 20, 30, 40);
        let b = RectI::new(25, 5, 50, 100);
        assert_eq!(union_opt_rect(Some(a), None), Some(a));
        assert_eq!(union_opt_rect(None, Some(b)), Some(b));
        assert_eq!(union_opt_rect(Some(a), Some(b)), Some(RectI::new(10, 5, 65, 100)));
        assert_eq!(union_opt_rect(Some(a), Some(RectI::new(0, 0, 0, 0))), Some(a));
    }

    #[test]
    fn test_zero_rgba_rect_partial_and_clipped() {
        use super::{zero_rgba_rect, RectI};
        let (w, h) = (8usize, 6usize);
        let mut buf = vec![0x7Fu8; w * h * 4];
        zero_rgba_rect(&mut buf, w, h, RectI::new(2, 1, 3, 2));
        for y in 0..h {
            for x in 0..w {
                let off = (y * w + x) * 4;
                let inside = (2..5).contains(&x) && (1..3).contains(&y);
                let expect = if inside { [0, 0, 0, 0] } else { [0x7F; 4] };
                assert_eq!(&buf[off..off + 4], &expect);
            }
        }
        // Negative / out-of-bounds rects clamp safely and never panic.
        zero_rgba_rect(&mut buf, w, h, RectI::new(-10, -10, 5, 5));
        zero_rgba_rect(&mut buf, w, h, RectI::new(100, 100, 5, 5));
        // Full-width row fast path.
        zero_rgba_rect(&mut buf, w, h, RectI::new(0, 4, w as i32, 2));
        assert!(buf[4 * w * 4..].iter().all(|&b| b == 0));
    }

    #[test]
    fn test_compute_alpha_bbox_tight_and_empty() {
        use super::{compute_alpha_bbox, RectI};
        let (w, h) = (16usize, 12usize);
        let mut buf = vec![0u8; w * h * 4];
        assert_eq!(compute_alpha_bbox(&buf, w, h), None);
        assert_eq!(compute_alpha_bbox(&[], 0, 10), None);
        assert_eq!(compute_alpha_bbox(&buf[..4], w, h), None);
        // Set RGB non-zero with alpha 0 — must be ignored.
        buf[(2 * w + 3) * 4] = 255;
        assert_eq!(compute_alpha_bbox(&buf, w, h), None);
        // Set two pixels with non-zero alpha.
        buf[(3 * w + 4) * 4 + 3] = 1;
        buf[(9 * w + 11) * 4 + 3] = 255;
        assert_eq!(compute_alpha_bbox(&buf, w, h), Some(RectI::new(4, 3, 8, 7)));
    }

    #[test]
    fn test_blit_rgba_premul_clipped_parity_with_div255() {
        use super::{blit_rgba_premul_clipped, RectI};
        let (w, h) = (16usize, 16usize);
        let mut dst = vec![0u8; w * h * 4];
        let mut src = vec![0u8; w * h * 4];
        let mut expected = vec![0u8; w * h * 4];
        for i in 0..(w * h) {
            let off = i * 4;
            dst[off..off + 4].copy_from_slice(&[
                ((i * 17) & 0xFF) as u8,
                ((i * 31) & 0xFF) as u8,
                ((i * 53) & 0xFF) as u8,
                ((i * 29) & 0xFF) as u8,
            ]);
            src[off..off + 4].copy_from_slice(&[
                ((i * 41) & 0xFF) as u8,
                ((i * 19) & 0xFF) as u8,
                ((i * 73) & 0xFF) as u8,
                ((i * 37) & 0xFF) as u8,
            ]);
            expected[off..off + 4].copy_from_slice(&dst[off..off + 4]);
            let sa = src[off + 3];
            if sa == 255 || (sa > 0 && expected[off + 3] == 0) {
                expected[off..off + 4].copy_from_slice(&src[off..off + 4]);
            } else if sa > 0 {
                let inv = 255 - sa as u32;
                for c in 0..4 {
                    expected[off + c] =
                        (src[off + c] as u32 + (expected[off + c] as u32 * inv + 127) / 255).min(255) as u8;
                }
            }
        }
        let clip = RectI::new(0, 0, w as i32, h as i32);
        blit_rgba_premul_clipped(&mut dst, (w, h), &src, (w, h), (0, 0), clip);
        assert_eq!(dst, expected);
    }

    #[test]
    fn test_swizzle_rgba_slice_to_bgra_non_multiple_of_8() {
        use super::swizzle_rgba_slice_to_bgra;
        let pixels = 13usize;
        let mut src = vec![0u8; pixels * 4];
        for i in 0..pixels {
            let off = i * 4;
            src[off] = (i * 13 + 1) as u8;
            src[off + 1] = (i * 23 + 2) as u8;
            src[off + 2] = (i * 37 + 3) as u8;
            src[off + 3] = (i * 47 + 4) as u8;
        }
        let mut dst = vec![0u8; pixels * 4];
        swizzle_rgba_slice_to_bgra(&mut dst, &src);
        for i in 0..pixels {
            let off = i * 4;
            assert_eq!(&dst[off..off + 4], &[src[off + 2], src[off + 1], src[off], src[off + 3]]);
        }
    }

    #[test]
    fn test_compute_visible_vbounds_in_bbox_matches_full_scan() {
        use super::{compute_visible_vbounds, compute_visible_vbounds_in_bbox};
        let (w, h) = (32, 80);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 18..62 {
            rgba[(y * w + 14) * 4 + 3] = 220;
        }
        let full = compute_visible_vbounds(&rgba, w, h);
        assert_eq!(full, (18, 62));
        assert_eq!(compute_visible_vbounds_in_bbox(&rgba, w, h, Some((10, 15, 20, 68))), full);
        assert_eq!(compute_visible_vbounds_in_bbox(&rgba, w, h, None), full);
        assert_eq!(compute_visible_vbounds_in_bbox(&rgba, w, h, Some((0, 0, 5, 10))), (0, h));
    }
}