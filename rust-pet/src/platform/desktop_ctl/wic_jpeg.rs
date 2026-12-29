//! In-memory JPEG encoding via Windows Imaging Component (WIC) — zero external C codecs.
//!
//! Wraps `CoInitializeEx(None, COINIT_MULTITHREADED)` in an RAII guard (accepting
//! `RPC_E_CHANGED_MODE`) so MCP worker threads never hit `CO_E_NOTINITIALIZED`.

use windows::core::{GUID, PWSTR, VARIANT};
use windows::Win32::Foundation::{HGLOBAL, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
    IWICBitmapFrameEncode, IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};

use super::DesktopCtlError;

pub const DEFAULT_JPEG_QUALITY: u8 = 75;
pub const MIN_JPEG_QUALITY: u8 = 50;
pub const MAX_JPEG_QUALITY: u8 = 95;

pub fn clamp_jpeg_quality(quality: u8) -> u8 {
    quality.clamp(MIN_JPEG_QUALITY, MAX_JPEG_QUALITY)
}

/// RAII COM apartment guard for worker threads (tolerates pre-initialized STA/MTA).
struct ComMtaGuard {
    should_uninit: bool,
}

impl ComMtaGuard {
    fn enter() -> Result<Self, DesktopCtlError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self { should_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { should_uninit: false })
        } else {
            Err(DesktopCtlError::new(format!("CoInitializeEx failed: {hr:?}")))
        }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// Encodes an RGBA8 buffer to JPEG in memory using WIC.
pub fn encode_rgba_jpeg(
    rgba: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, DesktopCtlError> {
    let px_count = (width as usize)
        .checked_mul(height as usize)
        .filter(|&n| n > 0)
        .ok_or_else(|| DesktopCtlError::new("Invalid RGBA buffer dimensions for JPEG encoding"))?;
    let rgba_len = px_count
        .checked_mul(4)
        .ok_or_else(|| DesktopCtlError::new("RGBA buffer size overflow"))?;
    let bgr_len = px_count
        .checked_mul(3)
        .ok_or_else(|| DesktopCtlError::new("BGR buffer size overflow"))?;
    if rgba.len() < rgba_len {
        return Err(DesktopCtlError::new("Invalid RGBA buffer dimensions for JPEG encoding"));
    }
    let mut bgr = Vec::with_capacity(bgr_len);
    for px in rgba[..rgba_len].as_chunks::<4>().0 {
        bgr.push(px[2]);
        bgr.push(px[1]);
        bgr.push(px[0]);
    }
    encode_bgr24_jpeg(&bgr, width, height, quality)
}

/// Encodes a 32-bpp BGRA buffer to JPEG in memory using WIC.
pub fn encode_bgra_jpeg(
    bgra: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, DesktopCtlError> {
    if width == 0 || height == 0 {
        return Err(DesktopCtlError::new("Invalid zero dimensions for BGRA JPEG encoding"));
    }
    let px = (width as usize)
        .checked_mul(height as usize)
        .filter(|&n| n > 0)
        .ok_or_else(|| DesktopCtlError::new("Invalid BGRA buffer dimensions for JPEG encoding"))?;
    let bgra_len = px
        .checked_mul(4)
        .ok_or_else(|| DesktopCtlError::new("BGRA buffer size overflow"))?;
    let bgr_len = px
        .checked_mul(3)
        .ok_or_else(|| DesktopCtlError::new("BGR buffer size overflow"))?;
    if bgra.len() < bgra_len {
        return Err(DesktopCtlError::new("BGRA buffer smaller than width*height*4"));
    }
    let mut bgr = Vec::with_capacity(bgr_len);
    for chunk in bgra[..bgra_len].as_chunks::<4>().0 {
        bgr.push(chunk[0]);
        bgr.push(chunk[1]);
        bgr.push(chunk[2]);
    }
    encode_bgr24_jpeg(&bgr, width, height, quality)
}

/// Encodes a 24-bpp BGR buffer to JPEG in memory using WIC `CreateStreamOnHGlobal`.
fn encode_bgr24_jpeg(
    bgr: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, DesktopCtlError> {
    let _com = ComMtaGuard::enter()?;
    let q = clamp_jpeg_quality(quality);
    let stride = width
        .checked_mul(3)
        .ok_or_else(|| DesktopCtlError::new("JPEG stride overflow"))?;
    let expected_len = (stride as usize).saturating_mul(height as usize);
    if bgr.len() < expected_len {
        return Err(DesktopCtlError::new("BGR24 buffer smaller than width*height*3"));
    }

    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| DesktopCtlError::new(format!("WIC factory init failed: {e}")))?;
        let stream: IStream = CreateStreamOnHGlobal(HGLOBAL::default(), true)
            .map_err(|e| DesktopCtlError::new(format!("CreateStreamOnHGlobal failed: {e}")))?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())
            .map_err(|e| DesktopCtlError::new(format!("WIC CreateEncoder failed: {e}")))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| DesktopCtlError::new(format!("WIC encoder Initialize failed: {e}")))?;

        let mut frame: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        encoder
            .CreateNewFrame(&mut frame, &mut props)
            .map_err(|e| DesktopCtlError::new(format!("WIC CreateNewFrame failed: {e}")))?;
        let frame = frame.ok_or_else(|| DesktopCtlError::new("WIC frame handle was null"))?;
        if let Some(ref bag) = props {
            let mut name_utf16: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
            let prop = PROPBAG2 {
                pstrName: PWSTR(name_utf16.as_mut_ptr()),
                ..Default::default()
            };
            let val = VARIANT::from(f32::from(q) / 100.0);
            if let Err(e) = bag.Write(1, &prop, &val) {
                eprintln!("[wic_jpeg] IPropertyBag2::Write(ImageQuality) failed: {e}");
            }
        }
        frame
            .Initialize(props.as_ref())
            .map_err(|e| DesktopCtlError::new(format!("WIC frame Initialize failed: {e}")))?;
        frame
            .SetSize(width, height)
            .map_err(|e| DesktopCtlError::new(format!("WIC SetSize failed: {e}")))?;
        let mut fmt: GUID = GUID_WICPixelFormat24bppBGR;
        frame
            .SetPixelFormat(&mut fmt)
            .map_err(|e| DesktopCtlError::new(format!("WIC SetPixelFormat failed: {e}")))?;
        if fmt != GUID_WICPixelFormat24bppBGR {
            return Err(DesktopCtlError::new("WIC encoder negotiated unexpected pixel format"));
        }
        frame
            .WritePixels(height, stride, &bgr[..expected_len])
            .map_err(|e| DesktopCtlError::new(format!("WIC WritePixels failed: {e}")))?;
        frame
            .Commit()
            .map_err(|e| DesktopCtlError::new(format!("WIC frame Commit failed: {e}")))?;
        encoder
            .Commit()
            .map_err(|e| DesktopCtlError::new(format!("WIC encoder Commit failed: {e}")))?;

        let mut stat = STATSTG::default();
        stream
            .Stat(&mut stat, STATFLAG_NONAME)
            .map_err(|e| DesktopCtlError::new(format!("IStream::Stat failed: {e}")))?;
        let size = usize::try_from(stat.cbSize)
            .map_err(|_| DesktopCtlError::new("JPEG output size overflow"))?;
        stream
            .Seek(0, STREAM_SEEK_SET, None)
            .map_err(|e| DesktopCtlError::new(format!("IStream::Seek failed: {e}")))?;

        let mut out = vec![0u8; size];
        let mut total_read = 0usize;
        while total_read < size {
            let mut chunk_read = 0u32;
            let rem = (size - total_read).min(u32::MAX as usize) as u32;
            let hr = stream.Read(
                out[total_read..].as_mut_ptr().cast(),
                rem,
                Some(&mut chunk_read),
            );
            if hr.is_err() {
                return Err(DesktopCtlError::new(format!("IStream::Read failed: {hr:?}")));
            }
            if chunk_read == 0 {
                break;
            }
            total_read += chunk_read as usize;
        }
        out.truncate(total_read);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::desktop_ctl::capture::encode_rgb_png;

    #[test]
    fn test_14a_wic_jpeg_header_and_smaller_than_png() {
        let w = 256u32;
        let h = 256u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let h_mix = x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519);
                let jitter = (h_mix >> 24) as u8 & 0x3F;
                let r = (((x * 190) / w) as u8).saturating_add(jitter);
                let g = (((y * 190) / h) as u8).saturating_add((h_mix >> 16) as u8 & 0x3F);
                let b = ((((x + y) * 95) / w) as u8).saturating_add((h_mix >> 8) as u8 & 0x3F);
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        assert_eq!(clamp_jpeg_quality(10), MIN_JPEG_QUALITY);
        assert_eq!(clamp_jpeg_quality(100), MAX_JPEG_QUALITY);
        assert_eq!(clamp_jpeg_quality(75), 75);

        let jpeg = encode_rgba_jpeg(&rgba, w, h, DEFAULT_JPEG_QUALITY).expect("WIC JPEG encode");
        let jpeg_lo = encode_rgba_jpeg(&rgba, w, h, MIN_JPEG_QUALITY).expect("WIC JPEG q50");
        let jpeg_hi = encode_rgba_jpeg(&rgba, w, h, MAX_JPEG_QUALITY).expect("WIC JPEG q95");
        assert!(jpeg_lo.len() < jpeg_hi.len(), "expected q50 ({}) < q95 ({})", jpeg_lo.len(), jpeg_hi.len());
        assert!(jpeg.len() > 16);
        assert_eq!(&jpeg[..3], &[0xFF, 0xD8, 0xFF], "valid JPEG SOI header");
        assert_eq!(&jpeg[jpeg.len() - 2..], &[0xFF, 0xD9], "valid JPEG EOI trailer");

        let png = encode_rgb_png(&rgba, w, h).expect("PNG encode");
        assert!(
            jpeg.len() < png.len(),
            "expected JPEG ({}B) smaller than PNG ({}B)",
            jpeg.len(),
            png.len()
        );
    }

    #[test]
    fn test_b2_73_checked_mul_rejects_overflow_dimensions() {
        let tiny = [0u8; 4];
        assert!(encode_rgba_jpeg(&tiny, u32::MAX, 2, DEFAULT_JPEG_QUALITY).is_err());
        assert!(encode_bgra_jpeg(&tiny, u32::MAX, 2, DEFAULT_JPEG_QUALITY).is_err());
    }
}
