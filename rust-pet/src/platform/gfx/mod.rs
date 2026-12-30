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

    fn is_valid(&self) -> bool {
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
        for (dst, src) in bgra.as_chunks_mut::<4>().0.iter_mut().zip(rgba.as_chunks::<4>().0.iter()) {
            *dst = swizzle_rgba_to_bgra(*src);
        }
        self.surface_gen = self.surface_gen.wrapping_add(1);
    }

    pub fn present_rgba_rect(&mut self, rgba: &[u8], rect: RectI) -> bool {
        if !self.is_valid() {
            return false;
        }
        let Some((x0, y0, x1, y1)) = clamp_rect_bounds(rect, self.w, self.h) else {
            return false;
        };
        let stride = self.w.max(0) as usize * 4;
        let expected_len = stride * (self.h.max(0) as usize);
        let bgra = self.as_mut_slice();
        if bgra.len() < expected_len || rgba.len() < bgra.len() {
            return false;
        }
        for y in y0..y1 {
            let row_off = y * stride;
            for x in x0..x1 {
                let s = row_off + x * 4;
                let px = swizzle_rgba_to_bgra([rgba[s], rgba[s + 1], rgba[s + 2], rgba[s + 3]]);
                bgra[s..s + 4].copy_from_slice(&px);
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
        dst_px[i] = (src_px[i] as u32 + (dst_px[i] as u32 * inv + 127) / 255).min(255) as u8;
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
    [src[2], src[1], src[0], src[3]]
}

fn clamp_rect_bounds(rect: RectI, w: i32, h: i32) -> Option<(usize, usize, usize, usize)> {
    let (cw, ch) = (w.max(0), h.max(0));
    if cw == 0 || ch == 0 {
        return None;
    }
    let x0 = rect.x.clamp(0, cw) as usize;
    let x1 = (rect.x + rect.w).clamp(0, cw) as usize;
    let y0 = rect.y.clamp(0, ch) as usize;
    let y1 = (rect.y + rect.h).clamp(0, ch) as usize;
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
}