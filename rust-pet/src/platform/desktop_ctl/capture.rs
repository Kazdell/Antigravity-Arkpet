//! Fast GDI physical-pixel screen capture, bilinear downscale, PNG encoding & capture exclusion.

use std::cell::RefCell;
use std::io;
use std::marker::PhantomData;
use std::mem::size_of;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ, SRCCOPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};

use super::dpi::{enum_monitors, select_monitor, PhysicalPixels};
use super::{CaptureRect, DesktopCtlError, MonitorInfo};

/// Default capture ceiling so PNG payloads stay compact for MCP/Vision while remaining readable.
pub const DEFAULT_MAX_CAPTURE_SIZE: [u32; 2] = [1280, 720];

/// Excludes (or restores) a Win32 layered/top-level window from desktop capture frames.
pub fn set_exclude_from_capture(hwnd: HWND, exclude: bool) -> bool {
    if hwnd.is_null() {
        return false;
    }
    let affinity = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    let mut actual = 0u32;
    unsafe {
        SetWindowDisplayAffinity(hwnd, affinity) != 0
            && GetWindowDisplayAffinity(hwnd, &mut actual) != 0
            && actual == affinity
    }
}

/// SP-3 (Capture): Thread-local reusable GDI DIB scratch surface (!Send + !Sync).
pub(crate) struct CaptureScratchSurface {
    mem_dc: HDC,
    bmp: HBITMAP,
    prev_obj: HGDIOBJ,
    bits: *mut u8,
    cap_w: u32,
    cap_h: u32,
    _not_send_sync: PhantomData<*mut ()>,
}

#[allow(dead_code)] // W0 SP-3 (Capture); wired into P5-18 in W1.
impl CaptureScratchSurface {
    fn new(width: u32, height: u32) -> Result<Self, DesktopCtlError> {
        let mut s = Self {
            mem_dc: null_mut(),
            bmp: null_mut(),
            prev_obj: null_mut(),
            bits: null_mut(),
            cap_w: 0,
            cap_h: 0,
            _not_send_sync: PhantomData,
        };
        s.ensure_size(width, height)?;
        Ok(s)
    }

    fn ensure_size(&mut self, width: u32, height: u32) -> Result<(), DesktopCtlError> {
        let _byte_len = width
            .checked_mul(height)
            .and_then(|px| px.checked_mul(4))
            .filter(|&n| n > 0 && n <= i32::MAX as u32)
            .ok_or_else(|| DesktopCtlError::new("Capture dimensions overflow DIB size"))?;

        if !self.mem_dc.is_null() && !self.bits.is_null() && self.cap_w >= width && self.cap_h >= height {
            return Ok(());
        }

        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width as i32;
        bmi.bmiHeader.biHeight = -(height as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        unsafe {
            self.release_bitmap_only();
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return Err(DesktopCtlError::new(format!("GetDC failed: {}", io::Error::last_os_error())));
            }
            if self.mem_dc.is_null() {
                self.mem_dc = CreateCompatibleDC(screen_dc);
                if self.mem_dc.is_null() {
                    let err = io::Error::last_os_error();
                    ReleaseDC(null_mut(), screen_dc);
                    return Err(DesktopCtlError::new(format!("CreateCompatibleDC failed: {err}")));
                }
            }
            let mut bits: *mut std::ffi::c_void = null_mut();
            let bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            ReleaseDC(null_mut(), screen_dc);
            if bmp.is_null() || bits.is_null() {
                let err = io::Error::last_os_error();
                if !bmp.is_null() {
                    DeleteObject(bmp as _);
                }
                return Err(DesktopCtlError::new(format!("CreateDIBSection failed: {err}")));
            }
            let prev_obj = SelectObject(self.mem_dc, bmp as HGDIOBJ);
            if prev_obj.is_null() || prev_obj == (-1isize) as HGDIOBJ {
                let err = io::Error::last_os_error();
                DeleteObject(bmp as _);
                return Err(DesktopCtlError::new(format!("SelectObject failed: {err}")));
            }
            self.bmp = bmp;
            self.prev_obj = prev_obj;
            self.bits = bits.cast();
            self.cap_w = width;
            self.cap_h = height;
            Ok(())
        }
    }

    pub(crate) fn capacity_size(&self) -> (u32, u32) {
        (self.cap_w, self.cap_h)
    }

    pub(crate) fn capture_rect_bgra(&mut self, rect: CaptureRect) -> Result<Vec<u8>, DesktopCtlError> {
        self.ensure_size(rect.width, rect.height)?;
        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return Err(DesktopCtlError::new(format!("GetDC failed: {}", io::Error::last_os_error())));
            }
            let ok = BitBlt(
                self.mem_dc,
                0,
                0,
                rect.width as i32,
                rect.height as i32,
                screen_dc,
                rect.x,
                rect.y,
                SRCCOPY | CAPTUREBLT,
            );
            ReleaseDC(null_mut(), screen_dc);
            if ok == 0 {
                return Err(DesktopCtlError::new(format!("BitBlt failed: {}", io::Error::last_os_error())));
            }
            let stride = (self.cap_w as usize) * 4;
            let row_bytes = (rect.width as usize) * 4;
            let total_cap = stride * (self.cap_h as usize);
            let src = std::slice::from_raw_parts(self.bits, total_cap);
            if self.cap_w == rect.width {
                return Ok(src[..row_bytes * (rect.height as usize)].to_vec());
            }
            let mut out = Vec::with_capacity(row_bytes * (rect.height as usize));
            for y in 0..(rect.height as usize) {
                let start = y * stride;
                out.extend_from_slice(&src[start..start + row_bytes]);
            }
            Ok(out)
        }
    }

    unsafe fn release_bitmap_only(&mut self) {
        if !self.mem_dc.is_null() && !self.prev_obj.is_null() {
            SelectObject(self.mem_dc, self.prev_obj);
            self.prev_obj = null_mut();
        }
        if !self.bmp.is_null() {
            DeleteObject(self.bmp as _);
            self.bmp = null_mut();
        }
        self.bits = null_mut();
        self.cap_w = 0;
        self.cap_h = 0;
    }
}

impl Drop for CaptureScratchSurface {
    fn drop(&mut self) {
        unsafe {
            self.release_bitmap_only();
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
                self.mem_dc = null_mut();
            }
        }
    }
}

thread_local! {
    static CAPTURE_GDI_SCRATCH: RefCell<Option<CaptureScratchSurface>> = const { RefCell::new(None) };
}

/// Borrows the current thread's reusable `CaptureScratchSurface` sized for at least `(width, height)`.
#[allow(dead_code)] // W0 SP-3 (Capture); wired into P5-18 in W1.
pub(crate) fn with_capture_scratch<R>(
    width: u32,
    height: u32,
    f: impl FnOnce(&mut CaptureScratchSurface) -> Result<R, DesktopCtlError>,
) -> Result<R, DesktopCtlError> {
    CAPTURE_GDI_SCRATCH.with(|cell| {
        let mut slot = cell
            .try_borrow_mut()
            .map_err(|_| DesktopCtlError::new("Capture scratch surface already borrowed on this thread"))?;
        let surf = match slot.as_mut() {
            Some(existing) => {
                existing.ensure_size(width, height)?;
                existing
            }
            None => {
                let created = CaptureScratchSurface::new(width, height)?;
                slot.insert(created)
            }
        };
        f(surf)
    })
}

/// Releases the current thread's cached capture scratch surface.
#[allow(dead_code)] // W0 SP-3 (Capture); wired into P5-18 in W1.
pub(crate) fn release_capture_scratch() {
    CAPTURE_GDI_SCRATCH.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = None;
        }
    });
}

/// Converts Windows GDI 32-bpp BGRA (with undefined alpha) to opaque RGBA.
/// Captures a physical desktop rectangle directly to BGRA via GDI (zero swizzle / encoding).
pub fn capture_rect_bgra_gdi(rect: CaptureRect) -> Result<Vec<u8>, DesktopCtlError> {
    with_capture_scratch(rect.width, rect.height, |s| s.capture_rect_bgra(rect))
}

pub fn bgra_desktop_to_rgba(bgra: &[u8], rgba: &mut [u8]) {
    for (dst, src) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(bgra.as_chunks::<4>().0.iter()) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }
}

/// Computes aspect-preserving target dimensions bounded by `max_size` (`[max_w, max_h]`).
pub fn fit_within_max_size(src_w: u32, src_h: u32, max_size: [u32; 2]) -> (u32, u32) {
    let mw = max_size[0].max(1);
    let mh = max_size[1].max(1);
    if src_w <= mw && src_h <= mh {
        return (src_w.max(1), src_h.max(1));
    }
    let sx = f64::from(mw) / f64::from(src_w.max(1));
    let sy = f64::from(mh) / f64::from(src_h.max(1));
    let scale = sx.min(sy);
    (
        ((f64::from(src_w) * scale).round() as u32).clamp(1, mw),
        ((f64::from(src_h) * scale).round() as u32).clamp(1, mh),
    )
}

/// Fast fixed-point bilinear downscale for RGBA buffers so UI text remains legible at lower resolution.
pub fn downscale_rgba_bilinear<'a>(
    src: &'a [u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> std::borrow::Cow<'a, [u8]> {
    if src_w == dst_w && src_h == dst_h {
        return std::borrow::Cow::Borrowed(src);
    }
    let sw = src_w.max(1) as usize;
    let sh = src_h.max(1) as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    if src.len() < sw * sh * 4 {
        return std::borrow::Cow::Owned(vec![0u8; dw * dh * 4]);
    }
    let mut x0 = Vec::with_capacity(dw);
    let mut x1 = Vec::with_capacity(dw);
    let mut wx = Vec::with_capacity(dw);
    let max_x = (sw - 1) as f32;
    let x_scale = sw as f32 / dw as f32;
    for dx in 0..dw {
        let fx = ((dx as f32 + 0.5) * x_scale - 0.5).clamp(0.0, max_x);
        let xi = fx.floor() as usize;
        x0.push(xi * 4);
        x1.push((xi + 1).min(sw - 1) * 4);
        wx.push(((fx - xi as f32) * 256.0).round() as u32);
    }

    let mut out = vec![0u8; dw * dh * 4];
    let max_y = (sh - 1) as f32;
    let y_scale = sh as f32 / dh as f32;
    let row_stride = sw * 4;
    for dy in 0..dh {
        let fy = ((dy as f32 + 0.5) * y_scale - 0.5).clamp(0.0, max_y);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = ((fy - y0 as f32) * 256.0).round() as u32;
        let inv_wy = 256 - wy;
        let r0 = &src[y0 * row_stride..(y0 + 1) * row_stride];
        let r1 = &src[y1 * row_stride..(y1 + 1) * row_stride];
        let dst_row = &mut out[dy * dw * 4..(dy + 1) * dw * 4];

        for dx in 0..dw {
            let ix0 = x0[dx];
            let ix1 = x1[dx];
            let w = wx[dx];
            let inv_w = 256 - w;
            let di = dx * 4;
            for c in 0..3 {
                let top = r0[ix0 + c] as u32 * inv_w + r0[ix1 + c] as u32 * w;
                let bot = r1[ix0 + c] as u32 * inv_w + r1[ix1 + c] as u32 * w;
                dst_row[di + c] = ((top * inv_wy + bot * wy + 32_768) >> 16) as u8;
            }
            dst_row[di + 3] = 255;
        }
    }
    std::borrow::Cow::Owned(out)
}

pub fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, DesktopCtlError> {
    let mut out = Vec::with_capacity((width as usize) * (height as usize) / 2);
    let mut enc = png::Encoder::new(&mut out, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc
        .write_header()
        .map_err(|e| DesktopCtlError::new(format!("PNG header error: {e}")))?;
    writer
        .write_image_data(rgba)
        .map_err(|e| DesktopCtlError::new(format!("PNG write error: {e}")))?;
    drop(writer);
    Ok(out)
}

/// Encodes opaque RGBA pixels as a 24-bit RGB PNG (constant alpha stripped; ~25% smaller payload).
pub fn encode_rgb_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, DesktopCtlError> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut out = Vec::with_capacity(rgb.len() / 3);
    let mut enc = png::Encoder::new(&mut out, width, height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Default);
    let mut writer = enc
        .write_header()
        .map_err(|e| DesktopCtlError::new(format!("PNG header error: {e}")))?;
    writer
        .write_image_data(&rgb)
        .map_err(|e| DesktopCtlError::new(format!("PNG write error: {e}")))?;
    drop(writer);
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

impl ImageFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CaptureOptions {
    pub roi: Option<CaptureRect>,
    pub format: ImageFormat,
    pub jpeg_quality: u8,
    pub max_size: [u32; 2],
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            roi: None,
            format: ImageFormat::Png,
            jpeg_quality: super::wic_jpeg::DEFAULT_JPEG_QUALITY,
            max_size: DEFAULT_MAX_CAPTURE_SIZE,
        }
    }
}

pub struct CaptureOutput {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
    pub width: u32,
    pub height: u32,
    pub monitor: MonitorInfo,
    pub captured_rect: CaptureRect,
    pub backend: &'static str,
    pub unchanged: bool,
    pub dirty_rect_count: usize,
}

/// Resolves optional ROI against `monitor_bounds`: `None` captures full monitor; out-of-bounds `Some(roi)` returns `ROI_OUT_OF_BOUNDS`.
pub fn resolve_capture_rect(
    roi: Option<CaptureRect>,
    monitor_bounds: CaptureRect,
) -> Result<CaptureRect, DesktopCtlError> {
    match roi {
        None => Ok(monitor_bounds),
        Some(r) => super::dxgi_capture::clamp_roi_to_monitor(r, monitor_bounds)
            .ok_or_else(|| DesktopCtlError::new("ROI_OUT_OF_BOUNDS: requested roi lies outside monitor bounds")),
    }
}

/// Captures a monitor or clamped ROI, preferring GPU DXGI Desktop Duplication with automatic GDI fallback.
pub fn capture_monitor(
    monitor_id: Option<&str>,
    opts: CaptureOptions,
) -> Result<CaptureOutput, DesktopCtlError> {
    let _dpi = PhysicalPixels::enter()?;
    let monitors = enum_monitors()?;
    let monitor = select_monitor(&monitors, monitor_id)
        .cloned()
        .ok_or_else(|| {
            DesktopCtlError::new(format!(
                "Monitor not found: {}",
                monitor_id.unwrap_or("<default>")
            ))
        })?;
    let captured_rect = resolve_capture_rect(opts.roi, monitor.bounds)?;
    let rel_roi = CaptureRect::new(
        captured_rect.x.saturating_sub(monitor.bounds.x),
        captured_rect.y.saturating_sub(monitor.bounds.y),
        captured_rect.width,
        captured_rect.height,
    );

    let (out_w, out_h) = fit_within_max_size(captured_rect.width, captured_rect.height, opts.max_size);
    let no_scale = out_w == captured_rect.width && out_h == captured_rect.height;

    let (bytes, backend, unchanged, dirty_rect_count) =
        if let Some(frame) = super::dxgi_capture::try_capture_dxgi_bgra(&monitor, rel_roi, 25) {
            let bytes = if opts.format == ImageFormat::Jpeg && no_scale {
                super::wic_jpeg::encode_bgra_jpeg(&frame.bgra, out_w, out_h, opts.jpeg_quality)?
            } else {
                let mut rgba = vec![0u8; frame.bgra.len()];
                bgra_desktop_to_rgba(&frame.bgra, &mut rgba);
                let scaled = downscale_rgba_bilinear(&rgba, captured_rect.width, captured_rect.height, out_w, out_h);
                match opts.format {
                    ImageFormat::Png => encode_rgb_png(&scaled, out_w, out_h)?,
                    ImageFormat::Jpeg => super::wic_jpeg::encode_rgba_jpeg(&scaled, out_w, out_h, opts.jpeg_quality)?,
                }
            };
            (bytes, "dxgi", frame.unchanged, frame.dirty_rects.len())
        } else {
            let bgra = capture_rect_bgra_gdi(captured_rect)?;
            let bytes = if opts.format == ImageFormat::Jpeg && no_scale {
                super::wic_jpeg::encode_bgra_jpeg(&bgra, out_w, out_h, opts.jpeg_quality)?
            } else {
                let mut rgba = vec![0u8; bgra.len()];
                bgra_desktop_to_rgba(&bgra, &mut rgba);
                let scaled = downscale_rgba_bilinear(&rgba, captured_rect.width, captured_rect.height, out_w, out_h);
                match opts.format {
                    ImageFormat::Png => encode_rgb_png(&scaled, out_w, out_h)?,
                    ImageFormat::Jpeg => super::wic_jpeg::encode_rgba_jpeg(&scaled, out_w, out_h, opts.jpeg_quality)?,
                }
            };
            (bytes, "gdi", false, 0)
        };
    Ok(CaptureOutput {
        bytes,
        format: opts.format,
        width: out_w,
        height: out_h,
        monitor,
        captured_rect,
        backend,
        unchanged,
        dirty_rect_count,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_14p1_roi_out_of_bounds_returns_error_and_none_uses_full_monitor() {
        let mon = CaptureRect::new(0, 0, 1920, 1080);
        assert_eq!(resolve_capture_rect(None, mon).ok(), Some(mon));
        let partial = CaptureRect::new(1800, 1000, 400, 400);
        assert_eq!(resolve_capture_rect(Some(partial), mon).ok(), Some(CaptureRect::new(1800, 1000, 120, 80)));
        let outside = CaptureRect::new(3000, 2000, 200, 200);
        let err = resolve_capture_rect(Some(outside), mon).expect_err("out-of-bounds ROI must fail");
        assert!(err.to_string().contains("ROI_OUT_OF_BOUNDS"));
    }

    use super::*;

    #[test]
    fn test_fit_within_max_size_and_downscale_bgra() {
        assert_eq!(fit_within_max_size(2560, 1440, [1280, 720]), (1280, 720));
        assert_eq!(fit_within_max_size(1920, 1080, [1280, 720]), (1280, 720));
        assert_eq!(fit_within_max_size(800, 600, [1280, 720]), (800, 600));

        let bgra = [10, 20, 30, 0, 40, 50, 60, 0];
        let mut rgba = [0u8; 8];
        bgra_desktop_to_rgba(&bgra, &mut rgba);
        assert_eq!(rgba, [30, 20, 10, 255, 60, 50, 40, 255]);

        let src = vec![200u8; 4 * 4 * 4];
        let scaled = downscale_rgba_bilinear(&src, 4, 4, 2, 2);
        assert_eq!(scaled.len(), 2 * 2 * 4);
        assert_eq!(&scaled[..4], &[200, 200, 200, 255]);

        let png = encode_rgba_png(&scaled, 2, 2).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn test_encode_rgb_png_is_24bit() {
        let rgba = [1u8, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
        let png_bytes = encode_rgb_png(&rgba, 2, 2).unwrap();
        let dec = png::Decoder::new(std::io::Cursor::new(&png_bytes));
        let mut reader = dec.read_info().unwrap();
        assert_eq!(reader.info().color_type, png::ColorType::Rgb);
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[..info.buffer_size()], &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    }

    #[test]
    fn sp3_capture_scratch_reuses_thread_local_surface_and_releases_cleanly() {
        let cap1 = with_capture_scratch(64, 32, |s| Ok(s.capacity_size())).unwrap();
        assert_eq!(cap1, (64, 32));
        let cap2 = with_capture_scratch(32, 16, |s| Ok(s.capacity_size())).unwrap();
        assert_eq!(cap2, (64, 32));
        let cap3 = with_capture_scratch(96, 48, |s| Ok(s.capacity_size())).unwrap();
        assert_eq!(cap3, (96, 48));
        release_capture_scratch();
    }
}
