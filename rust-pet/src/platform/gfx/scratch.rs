//! SP-3 (UI side): Thread-local GDI scratch surface owned exclusively by the calling UI thread.
//! NEVER shared via Mutex across threads (HDC/HBITMAP/raw DIB bits are !Send + !Sync).

use std::cell::RefCell;
use std::marker::PhantomData;

use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, SetBkMode,
    SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    TRANSPARENT,
};

/// Shrink backing DIB if capacity area exceeds 4x requested area and requested area is modest.
const SHRINK_AREA_RATIO: i64 = 4;
const SHRINK_MIN_CAP_PIXELS: i64 = 256 * 256;

/// Reusable 32-bpp top-down GDI DIB surface bound to a single thread (`!Send + !Sync`).
pub struct GdiScratchSurface {
    hdc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
    cap_w: i32,
    cap_h: i32,
    _not_send_sync: PhantomData<*mut ()>,
}

impl GdiScratchSurface {
    /// Creates a new thread-local GDI scratch surface of at least `(w, h)`.
    pub fn new(w: i32, h: i32) -> Option<Self> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            if hdc.is_null() {
                return None;
            }
            let Some((hbmp, old_bmp, bits)) = alloc_dib_into_dc(hdc, w, h) else {
                DeleteDC(hdc);
                return None;
            };
            let mut s = Self {
                hdc,
                hbmp,
                old_bmp,
                bits,
                w,
                h,
                cap_w: w,
                cap_h: h,
                _not_send_sync: PhantomData,
            };
            s.reset_dc_state();
            Some(s)
        }
    }

    /// Ensures the backing DIB can hold `(w, h)`, reallocating only on growth or extreme oversize.
    /// Always restores `old_bmp` via `SelectObject` before deleting the previous bitmap and resets DC state.
    pub fn ensure_size(&mut self, w: i32, h: i32) -> bool {
        let (req_w, req_h) = (w.max(1), h.max(1));
        let need_realloc = should_reallocate_surface(self.cap_w, self.cap_h, req_w, req_h);
        if need_realloc {
            unsafe {
                self.release_bitmap_only();
                let Some((hbmp, old_bmp, bits)) = alloc_dib_into_dc(self.hdc, req_w, req_h) else {
                    self.w = 0;
                    self.h = 0;
                    self.cap_w = 0;
                    self.cap_h = 0;
                    return false;
                };
                self.hbmp = hbmp;
                self.old_bmp = old_bmp;
                self.bits = bits;
                self.cap_w = req_w;
                self.cap_h = req_h;
            }
        }
        self.w = req_w;
        self.h = req_h;
        self.reset_dc_state();
        !self.bits.is_null()
    }

    /// Resets transient GDI DC attributes before reuse.
    pub fn reset_dc_state(&mut self) {
        if !self.hdc.is_null() {
            unsafe {
                SetBkMode(self.hdc, TRANSPARENT as i32);
                SetTextColor(self.hdc, 0x00FF_FFFF);
            }
        }
    }

    /// Zeroes only the active `(self.w, self.h)` region inside the backing `cap_w` stride.
    #[allow(dead_code)]
    pub fn clear_active(&mut self) {
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 || self.cap_w <= 0 {
            return;
        }
        let stride = (self.cap_w as usize) * 4;
        let row_bytes = (self.w as usize) * 4;
        let total = stride * (self.cap_h.max(0) as usize);
        let buf = unsafe { std::slice::from_raw_parts_mut(self.bits, total) };
        for y in 0..(self.h as usize) {
            let start = y * stride;
            buf[start..start + row_bytes].fill(0);
        }
    }

    #[inline]
    pub fn hdc(&self) -> HDC {
        self.hdc
    }

    #[inline]
    pub fn active_size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    #[inline]
    #[allow(dead_code)]
    pub fn capacity_size(&self) -> (i32, i32) {
        (self.cap_w, self.cap_h)
    }

    #[inline]
    pub fn stride_bytes(&self) -> usize {
        (self.cap_w.max(0) as usize) * 4
    }

    pub fn bits_mut(&mut self) -> &mut [u8] {
        if self.bits.is_null() || self.cap_w <= 0 || self.cap_h <= 0 {
            return &mut [];
        }
        let len = (self.cap_w as usize) * (self.cap_h as usize) * 4;
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    unsafe fn release_bitmap_only(&mut self) {
        if !self.hdc.is_null() && !self.old_bmp.is_null() {
            SelectObject(self.hdc, self.old_bmp);
            self.old_bmp = std::ptr::null_mut();
        }
        if !self.hbmp.is_null() {
            DeleteObject(self.hbmp as _);
            self.hbmp = std::ptr::null_mut();
        }
        self.bits = std::ptr::null_mut();
    }
}

impl Drop for GdiScratchSurface {
    fn drop(&mut self) {
        unsafe {
            self.release_bitmap_only();
            if !self.hdc.is_null() {
                DeleteDC(self.hdc);
                self.hdc = std::ptr::null_mut();
            }
        }
    }
}

unsafe fn alloc_dib_into_dc(hdc: HDC, w: i32, h: i32) -> Option<(HBITMAP, HGDIOBJ, *mut u8)> {
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hbmp = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if hbmp.is_null() || bits.is_null() {
        if !hbmp.is_null() {
            DeleteObject(hbmp as _);
        }
        return None;
    }
    let old_bmp = SelectObject(hdc, hbmp as HGDIOBJ);
    if old_bmp.is_null() || old_bmp == (-1isize) as HGDIOBJ {
        DeleteObject(hbmp as _);
        return None;
    }
    Some((hbmp, old_bmp, bits as *mut u8))
}

#[inline]
pub(crate) fn should_reallocate_surface(cap_w: i32, cap_h: i32, req_w: i32, req_h: i32) -> bool {
    if cap_w < req_w || cap_h < req_h || cap_w <= 0 || cap_h <= 0 {
        return true;
    }
    let cap_area = i64::from(cap_w) * i64::from(cap_h);
    let req_area = i64::from(req_w) * i64::from(req_h);
    cap_area >= SHRINK_MIN_CAP_PIXELS && cap_area > req_area.saturating_mul(SHRINK_AREA_RATIO)
}

thread_local! {
    static UI_GDI_SCRATCH: RefCell<Option<GdiScratchSurface>> = const { RefCell::new(None) };
}

/// Borrows the current UI thread's reusable `GdiScratchSurface` sized for at least `(w, h)`.
/// Returns `None` if re-entrantly borrowed or if Win32 GDI allocation fails.
#[allow(dead_code)]
pub fn with_ui_scratch<R>(w: i32, h: i32, f: impl FnOnce(&mut GdiScratchSurface) -> R) -> Option<R> {
    UI_GDI_SCRATCH.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else {
            return None;
        };
        let surf = match slot.as_mut() {
            Some(existing) => {
                if !existing.ensure_size(w, h) {
                    return None;
                }
                existing
            }
            None => {
                let created = GdiScratchSurface::new(w, h)?;
                slot.insert(created)
            }
        };
        Some(f(surf))
    })
}

/// Explicitly drops the calling thread's cached UI scratch surface (e.g., when Studio closes).
#[allow(dead_code)]
pub fn release_ui_scratch() {
    UI_GDI_SCRATCH.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sp3_reallocation_policy_grows_reuses_and_shrinks_oversized() {
        assert!(should_reallocate_surface(0, 0, 100, 50));
        assert!(should_reallocate_surface(100, 50, 120, 50));
        assert!(!should_reallocate_surface(200, 100, 150, 80));
        // Oversized (> 4x area and >= 256x256) triggers shrink.
        assert!(should_reallocate_surface(1024, 512, 128, 64));
        // Small surface (< 256x256) stays cached without thrashing.
        assert!(!should_reallocate_surface(128, 128, 32, 32));
    }

    #[test]
    fn sp3_ui_scratch_reuses_backing_and_releases_cleanly() {
        let cap1 = with_ui_scratch(128, 64, |s| {
            s.clear_active();
            assert_eq!(s.active_size(), (128, 64));
            assert!(!s.hdc().is_null());
            s.capacity_size()
        });
        assert_eq!(cap1, Some((128, 64)));

        // Smaller request reuses the exact same capacity.
        let cap2 = with_ui_scratch(96, 48, |s| {
            assert_eq!(s.active_size(), (96, 48));
            s.capacity_size()
        });
        assert_eq!(cap2, Some((128, 64)));

        // Re-entrant borrow safely returns None instead of panicking.
        let reentrant = with_ui_scratch(64, 32, |_| with_ui_scratch(32, 16, |_| 1));
        assert_eq!(reentrant, Some(None));

        release_ui_scratch();
    }
}