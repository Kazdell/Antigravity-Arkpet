use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::OnceLock;

use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LinearGradient, Paint, Path, PathBuilder, PixmapMut,
    Point, RadialGradient, SpreadMode, Stroke, Transform,
};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    EnumFontFamiliesExW, GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, TextOutW, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, FF_MODERN, FF_SWISS, FIXED_PITCH, FW_BOLD, FW_NORMAL, HBITMAP, HDC, HFONT,
    HGDIOBJ, LOGFONTW, OUT_TT_PRECIS, TEXTMETRICW, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::ui::theme::{DpiScale, FOCUS_RING};

#[link(name = "user32")]
unsafe extern "system" {
    #[allow(dead_code)]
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
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.hdc.is_null() && !self.bits.is_null() && self.w > 0 && self.h > 0
    }

    pub fn new(w: i32, h: i32) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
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
            }
        }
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
            let px = u32::from_ne_bytes(*src);
            #[cfg(target_endian = "little")]
            let swizzled =
                (px & 0xFF00_FF00) | ((px & 0x00FF_0000) >> 16) | ((px & 0x0000_00FF) << 16);
            #[cfg(target_endian = "big")]
            let swizzled =
                (px & 0x00FF_00FF) | ((px & 0xFF00_0000) >> 16) | ((px & 0x0000_FF00) << 16);
            *dst = swizzled.to_ne_bytes();
        }
    }

    pub fn present_rgba_rect(&mut self, rgba: &[u8], rect: RectI) {
        if !self.is_valid() {
            return;
        }
        let cw = self.w.max(0);
        let ch = self.h.max(0);
        if cw == 0 || ch == 0 {
            return;
        }
        let x0 = rect.x.clamp(0, cw) as usize;
        let x1 = (rect.x + rect.w).clamp(0, cw) as usize;
        let y0 = rect.y.clamp(0, ch) as usize;
        let y1 = (rect.y + rect.h).clamp(0, ch) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = cw as usize * 4;
        let bgra = self.as_mut_slice();
        if bgra.len() < (cw as usize) * (ch as usize) * 4 || rgba.len() < bgra.len() {
            return;
        }
        for y in y0..y1 {
            let row_off = y * stride;
            for x in x0..x1 {
                let s = row_off + x * 4;
                bgra[s] = rgba[s + 2];
                bgra[s + 1] = rgba[s + 1];
                bgra[s + 2] = rgba[s];
                bgra[s + 3] = rgba[s + 3];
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

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontRole {
    Display,
    Text,
    Mono,
}

struct FontFaces {
    display: Vec<u16>,
    text: Vec<u16>,
    mono: Vec<u16>,
}

#[derive(Default)]
struct FontProbe {
    has_var_display: bool,
    has_semibold: bool,
    has_var_text: bool,
    has_cascadia_mono: bool,
    has_consolas: bool,
}

unsafe extern "system" fn enum_font_proc(
    lpelfe: *const LOGFONTW,
    _lpntme: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    if lpelfe.is_null() || lparam == 0 {
        return 1;
    }
    let lf = &*lpelfe;
    let probe = &mut *(lparam as *mut FontProbe);
    let len = lf
        .lfFaceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(lf.lfFaceName.len());
    let name = String::from_utf16_lossy(&lf.lfFaceName[..len]);
    if name.eq_ignore_ascii_case("Segoe UI Variable Display") {
        probe.has_var_display = true;
    } else if name.eq_ignore_ascii_case("Segoe UI Semibold") {
        probe.has_semibold = true;
    } else if name.eq_ignore_ascii_case("Segoe UI Variable Text") {
        probe.has_var_text = true;
    } else if name.eq_ignore_ascii_case("Cascadia Mono") {
        probe.has_cascadia_mono = true;
    } else if name.eq_ignore_ascii_case("Consolas") {
        probe.has_consolas = true;
    }
    1
}

fn resolved_font_faces() -> &'static FontFaces {
    static FACES: OnceLock<FontFaces> = OnceLock::new();
    FACES.get_or_init(|| {
        let mut probe = FontProbe::default();
        unsafe {
            let hdc = GetDC(std::ptr::null_mut());
            if !hdc.is_null() {
                let mut lf: LOGFONTW = std::mem::zeroed();
                lf.lfCharSet = DEFAULT_CHARSET;
                EnumFontFamiliesExW(
                    hdc,
                    &lf,
                    Some(enum_font_proc),
                    &mut probe as *mut FontProbe as LPARAM,
                    0,
                );
                ReleaseDC(std::ptr::null_mut(), hdc);
            }
        }
        let display = if probe.has_var_display {
            "Segoe UI Variable Display"
        } else if probe.has_semibold {
            "Segoe UI Semibold"
        } else {
            "Segoe UI"
        };
        let text = if probe.has_var_text {
            "Segoe UI Variable Text"
        } else {
            "Segoe UI"
        };
        let mono = if probe.has_cascadia_mono {
            "Cascadia Mono"
        } else if probe.has_consolas {
            "Consolas"
        } else {
            "Courier New"
        };
        FontFaces {
            display: wide_null(display),
            text: wide_null(text),
            mono: wide_null(mono),
        }
    })
}

pub fn make_role_font(role: FontRole, px: i32, bold: bool) -> HFONT {
    let faces = resolved_font_faces();
    let (face, pitch_and_family) = match role {
        FontRole::Display => (&faces.display, (DEFAULT_PITCH | FF_SWISS) as u32),
        FontRole::Text => (&faces.text, (DEFAULT_PITCH | FF_SWISS) as u32),
        FontRole::Mono => (&faces.mono, (FIXED_PITCH | FF_MODERN) as u32),
    };
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            pitch_and_family,
            face.as_ptr(),
        )
    }
}

pub fn make_font(px: i32, bold: bool) -> HFONT {
    make_role_font(FontRole::Text, px, bold)
}

#[allow(dead_code)]
pub fn window_dpi_scale(hwnd: HWND) -> DpiScale {
    if hwnd.is_null() {
        return DpiScale::DEFAULT;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    DpiScale::from_dpi(dpi)
}

/// Reusable white-on-black GDI text mask for crisp Unicode/Vietnamese anti-aliased rendering.
pub struct GdiTextMask {
    hdc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl GdiTextMask {
    pub fn new(w: i32, h: i32) -> Self {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = -h;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old_bmp = SelectObject(hdc, hbmp as _);
            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, 0x00FF_FFFF);
            Self {
                hdc,
                hbmp,
                old_bmp,
                bits: bits as *mut u8,
                w,
                h,
            }
        }
    }

    fn clear(&mut self, rw: i32, rh: i32) {
        if self.bits.is_null() {
            return;
        }
        let rows = rh.clamp(0, self.h) as usize;
        let cols = rw.clamp(0, self.w) as usize;
        let slice = unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) };
        for y in 0..rows {
            let start = y * (self.w as usize) * 4;
            slice[start..start + cols * 4].fill(0);
        }
    }

    pub fn measure_wide(&self, font: HFONT, wide: &[u16]) -> (i32, i32) {
        if wide.is_empty() {
            return (0, 0);
        }
        unsafe {
            let prev = SelectObject(self.hdc, font as _);
            let mut sz = SIZE { cx: 0, cy: 0 };
            GetTextExtentPoint32W(self.hdc, wide.as_ptr(), wide.len() as i32, &mut sz);
            SelectObject(self.hdc, prev);
            (sz.cx, sz.cy)
        }
    }

    pub fn measure(&self, font: HFONT, text: &str) -> (i32, i32) {
        self.measure_wide(font, &to_wide(text))
    }

    pub fn truncate(&self, font: HFONT, text: &str, max_w: i32) -> String {
        let wfull = to_wide(text);
        if self.measure_wide(font, &wfull).0 <= max_w {
            return text.to_string();
        }
        let ell_w = self.measure_wide(font, &to_wide("...")).0;
        let mut out = String::new();
        for ch in text.chars() {
            out.push(ch);
            if self.measure_wide(font, &to_wide(&out)).0 + ell_w > max_w {
                out.pop();
                break;
            }
        }
        out.push_str("...");
        out
    }

    pub fn draw_text(
        &mut self,
        rgba: &mut [u8],
        csize: (usize, usize),
        font: HFONT,
        text: &str,
        pos: (i32, i32),
        color: [u8; 4],
    ) {
        let clip = RectI::new(0, 0, csize.0 as i32, csize.1 as i32);
        self.draw_text_clipped(rgba, csize, (font, color), text, pos, clip);
    }

    pub fn draw_text_clipped(
        &mut self,
        rgba: &mut [u8],
        csize: (usize, usize),
        style: (HFONT, [u8; 4]),
        text: &str,
        pos: (i32, i32),
        clip: RectI,
    ) {
        let (font, color) = style;
        let wide = to_wide(text);
        if wide.is_empty() || rgba.len() < csize.0 * csize.1 * 4 || clip.w <= 0 || clip.h <= 0 {
            return;
        }
        let (tw, th) = self.measure_wide(font, &wide);
        let rw = (tw + 4).clamp(1, self.w);
        let rh = (th + 4).clamp(1, self.h);
        self.clear(rw, rh);
        unsafe {
            let prev = SelectObject(self.hdc, font as _);
            TextOutW(self.hdc, 1, 1, wide.as_ptr(), wide.len() as i32);
            SelectObject(self.hdc, prev);
        }

        let (cw, ch) = csize;
        let x_min = clip.x.max(0);
        let x_max = (clip.x + clip.w).min(cw as i32);
        let y_min = clip.y.max(0);
        let y_max = (clip.y + clip.h).min(ch as i32);
        if x_min >= x_max || y_min >= y_max {
            return;
        }

        if self.bits.is_null() {
            return;
        }
        let sw = self.w as usize;
        let src_slice = unsafe { std::slice::from_raw_parts(self.bits, (self.w * self.h * 4) as usize) };
        let (dst_x, dst_y) = pos;
        let row_start = (y_min - dst_y + 1).max(0) as usize;
        let row_end = (y_max - dst_y + 1).clamp(0, rh) as usize;
        let col_start = (x_min - dst_x + 1).max(0) as usize;
        let col_end = (x_max - dst_x + 1).clamp(0, rw) as usize;
        if row_start >= row_end || col_start >= col_end {
            return;
        }
        let cf = [
            color[0] as f32 / 255.0,
            color[1] as f32 / 255.0,
            color[2] as f32 / 255.0,
            color[3] as f32 / 255.0,
        ];

        for row in row_start..row_end {
            let py = (dst_y + row as i32 - 1) as usize;
            let srow = &src_slice[row * sw * 4..row * sw * 4 + (rw as usize) * 4];
            let drow = &mut rgba[py * cw * 4..(py + 1) * cw * 4];
            blend_text_mask_row(drow, srow, col_start..col_end, dst_x, cf);
        }
    }
}

fn blend_text_mask_row(
    drow: &mut [u8],
    srow: &[u8],
    cols: std::ops::Range<usize>,
    dst_x: i32,
    cf: [f32; 4],
) {
    let [cr, cg, cb, ca] = cf;
    for col in cols {
        let si = col * 4;
        // Subpixel luminance blend for crisp ClearType hinting
        let cov = ((srow[si + 2] as u32 * 77 + srow[si + 1] as u32 * 150 + srow[si] as u32 * 29) >> 8) as u8;
        if cov == 0 {
            continue;
        }
        let sa = (cov as f32 / 255.0) * ca;
        let inv = 1.0 - sa;
        let di = (dst_x + col as i32 - 1) as usize * 4;
        let da = drow[di + 3] as f32 / 255.0;
        let oa = (sa + da * inv).clamp(0.0, 1.0);
        drow[di] = ((cr * sa + (drow[di] as f32 / 255.0) * inv).clamp(0.0, oa) * 255.0 + 0.5) as u8;
        drow[di + 1] = ((cg * sa + (drow[di + 1] as f32 / 255.0) * inv).clamp(0.0, oa) * 255.0 + 0.5) as u8;
        drow[di + 2] = ((cb * sa + (drow[di + 2] as f32 / 255.0) * inv).clamp(0.0, oa) * 255.0 + 0.5) as u8;
        drow[di + 3] = (oa * 255.0 + 0.5) as u8;
    }
}

impl Drop for GdiTextMask {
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

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if r <= 0.1 {
        let mut pb = PathBuilder::new();
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + h);
        pb.line_to(x, y + h);
        pb.close();
        return pb.finish();
    }
    let r = r.min(w * 0.5).min(h * 0.5);
    let k = r * KAPPA;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    let kx = rx * KAPPA;
    let ky = ry * KAPPA;
    let mut pb = PathBuilder::new();
    pb.move_to(cx, cy - ry);
    pb.cubic_to(cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
    pb.cubic_to(cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
    pb.cubic_to(cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
    pb.cubic_to(cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
    pb.close();
    pb.finish()
}

pub fn circle(cx: f32, cy: f32, r: f32) -> Option<Path> {
    ellipse(cx, cy, r, r)
}

pub fn arc(cx: f32, cy: f32, r: f32, start_deg: f32, sweep_deg: f32) -> Option<Path> {
    let steps = ((sweep_deg.abs() / 6.0).ceil() as usize).max(4);
    let mut pb = PathBuilder::new();
    for i in 0..=steps {
        let ang = (start_deg + sweep_deg * (i as f32 / steps as f32)).to_radians();
        let px = cx + r * ang.cos();
        let py = cy + r * ang.sin();
        if i == 0 {
            pb.move_to(px, py);
        } else {
            pb.line_to(px, py);
        }
    }
    pb.finish()
}

pub fn fill_rr(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, col: [u8; 4]) {
    if let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn stroke_rr(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, width: f32, col: [u8; 4]) {
    if let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        let st = Stroke { width, ..Default::default() };
        pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
    }
}

#[allow(dead_code)]
pub fn stroke_focus_ring(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), radius: f32, scale: DpiScale) {
    stroke_rr(pm, rect, radius, scale.dpf(1.5), FOCUS_RING);
}

pub fn fill_rr_border(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, bg: [u8; 4], brd: [u8; 4]) {
    fill_rr(pm, rect, r, bg);
    stroke_rr(pm, rect, r, 1.0, brd);
}

/// Vertical linear-gradient rounded rect (used for primary CTA top-light elevation).
pub fn fill_rr_vgrad(
    pm: &mut PixmapMut,
    rect: (f32, f32, f32, f32),
    r: f32,
    top_col: [u8; 4],
    bot_col: [u8; 4],
) {
    let Some(p) = rrect(rect.0, rect.1, rect.2, rect.3, r) else {
        return;
    };
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(top_col[0], top_col[1], top_col[2], top_col[3])),
        GradientStop::new(1.0, Color::from_rgba8(bot_col[0], bot_col[1], bot_col[2], bot_col[3])),
    ];
    let Some(shader) = LinearGradient::new(
        Point::from_xy(rect.0, rect.1),
        Point::from_xy(rect.0, rect.1 + rect.3),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        fill_rr(pm, rect, r, top_col);
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Default::default()
    };
    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Soft ambient radial glow (5-stop curve to prevent dark-mode banding).
pub fn fill_ambient_glow(
    pm: &mut PixmapMut,
    center: (f32, f32),
    radius: f32,
    clip_rect: (f32, f32, f32, f32),
    clip_r: f32,
    col: [u8; 3],
    peak_alpha: u8,
) {
    let (cx, cy) = center;
    let Some(path) = rrect(clip_rect.0, clip_rect.1, clip_rect.2, clip_rect.3, clip_r) else {
        return;
    };
    let a = peak_alpha as f32;
    let stops = vec![
        GradientStop::new(0.0, Color::from_rgba8(col[0], col[1], col[2], peak_alpha)),
        GradientStop::new(0.30, Color::from_rgba8(col[0], col[1], col[2], (a * 0.65) as u8)),
        GradientStop::new(0.60, Color::from_rgba8(col[0], col[1], col[2], (a * 0.28) as u8)),
        GradientStop::new(0.85, Color::from_rgba8(col[0], col[1], col[2], (a * 0.08) as u8)),
        GradientStop::new(1.0, Color::from_rgba8(col[0], col[1], col[2], 0)),
    ];
    let Some(shader) = RadialGradient::new(
        Point::from_xy(cx, cy),
        Point::from_xy(cx, cy),
        radius.max(1.0),
        stops,
        SpreadMode::Pad,
        Transform::identity(),
    ) else {
        return;
    };
    let paint = Paint {
        shader,
        anti_alias: true,
        ..Default::default()
    };
    pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

/// Subtle 1px top specular highlight along the top edge of an elevated card or button.
pub fn stroke_top_rim(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, col: [u8; 4]) {
    let pad = r.min(rect.2 * 0.45).max(2.0);
    draw_line(
        pm,
        (rect.0 + pad, rect.1 + 0.75),
        (rect.0 + rect.2 - pad, rect.1 + 0.75),
        1.0,
        col,
    );
}

/// Layered soft dark shadow under floating cards / toast banners.
pub fn fill_rr_shadow(pm: &mut PixmapMut, rect: (f32, f32, f32, f32), r: f32, alpha: u8) {
    for (spread, dy, frac) in [(6.0f32, 4.0f32, 0.32f32), (3.0, 2.0, 0.55)] {
        let a = ((alpha as f32) * frac).round() as u8;
        fill_rr(
            pm,
            (rect.0 - spread * 0.5, rect.1 + dy, rect.2 + spread, rect.3 + spread * 0.5),
            r + spread * 0.4,
            [0, 0, 0, a],
        );
    }
}

pub fn fill_circle(pm: &mut PixmapMut, cx: f32, cy: f32, r: f32, col: [u8; 4]) {
    if let Some(p) = circle(cx, cy, r) {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            anti_alias: true,
            ..Default::default()
        };
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn draw_line(pm: &mut PixmapMut, p1: (f32, f32), p2: (f32, f32), width: f32, col: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(p1.0, p1.1);
    pb.line_to(p2.0, p2.1);
    if let Some(l) = pb.finish() {
        let paint = Paint {
            shader: tiny_skia::Shader::SolidColor(Color::from_rgba8(col[0], col[1], col[2], col[3])),
            ..Default::default()
        };
        let st = Stroke {
            width,
            line_cap: LineCap::Round,
            ..Default::default()
        };
        pm.stroke_path(&l, &paint, &st, Transform::identity(), None);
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

pub fn compute_visible_vbounds(rgba: &[u8], w: usize, h: usize) -> (usize, usize) {
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return (0, h);
    }
    let stride = w * 4;
    let find_bounds = |thresh: u8| -> Option<(usize, usize)> {
        let row_hit = |y: usize| -> bool {
            let row = &rgba[y * stride..(y + 1) * stride];
            row.as_chunks::<4>().0.iter().any(|px| px[3] >= thresh)
        };
        let top = (0..h).position(row_hit)?;
        let bot = (top..h).rposition(row_hit).map_or(top + 1, |y| top + y + 1);
        Some((top, bot))
    };
    if let Some((top, bot)) = find_bounds(96) {
        // Guard against semi-transparent models (e.g., Ethan camo) where only a tiny badge exceeds alpha=96.
        if bot - top >= h / 4 {
            return (top, bot);
        }
    }
    find_bounds(24).unwrap_or((0, h))
}

pub fn present_layered_surface(hwnd: HWND, surface: &DibSurface, pt_dst: POINT) {
    let sz = SIZE {
        cx: surface.w,
        cy: surface.h,
    };
    let pt_src = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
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
    if src.len() < sw * sh * 4 || canvas.len() < cw * ch * 4 || clip.w <= 0 || clip.h <= 0 {
        return;
    }
    let cx0 = clip.x.max(0);
    let cy0 = clip.y.max(0);
    let cx1 = (clip.x + clip.w).min(cw as i32);
    let cy1 = (clip.y + clip.h).min(ch as i32);
    if cx0 >= cx1 || cy0 >= cy1 {
        return;
    }
    let y_start = (cy0 as i64 - dst.1 as i64).clamp(0, sh as i64) as usize;
    let y_end = (cy1 as i64 - dst.1 as i64).clamp(0, sh as i64) as usize;
    let x_start = (cx0 as i64 - dst.0 as i64).clamp(0, sw as i64) as usize;
    let x_end = (cx1 as i64 - dst.0 as i64).clamp(0, sw as i64) as usize;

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

#[cfg(test)]
mod tests {
    use super::{compute_visible_vbounds, stroke_focus_ring, window_dpi_scale};
    use crate::ui::theme::DpiScale;
    use tiny_skia::Pixmap;

    #[test]
    fn test_window_dpi_scale_null_and_focus_ring() {
        assert_eq!(window_dpi_scale(std::ptr::null_mut()), DpiScale::DEFAULT);
        let mut pm = Pixmap::new(32, 32).unwrap();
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
    }
}
