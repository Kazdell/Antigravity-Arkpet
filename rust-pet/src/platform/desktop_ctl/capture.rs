//! Fast GDI physical-pixel screen capture, bilinear downscale, PNG encoding & capture exclusion.

use std::io;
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

struct CaptureDib {
    screen_dc: HDC,
    mem_dc: HDC,
    bmp: HBITMAP,
    prev_obj: HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl CaptureDib {
    fn new(width: u32, height: u32) -> Result<Self, DesktopCtlError> {
        let byte_len = width
            .checked_mul(height)
            .and_then(|px| px.checked_mul(4))
            .filter(|&n| n > 0 && n <= i32::MAX as u32)
            .ok_or_else(|| DesktopCtlError::new("Capture dimensions overflow DIB size"))?;

        let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width as i32;
        bmi.bmiHeader.biHeight = -(height as i32); // top-down scanlines
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return Err(DesktopCtlError::new(format!("GetDC failed: {}", io::Error::last_os_error())));
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(null_mut(), screen_dc);
                return Err(DesktopCtlError::new(format!("CreateCompatibleDC failed: {}", io::Error::last_os_error())));
            }
            let mut bits: *mut std::ffi::c_void = null_mut();
            let bmp = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                let err = io::Error::last_os_error();
                DeleteDC(mem_dc);
                ReleaseDC(null_mut(), screen_dc);
                return Err(DesktopCtlError::new(format!("CreateDIBSection failed: {err}")));
            }
            let prev_obj = SelectObject(mem_dc, bmp as HGDIOBJ);
            let _ = byte_len;
            Ok(Self {
                screen_dc,
                mem_dc,
                bmp,
                prev_obj,
                bits: bits.cast(),
                width,
                height,
            })
        }
    }

    fn capture_rect(&mut self, rect: CaptureRect) -> Result<Vec<u8>, DesktopCtlError> {
        let ok = unsafe {
            BitBlt(
                self.mem_dc,
                0,
                0,
                self.width as i32,
                self.height as i32,
                self.screen_dc,
                rect.x,
                rect.y,
                SRCCOPY | CAPTUREBLT,
            )
        };
        if ok == 0 {
            return Err(DesktopCtlError::new(format!("BitBlt failed: {}", io::Error::last_os_error())));
        }
        let px_count = (self.width as usize) * (self.height as usize);
        let src = unsafe { std::slice::from_raw_parts(self.bits, px_count * 4) };
        let mut rgba = vec![0u8; px_count * 4];
        bgra_desktop_to_rgba(src, &mut rgba);
        Ok(rgba)
    }
}

impl Drop for CaptureDib {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_null() && !self.prev_obj.is_null() {
                SelectObject(self.mem_dc, self.prev_obj);
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp as _);
            }
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
            }
            if !self.screen_dc.is_null() {
                ReleaseDC(null_mut(), self.screen_dc);
            }
        }
    }
}

/// Converts Windows GDI 32-bpp BGRA (with undefined alpha) to opaque RGBA.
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
pub fn downscale_rgba_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let sw = src_w.max(1) as usize;
    let sh = src_h.max(1) as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    if src.len() < sw * sh * 4 {
        return vec![0u8; dw * dh * 4];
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
    out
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

/// Captures a physical monitor and returns  `(png_bytes, img_w, img_h, monitor_info)`.
pub fn capture_monitor_png(
    monitor_id: Option<&str>,
    max_size: Option<[u32; 2]>,
) -> Result<(Vec<u8>, u32, u32, MonitorInfo), DesktopCtlError> {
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
    let mut dib = CaptureDib::new(monitor.bounds.width, monitor.bounds.height)?;
    let raw_rgba = dib.capture_rect(monitor.bounds)?;
    let limit = max_size.unwrap_or(DEFAULT_MAX_CAPTURE_SIZE);
    let (out_w, out_h) = fit_within_max_size(monitor.bounds.width, monitor.bounds.height, limit);
    let scaled = downscale_rgba_bilinear(&raw_rgba, monitor.bounds.width, monitor.bounds.height, out_w, out_h);
    let png_bytes = encode_rgb_png(&scaled, out_w, out_h)?;
    Ok((png_bytes, out_w, out_h, monitor))
}

#[cfg(test)]
mod tests {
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
}
