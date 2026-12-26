use super::*;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontRole {
    Display,
    Text,
    Mono,
}

pub(super) struct FontFaces {
    display: Vec<u16>,
    text: Vec<u16>,
    mono: Vec<u16>,
}

#[derive(Default)]
pub(super) struct FontProbe {
    has_var_display: bool,
    has_semibold: bool,
    has_var_text: bool,
    has_cascadia_mono: bool,
    has_consolas: bool,
}

pub(super) unsafe extern "system" fn enum_font_proc(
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

pub(super) fn resolved_font_faces() -> &'static FontFaces {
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
        let (display, text, mono) = pick_font_face_names(&probe);
        FontFaces {
            display: wide_null(display),
            text: wide_null(text),
            mono: wide_null(mono),
        }
    })
}

fn pick_font_face_names(probe: &FontProbe) -> (&'static str, &'static str, &'static str) {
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
    (display, text, mono)
}

fn role_font_spec(faces: &FontFaces, role: FontRole) -> (&[u16], u32) {
    match role {
        FontRole::Display => (&faces.display, (DEFAULT_PITCH | FF_SWISS) as u32),
        FontRole::Text => (&faces.text, (DEFAULT_PITCH | FF_SWISS) as u32),
        FontRole::Mono => (&faces.mono, (FIXED_PITCH | FF_MODERN) as u32),
    }
}

pub fn make_role_font(role: FontRole, px: i32, bold: bool) -> HFONT {
    let (face, pitch_and_family) = role_font_spec(resolved_font_faces(), role);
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

/// Reusable white-on-black GDI text mask for crisp Unicode/Vietnamese anti-aliased rendering.
pub struct GdiTextMask {
    hdc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
    dwrite: Option<super::dwrite_text::DWriteTextRenderer>,
    dwrite_init_attempted: bool,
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
                dwrite: None,
                dwrite_init_attempted: false,
            }
        }
    }

    /// Clears the DirectWrite glyph/layout LRU cache to 0 entries and 0 bytes.
    pub fn clear_cache(&mut self) {
        if let Some(dw) = self.dwrite.as_mut() {
            dw.clear_cache();
        }
    }

    #[cfg(test)]
    pub fn cache_len(&self) -> usize {
        self.dwrite.as_ref().map_or(0, |dw| dw.cache_len())
    }

    #[cfg(test)]
    pub fn cache_bytes(&self) -> usize {
        self.dwrite.as_ref().map_or(0, |dw| dw.cache_bytes())
    }

    fn ensure_dwrite(&mut self) -> Option<&mut super::dwrite_text::DWriteTextRenderer> {
        if !self.dwrite_init_attempted {
            self.dwrite_init_attempted = true;
            self.dwrite = super::dwrite_text::DWriteTextRenderer::try_new();
        }
        self.dwrite.as_mut()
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
        if text.is_empty() || rgba.len() < csize.0 * csize.1 * 4 || clip.w <= 0 || clip.h <= 0 {
            return;
        }
        let (cw, ch) = csize;
        let x_min = clip.x.max(0);
        let x_max = (clip.x + clip.w).min(cw as i32);
        let y_min = clip.y.max(0);
        let y_max = (clip.y + clip.h).min(ch as i32);
        if x_min >= x_max || y_min >= y_max {
            return;
        }
        if let Some(dw) = self.ensure_dwrite() {
            if let Some(mask) = dw.rasterize_cached(font, text) {
                blend_alpha_mask_clipped(rgba, csize, mask, pos, color, (x_min, y_min, x_max, y_max));
                return;
            }
        }
        let wide = to_wide(text);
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

pub(super) fn blend_text_mask_row(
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


fn blend_alpha_mask_clipped(
    rgba: &mut [u8],
    csize: (usize, usize),
    mask: &super::dwrite_text::CachedGlyphMask,
    pos: (i32, i32),
    color: [u8; 4],
    bounds: (i32, i32, i32, i32),
) {
    let (cw, _) = csize;
    let (x_min, y_min, x_max, y_max) = bounds;
    let base_x = pos.0 + mask.offset_x;
    let base_y = pos.1 + mask.offset_y;
    let row_start = (y_min - base_y).max(0) as usize;
    let row_end = (y_max - base_y).clamp(0, mask.h as i32) as usize;
    let col_start = (x_min - base_x).max(0) as usize;
    let col_end = (x_max - base_x).clamp(0, mask.w as i32) as usize;
    if row_start >= row_end || col_start >= col_end {
        return;
    }
    let cr = color[0] as f32 / 255.0;
    let cg = color[1] as f32 / 255.0;
    let cb = color[2] as f32 / 255.0;
    let ca = color[3] as f32 / 255.0;
    for row in row_start..row_end {
        let py = (base_y + row as i32) as usize;
        let srow = &mask.alpha[row * mask.w..(row + 1) * mask.w];
        let drow = &mut rgba[py * cw * 4..(py + 1) * cw * 4];
        for (col, &cov) in srow.iter().enumerate().take(col_end).skip(col_start) {
            if cov == 0 {
                continue;
            }
            let sa = (cov as f32 / 255.0) * ca;
            let inv = 1.0 - sa;
            let di = (base_x + col as i32) as usize * 4;
            let da = drow[di + 3] as f32 / 255.0;
            let oa = (sa + da * inv).clamp(0.0, 1.0);
            drow[di] = ((cr * sa + (drow[di] as f32 / 255.0) * inv).clamp(0.0, oa) * 255.0 + 0.5) as u8;
            drow[di + 1] = ((cg * sa + (drow[di + 1] as f32 / 255.0) * inv).clamp(0.0, oa) * 255.0 + 0.5) as u8;
            drow[di + 2] = ((cb * sa + (drow[di + 2] as f32 / 255.0) * inv).clamp(0.0, oa) * 255.0 + 0.5) as u8;
            drow[di + 3] = (oa * 255.0 + 0.5) as u8;
        }
    }
}

pub fn window_dpi_scale(hwnd: HWND) -> DpiScale {
    if hwnd.is_null() {
        return DpiScale::DEFAULT;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    DpiScale::from_dpi(dpi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::gfx::dwrite_text::{MAX_CACHE_BYTES, MAX_CACHE_ENTRIES};

    #[test]
    fn test_dwrite_lru_cache_caps_and_clear_cache_resets_to_zero() {
        let mut mask = GdiTextMask::new(320, 64);
        let font = make_role_font(FontRole::Text, 16, false);
        assert!(!font.is_null());
        let mut rgba = vec![0u8; 320 * 64 * 4];

        for i in 0..270 {
            let sample = match i % 3 {
                0 => format!("Tiếng Việt Ấ Ệ Ữ #{i}"),
                1 => format!("宠物工坊 25分 #{i}"),
                _ => format!("Pet Studio 150% #{i}"),
            };
            mask.draw_text(&mut rgba, (320, 64), font, &sample, (4, 8), [241, 245, 249, 255]);
        }
        assert!(rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0), "DirectWrite/GDI should paint non-zero alpha");
        assert!(mask.cache_len() <= MAX_CACHE_ENTRIES);
        assert!(mask.cache_bytes() <= MAX_CACHE_BYTES);

        mask.clear_cache();
        assert_eq!(mask.cache_len(), 0);
        assert_eq!(mask.cache_bytes(), 0);
        unsafe { DeleteObject(font as _) };
    }
}
