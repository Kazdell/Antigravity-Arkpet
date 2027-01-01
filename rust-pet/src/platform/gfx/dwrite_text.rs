//! DirectWrite text renderer (`#[implement(IDWriteTextRenderer)]`) with ClearType 3x1 -> 8-bit grayscale
//! luminance blending, overhang-aware raster bounds, and bounded LRU cache.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};

use windows::core::{implement, Result as WinResult, PCWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWritePixelSnapping_Impl, IDWriteTextFormat,
    IDWriteTextLayout, IDWriteTextRenderer, IDWriteTextRenderer_Impl, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_GLYPH_RUN, DWRITE_GLYPH_RUN_DESCRIPTION,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_MATRIX, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_STRIKETHROUGH, DWRITE_TEXT_METRICS, DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_UNDERLINE,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows_sys::Win32::Graphics::Gdi::{GetObjectW, HFONT, LOGFONTW};

use super::{to_wide, wide_null};

pub const MAX_CACHE_ENTRIES: usize = 768;
pub const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct CachedGlyphMask {
    pub w: usize,
    pub h: usize,
    pub offset_x: i32,
    pub offset_y: i32,
    pub alpha: Vec<u8>,
}

struct FontSpec {
    format: IDWriteTextFormat,
}

struct RasterBuffer {
    w: usize,
    h: usize,
    origin_x: i32,
    origin_y: i32,
    alpha: Vec<u8>,
}

#[implement(IDWriteTextRenderer)]
struct GlyphCollector {
    factory: IDWriteFactory,
    buf: RefCell<RasterBuffer>,
}

impl IDWritePixelSnapping_Impl for GlyphCollector_Impl {
    fn IsPixelSnappingDisabled(&self, _clientdrawingcontext: *const core::ffi::c_void) -> WinResult<BOOL> {
        Ok(BOOL(0))
    }

    fn GetCurrentTransform(
        &self,
        _clientdrawingcontext: *const core::ffi::c_void,
        transform: *mut DWRITE_MATRIX,
    ) -> WinResult<()> {
        if !transform.is_null() {
            unsafe {
                *transform = DWRITE_MATRIX {
                    m11: 1.0,
                    m12: 0.0,
                    m21: 0.0,
                    m22: 1.0,
                    dx: 0.0,
                    dy: 0.0,
                };
            }
        }
        Ok(())
    }

    fn GetPixelsPerDip(&self, _clientdrawingcontext: *const core::ffi::c_void) -> WinResult<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for GlyphCollector_Impl {
    fn DrawGlyphRun(
        &self,
        _clientdrawingcontext: *const core::ffi::c_void,
        baselineoriginx: f32,
        baselineoriginy: f32,
        _measuringmode: windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE,
        glyphrun: *const DWRITE_GLYPH_RUN,
        _glyphrundescription: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _clientdrawingeffect: Option<&windows::core::IUnknown>,
    ) -> WinResult<()> {
        if glyphrun.is_null() {
            return Ok(());
        }
        let analysis = unsafe {
            self.factory.CreateGlyphRunAnalysis(
                glyphrun,
                1.0,
                None,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                baselineoriginx,
                baselineoriginy,
            )?
        };
        let bounds = unsafe { analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)? };
        let bw = (bounds.right - bounds.left).max(0) as usize;
        let bh = (bounds.bottom - bounds.top).max(0) as usize;
        if bw == 0 || bh == 0 {
            return Ok(());
        }
        let mut rgb = vec![0u8; bw * bh * 3];
        unsafe {
            analysis.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &bounds, &mut rgb)?;
        }
        let mut dst = self.buf.borrow_mut();
        for row in 0..bh {
            let dy = bounds.top + row as i32 - dst.origin_y;
            if dy < 0 || (dy as usize) >= dst.h {
                continue;
            }
            let dyu = dy as usize;
            for col in 0..bw {
                let dx = bounds.left + col as i32 - dst.origin_x;
                if dx < 0 || (dx as usize) >= dst.w {
                    continue;
                }
                let si = (row * bw + col) * 3;
                let cov = ((rgb[si] as u32 * 77 + rgb[si + 1] as u32 * 150 + rgb[si + 2] as u32 * 29)
                    >> 8) as u8;
                if cov > 0 {
                    let di = dyu * dst.w + dx as usize;
                    dst.alpha[di] = dst.alpha[di].max(cov);
                }
            }
        }
        Ok(())
    }

    fn DrawUnderline(
        &self,
        _clientdrawingcontext: *const core::ffi::c_void,
        _baselineoriginx: f32,
        _baselineoriginy: f32,
        _underline: *const DWRITE_UNDERLINE,
        _clientdrawingeffect: Option<&windows::core::IUnknown>,
    ) -> WinResult<()> {
        Ok(())
    }

    fn DrawStrikethrough(
        &self,
        _clientdrawingcontext: *const core::ffi::c_void,
        _baselineoriginx: f32,
        _baselineoriginy: f32,
        _strikethrough: *const DWRITE_STRIKETHROUGH,
        _clientdrawingeffect: Option<&windows::core::IUnknown>,
    ) -> WinResult<()> {
        Ok(())
    }

    fn DrawInlineObject(
        &self,
        _clientdrawingcontext: *const core::ffi::c_void,
        _originx: f32,
        _originy: f32,
        _inlineobject: Option<&windows::Win32::Graphics::DirectWrite::IDWriteInlineObject>,
        _issideways: BOOL,
        _isrighttoleft: BOOL,
        _clientdrawingeffect: Option<&windows::core::IUnknown>,
    ) -> WinResult<()> {
        Ok(())
    }
}

pub struct DWriteTextRenderer {
    factory: IDWriteFactory,
    fonts: HashMap<usize, FontSpec>,
    cache: HashMap<u64, CachedGlyphMask>,
    lru: VecDeque<u64>,
    cache_bytes: usize,
}

impl DWriteTextRenderer {
    /// Creates a shared DirectWrite factory (does not require `CoInitializeEx`, safe with WASAPI MTA).
    pub fn try_new() -> Option<Self> {
        let factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()? };
        Some(Self {
            factory,
            fonts: HashMap::new(),
            cache: HashMap::new(),
            lru: VecDeque::new(),
            cache_bytes: 0,
        })
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.lru.clear();
        self.fonts.clear();
        self.cache_bytes = 0;
    }

    #[cfg(test)]
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    #[cfg(test)]
    pub fn cache_bytes(&self) -> usize {
        self.cache_bytes
    }

    fn format_for_hfont(&mut self, font: HFONT) -> Option<IDWriteTextFormat> {
        if font.is_null() {
            return None;
        }
        let key = font as usize;
        if let Some(spec) = self.fonts.get(&key) {
            return Some(spec.format.clone());
        }
        let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
        let got = unsafe {
            GetObjectW(
                font as _,
                std::mem::size_of::<LOGFONTW>() as i32,
                &mut lf as *mut LOGFONTW as *mut _,
            )
        };
        if got == 0 {
            return None;
        }
        let name_len = lf
            .lfFaceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(lf.lfFaceName.len());
        let family_str = String::from_utf16_lossy(&lf.lfFaceName[..name_len]);
        let family_w = wide_null(if family_str.is_empty() {
            "Segoe UI"
        } else {
            &family_str
        });
        let locale_w = wide_null("");
        let size_px = (lf.lfHeight.unsigned_abs().max(1) as f32).max(6.0);
        let weight = DWRITE_FONT_WEIGHT(if lf.lfWeight > 0 { lf.lfWeight } else { 400 });
        let style = if lf.lfItalic != 0 {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        let format = unsafe {
            self.factory
                .CreateTextFormat(
                    PCWSTR(family_w.as_ptr()),
                    None,
                    weight,
                    style,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size_px,
                    PCWSTR(locale_w.as_ptr()),
                )
                .ok()?
        };
        let _ = unsafe { format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP) };
        self.fonts.insert(key, FontSpec { format: format.clone() });
        Some(format)
    }

    fn cache_key(font: HFONT, text: &str) -> u64 {
        let mut h = DefaultHasher::new();
        (font as usize).hash(&mut h);
        text.len().hash(&mut h);
        text.hash(&mut h);
        h.finish()
    }

    fn evict_if_needed(&mut self) {
        while self.cache.len() > MAX_CACHE_ENTRIES || self.cache_bytes > MAX_CACHE_BYTES {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.cache.remove(&oldest) {
                self.cache_bytes = self.cache_bytes.saturating_sub(removed.alpha.len());
            }
        }
    }

    pub fn rasterize_cached(&mut self, font: HFONT, text: &str) -> Option<&CachedGlyphMask> {
        if text.is_empty() {
            return None;
        }
        let key = Self::cache_key(font, text);
        if self.cache.contains_key(&key) {
            if let Some(pos) = self.lru.iter().position(|&k| k == key) {
                self.lru.remove(pos);
            }
            self.lru.push_back(key);
            return self.cache.get(&key);
        }
        let format = self.format_for_hfont(font)?;
        let wide = to_wide(text);
        let layout: IDWriteTextLayout = unsafe {
            self.factory
                .CreateTextLayout(&wide, &format, 8192.0, 4096.0)
                .ok()?
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics).ok()? };
        let overhang = unsafe { layout.GetOverhangMetrics().ok()? };

        let pad_left = (-overhang.left).max(0.0).ceil() as i32 + 1;
        let pad_top = (-overhang.top).max(0.0).ceil() as i32 + 1;
        let pad_right = overhang.right.max(0.0).ceil() as i32 + 2;
        let pad_bottom = overhang.bottom.max(0.0).ceil() as i32 + 2;

        let layout_w = metrics.widthIncludingTrailingWhitespace.max(metrics.width).ceil() as i32;
        let layout_h = metrics.height.ceil() as i32;
        let w = (layout_w + pad_left + pad_right).clamp(1, 4096) as usize;
        let h = (layout_h + pad_top + pad_bottom).clamp(1, 1024) as usize;

        let collector = GlyphCollector {
            factory: self.factory.clone(),
            buf: RefCell::new(RasterBuffer {
                w,
                h,
                origin_x: -pad_left,
                origin_y: -pad_top,
                alpha: vec![0u8; w * h],
            }),
        };
        let renderer: IDWriteTextRenderer = collector.into();
        unsafe {
            layout.Draw(None, &renderer, 0.0, 0.0).ok()?;
        }
        // Extract rasterized alpha buffer via concrete impl pointer.
        let alpha = {
            let impl_ref: &GlyphCollector = unsafe { windows::core::AsImpl::as_impl(&renderer) };
            let mut b = impl_ref.buf.borrow_mut();
            std::mem::take(&mut b.alpha)
        };

        let entry = CachedGlyphMask {
            w,
            h,
            offset_x: -pad_left,
            offset_y: -pad_top,
            alpha,
        };
        let entry_bytes = entry.alpha.len();
        if entry_bytes <= MAX_CACHE_BYTES {
            self.cache_bytes += entry_bytes;
            self.cache.insert(key, entry);
            self.lru.push_back(key);
            self.evict_if_needed();
            self.cache.get(&key)
        } else {
            None
        }
    }
}
