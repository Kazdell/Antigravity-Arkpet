//! GPU-accelerated screen capture via DXGI Desktop Duplication (Sub-Plan 14A).
//!
//! - Matches the target monitor across multi-GPU / Optimus adapters via `EnumAdapters1 -> EnumOutputs`.
//! - Always passes `D3D_DRIVER_TYPE_UNKNOWN` when binding an explicit `IDXGIAdapter`.
//! - Reuses a single `D3D11_USAGE_STAGING` texture per ROI size (0 texture allocations per frame).
//! - Extracts `GetFrameDirtyRects` and copies only the requested ROI via `CopySubresourceRegion`.
//! - Wraps `ReleaseFrame()` in an RAII guard on every exit path.
//! - Handles `DXGI_ERROR_ACCESS_LOST` (250ms -> 1s -> 3s backoff + immediate GDI fallback) and
//!   `DXGI_ERROR_WAIT_TIMEOUT` (reuses cached BGRA frame with `unchanged: true`).

use std::mem::size_of;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX,
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    IDXGIResource, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO,
};

use super::{CaptureRect, DesktopCtlError, MonitorInfo};

/// Backoff schedule after `DXGI_ERROR_ACCESS_LOST` (UAC, lock screen, mode switch).
pub const ACCESS_LOST_BACKOFF_MS: &[u64] = &[250, 1_000, 3_000];

/// Maximum number of per-monitor DXGI duplicators retained in the LRU cache.
pub const MAX_CACHED_MONITORS: usize = 4;

/// `DXGI_ERROR_DEVICE_REMOVED` (`0x887A0005`).
pub const DXGI_ERROR_DEVICE_REMOVED_CODE: i32 = 0x887A_0005_u32 as i32;

/// Explicit user-mode UIPI limitation note surfaced in capture metadata.
pub const UIPI_USER_MODE_NOTE: &str =
    "User-mode capture: DXGI sees visible desktop pixels (except WDA_EXCLUDEFROMCAPTURE windows); SendInput cannot target elevated Admin windows.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcquireOutcome {
    NewFrame,
    UnchangedTimeout,
    DeviceRemoved,
    AccessLostFallback,
}

/// Formats an HRESULT as uppercase 32-bit hex (`0x887A0005`) for diagnostics.
#[cfg(test)]
pub fn format_acquire_hr(hr: i32) -> String {
    format!("0x{:08X}", hr as u32)
}

/// Classifies an `AcquireNextFrame` HRESULT into a deterministic recovery outcome.
pub fn classify_acquire_hr(hr: i32) -> AcquireOutcome {
    if hr == 0 {
        AcquireOutcome::NewFrame
    } else if hr == DXGI_ERROR_WAIT_TIMEOUT.0 {
        AcquireOutcome::UnchangedTimeout
    } else if hr == DXGI_ERROR_DEVICE_REMOVED_CODE {
        AcquireOutcome::DeviceRemoved
    } else {
        AcquireOutcome::AccessLostFallback
    }
}

/// Crops a monitor-local `roi` rectangle from a cached `src` BGRA frame covering `src_rect`.
pub(crate) fn crop_bgra_rect(
    src: &[u8],
    src_rect: CaptureRect,
    roi: CaptureRect,
) -> Option<Vec<u8>> {
    let src_r = i64::from(src_rect.x) + i64::from(src_rect.width);
    let src_b = i64::from(src_rect.y) + i64::from(src_rect.height);
    let roi_r = i64::from(roi.x) + i64::from(roi.width);
    let roi_b = i64::from(roi.y) + i64::from(roi.height);
    if i64::from(roi.x) < i64::from(src_rect.x)
        || i64::from(roi.y) < i64::from(src_rect.y)
        || roi_r > src_r
        || roi_b > src_b
    {
        return None;
    }
    let src_row_bytes = (src_rect.width as usize).checked_mul(4)?;
    let dst_row_bytes = (roi.width as usize).checked_mul(4)?;
    let total_src = src_row_bytes.checked_mul(src_rect.height as usize)?;
    if src.len() < total_src {
        return None;
    }
    let total_dst = dst_row_bytes.checked_mul(roi.height as usize)?;
    let off_x = (i64::from(roi.x) - i64::from(src_rect.x)) as usize * 4;
    let off_y = (i64::from(roi.y) - i64::from(src_rect.y)) as usize;
    let mut out = Vec::with_capacity(total_dst);
    for y in 0..(roi.height as usize) {
        let start = (off_y + y) * src_row_bytes + off_x;
        out.extend_from_slice(&src[start..start + dst_row_bytes]);
    }
    Some(out)
}

/// Clamps a virtual-desktop physical ROI rectangle to a monitor's physical bounds.
pub fn clamp_roi_to_monitor(roi: CaptureRect, monitor: CaptureRect) -> Option<CaptureRect> {
    let mon_l = i64::from(monitor.x);
    let mon_t = i64::from(monitor.y);
    let mon_r = mon_l + i64::from(monitor.width);
    let mon_b = mon_t + i64::from(monitor.height);
    let roi_l = i64::from(roi.x);
    let roi_t = i64::from(roi.y);
    let roi_r = roi_l + i64::from(roi.width);
    let roi_b = roi_t + i64::from(roi.height);

    let left = roi_l.max(mon_l);
    let top = roi_t.max(mon_t);
    let right = roi_r.min(mon_r);
    let bottom = roi_b.min(mon_b);
    if right <= left || bottom <= top {
        return None;
    }
    Some(CaptureRect {
        x: left.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        y: top.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        width: (right - left).min(i64::from(u32::MAX)) as u32,
        height: (bottom - top).min(i64::from(u32::MAX)) as u32,
    })
}

/// Converts a virtual-desktop ROI into monitor-local `(0..width, 0..height)` coordinates.
#[cfg(test)]
pub fn roi_relative_to_monitor(roi: CaptureRect, monitor: CaptureRect) -> Option<CaptureRect> {
    let clamped = clamp_roi_to_monitor(roi, monitor)?;
    Some(CaptureRect {
        x: clamped.x.saturating_sub(monitor.x),
        y: clamped.y.saturating_sub(monitor.y),
        width: clamped.width,
        height: clamped.height,
    })
}

/// Pure backoff state machine for DXGI `ACCESS_LOST` recovery (deterministic, clock-injected).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DxgiRecoveryState {
    consecutive_access_lost: u8,
    next_retry_at_ms: u64,
}

impl DxgiRecoveryState {
    pub fn can_attempt_dxgi(&self, now_ms: u64) -> bool {
        now_ms >= self.next_retry_at_ms
    }

    pub fn on_access_lost(&mut self, now_ms: u64) -> u64 {
        let idx = (self.consecutive_access_lost as usize).min(ACCESS_LOST_BACKOFF_MS.len() - 1);
        let backoff = ACCESS_LOST_BACKOFF_MS[idx];
        self.consecutive_access_lost = self.consecutive_access_lost.saturating_add(1);
        self.next_retry_at_ms = now_ms.saturating_add(backoff);
        backoff
    }

    pub fn on_success(&mut self) {
        self.consecutive_access_lost = 0;
        self.next_retry_at_ms = 0;
    }
}

pub struct DxgiFrame {
    pub bgra: Vec<u8>,
    pub dirty_rects: Vec<CaptureRect>,
    pub unchanged: bool,
}

/// RAII guard guaranteeing `IDXGIOutputDuplication::ReleaseFrame()` runs on every exit path.
struct FrameReleaseGuard(IDXGIOutputDuplication);

impl Drop for FrameReleaseGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

struct DxgiMonitorDuplicator {
    monitor_id: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    last_bgra: Vec<u8>,
    last_roi: CaptureRect,
    dirty_buf: Vec<RECT>,
    last_used_ms: u64,
}

impl DxgiMonitorDuplicator {
    fn init_for_monitor(monitor: &MonitorInfo) -> Result<Self, DesktopCtlError> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()
                .map_err(|e| DesktopCtlError::new(format!("CreateDXGIFactory1 failed: {e}")))?;
            let mut ai = 0u32;
            loop {
                let adapter1 = match factory.EnumAdapters1(ai) {
                    Ok(a) => a,
                    Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                    Err(e) => {
                        return Err(DesktopCtlError::new(format!("EnumAdapters1 failed: {e}")));
                    }
                };
                let mut oi = 0u32;
                loop {
                    let output = match adapter1.EnumOutputs(oi) {
                        Ok(o) => o,
                        Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                        Err(_) => break,
                    };
                    let coords_match = output.GetDesc().is_ok_and(|d| {
                        let rc = d.DesktopCoordinates;
                        let w = rc.right.saturating_sub(rc.left).max(0) as u32;
                        let h = rc.bottom.saturating_sub(rc.top).max(0) as u32;
                        rc.left == monitor.bounds.x
                            && rc.top == monitor.bounds.y
                            && w == monitor.bounds.width
                            && h == monitor.bounds.height
                    });
                    if !coords_match {
                        oi = oi.saturating_add(1);
                        continue;
                    }
                    if let (Ok(output1), Ok(adapter)) = (output.cast::<IDXGIOutput1>(), adapter1.cast::<IDXGIAdapter>()) {
                        let mut device: Option<ID3D11Device> = None;
                        let mut context: Option<ID3D11DeviceContext> = None;
                        // Mandatory D3D_DRIVER_TYPE_UNKNOWN when passing an explicit adapter (Optimus).
                        let dev_ok = D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            HMODULE::default(),
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            None,
                            D3D11_SDK_VERSION,
                            Some(&mut device),
                            None,
                            Some(&mut context),
                        )
                        .is_ok();
                        if let (true, Some(device), Some(context)) = (dev_ok, device, context) {
                            if let Ok(duplication) = output1.DuplicateOutput(&device) {
                                {
                                    return Ok(Self {
                                        monitor_id: monitor.id.clone(),
                                        device,
                                        context,
                                        duplication,
                                        staging: None,
                                        last_bgra: Vec::new(),
                                        last_roi: CaptureRect::default(),
                                        dirty_buf: Vec::new(),
                                        last_used_ms: 0,
                                    });
                                }
                            }
                        }
                    }
                    oi = oi.saturating_add(1);
                }
                ai = ai.saturating_add(1);
            }
        }
        Err(DesktopCtlError::new(format!(
            "DXGI output not found for monitor {}",
            monitor.id
        )))
    }

    fn ensure_staging(&mut self, width: u32, height: u32) -> Result<ID3D11Texture2D, DesktopCtlError> {
        if let Some((ref tex, sw, sh)) = self.staging {
            if sw == width && sh == height {
                return Ok(tex.clone());
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| DesktopCtlError::new(format!("CreateTexture2D staging failed: {e}")))?;
        }
        let tex = tex.ok_or_else(|| DesktopCtlError::new("Staging texture was null"))?;
        self.staging = Some((tex.clone(), width, height));
        Ok(tex)
    }

    fn read_dirty_rects(&mut self, total_meta_bytes: u32) -> Vec<CaptureRect> {
        if total_meta_bytes == 0 {
            return Vec::new();
        }
        let rect_size = size_of::<RECT>();
        let cap_rects = (total_meta_bytes as usize).div_ceil(rect_size).min(256);
        self.dirty_buf.resize(cap_rects, RECT::default());
        let mut required = 0u32;
        let ok = unsafe {
            self.duplication
                .GetFrameDirtyRects(
                    (self.dirty_buf.len() * rect_size) as u32,
                    self.dirty_buf.as_mut_ptr(),
                    &mut required,
                )
                .is_ok()
        };
        if !ok || required == 0 {
            return Vec::new();
        }
        let count = ((required as usize) / rect_size).min(self.dirty_buf.len());
        self.dirty_buf[..count]
            .iter()
            .map(|r| CaptureRect {
                x: r.left,
                y: r.top,
                width: r.right.abs_diff(r.left),
                height: r.bottom.abs_diff(r.top),
            })
            .collect()
    }

    fn is_monitor(&self, id: &str) -> bool {
        self.monitor_id.eq_ignore_ascii_case(id)
    }

    fn is_idle(&self, now_ms: u64, max_idle_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_used_ms) >= max_idle_ms
    }

    fn acquire_roi(&mut self, rel_roi: CaptureRect, timeout_ms: u32, now_ms: u64) -> Result<DxgiFrame, AcquireOutcome> {
        self.last_used_ms = now_ms;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let hr = unsafe { self.duplication.AcquireNextFrame(timeout_ms, &mut info, &mut resource) };
        if let Err(err) = hr {
            match classify_acquire_hr(err.code().0) {
                AcquireOutcome::UnchangedTimeout => {
                    if !self.last_bgra.is_empty() {
                        if self.last_roi == rel_roi {
                            return Ok(DxgiFrame {
                                bgra: self.last_bgra.clone(),
                                dirty_rects: Vec::new(),
                                unchanged: true,
                            });
                        }
                        if let Some(cropped) = crop_bgra_rect(&self.last_bgra, self.last_roi, rel_roi) {
                            return Ok(DxgiFrame {
                                bgra: cropped,
                                dirty_rects: Vec::new(),
                                unchanged: true,
                            });
                        }
                    }
                    return Err(AcquireOutcome::UnchangedTimeout);
                }
                AcquireOutcome::DeviceRemoved => return Err(AcquireOutcome::DeviceRemoved),
                _ => return Err(AcquireOutcome::AccessLostFallback),
            }
        }
        let _release_guard = FrameReleaseGuard(self.duplication.clone());
        let dirty_rects = self.read_dirty_rects(info.TotalMetadataBufferSize);
        let Some(res) = resource else {
            return Err(AcquireOutcome::AccessLostFallback);
        };
        let Ok(src_tex) = res.cast::<ID3D11Texture2D>() else {
            return Err(AcquireOutcome::AccessLostFallback);
        };
        let Ok(staging) = self.ensure_staging(rel_roi.width, rel_roi.height) else {
            return Err(AcquireOutcome::AccessLostFallback);
        };
        let src_box = D3D11_BOX {
            left: rel_roi.x.max(0) as u32,
            top: rel_roi.y.max(0) as u32,
            front: 0,
            right: (rel_roi.x.max(0) as u32).saturating_add(rel_roi.width),
            bottom: (rel_roi.y.max(0) as u32).saturating_add(rel_roi.height),
            back: 1,
        };
        unsafe {
            self.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &src_tex, 0, Some(&src_box));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).is_err() {
                return Err(AcquireOutcome::AccessLostFallback);
            }
            let row_bytes = (rel_roi.width as usize).saturating_mul(4);
            let total_bytes = row_bytes.saturating_mul(rel_roi.height as usize);
            self.last_bgra.resize(total_bytes, 0);
            let pitch = mapped.RowPitch as usize;
            let src_ptr = mapped.pData as *const u8;
            for y in 0..(rel_roi.height as usize) {
                let src_row = std::slice::from_raw_parts(src_ptr.add(y * pitch), row_bytes);
                let dst_row = &mut self.last_bgra[y * row_bytes..(y + 1) * row_bytes];
                dst_row.copy_from_slice(src_row);
            }
            self.context.Unmap(&staging, 0);
        }
        self.last_roi = rel_roi;
        Ok(DxgiFrame {
            bgra: self.last_bgra.clone(),
            dirty_rects,
            unchanged: false,
        })
    }
}

struct DxgiSessionCache {
    epoch: Instant,
    duplicators: Vec<DxgiMonitorDuplicator>,
    recovery: DxgiRecoveryState,
}

impl DxgiSessionCache {
    fn new() -> Self {
        Self {
            epoch: Instant::now(),
            duplicators: Vec::new(),
            recovery: DxgiRecoveryState::default(),
        }
    }
}

fn dxgi_cache() -> &'static Mutex<DxgiSessionCache> {
    static CACHE: OnceLock<Mutex<DxgiSessionCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(DxgiSessionCache::new()))
}

/// Evicts cached DXGI duplicators idle for at least `max_idle_secs` seconds to free GPU/RAM memory.
pub(crate) fn evict_idle_dxgi_cache(max_idle_secs: u64) -> usize {
    let mut guard = dxgi_cache().lock().unwrap_or_else(|e| e.into_inner());
    let now_ms = guard.epoch.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let max_idle_ms = max_idle_secs.saturating_mul(1_000);
    let before = guard.duplicators.len();
    guard
        .duplicators
        .retain(|d| !d.is_idle(now_ms, max_idle_ms));
    before.saturating_sub(guard.duplicators.len())
}

/// Attempts GPU DXGI capture of `rel_roi` on `monitor`. Returns `None` to trigger immediate GDI fallback.
pub fn try_capture_dxgi_bgra(
    monitor: &MonitorInfo,
    rel_roi: CaptureRect,
    timeout_ms: u32,
) -> Option<DxgiFrame> {
    let mut guard = dxgi_cache().lock().unwrap_or_else(|e| e.into_inner());
    let now_ms = guard.epoch.elapsed().as_millis().min(u64::MAX as u128) as u64;
    if !guard.recovery.can_attempt_dxgi(now_ms) {
        return None;
    }
    let idx = if let Some(pos) = guard
        .duplicators
        .iter()
        .position(|d| d.is_monitor(&monitor.id))
    {
        let dup = guard.duplicators.remove(pos);
        guard.duplicators.push(dup);
        guard.duplicators.len() - 1
    } else {
        match DxgiMonitorDuplicator::init_for_monitor(monitor) {
            Ok(dup) => {
                if guard.duplicators.len() >= MAX_CACHED_MONITORS {
                    guard.duplicators.remove(0);
                }
                guard.duplicators.push(dup);
                guard.duplicators.len() - 1
            }
            Err(_) => {
                guard.recovery.on_access_lost(now_ms);
                return None;
            }
        }
    };
    let dup = guard.duplicators.get_mut(idx)?;
    match dup.acquire_roi(rel_roi, timeout_ms, now_ms) {
        Ok(frame) => {
            guard.recovery.on_success();
            Some(frame)
        }
        Err(AcquireOutcome::UnchangedTimeout) => None,
        Err(AcquireOutcome::DeviceRemoved)
        | Err(AcquireOutcome::AccessLostFallback)
        | Err(AcquireOutcome::NewFrame) => {
            guard.duplicators.remove(idx);
            guard.recovery.on_access_lost(now_ms);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_ACCESS_LOST;

    #[test]
    fn test_14a_clamp_roi_to_monitor_handles_negative_origins_and_clipping() {
        let mon = CaptureRect::new(-1920, 0, 1920, 1080);
        let inside = CaptureRect::new(-1000, 100, 400, 300);
        assert_eq!(clamp_roi_to_monitor(inside, mon), Some(inside));
        assert_eq!(roi_relative_to_monitor(inside, mon), Some(CaptureRect::new(920, 100, 400, 300)));

        let partial = CaptureRect::new(-2000, -50, 200, 200);
        assert_eq!(clamp_roi_to_monitor(partial, mon), Some(CaptureRect::new(-1920, 0, 120, 150)));
        assert_eq!(roi_relative_to_monitor(partial, mon), Some(CaptureRect::new(0, 0, 120, 150)));

        let outside = CaptureRect::new(100, 100, 200, 200);
        assert_eq!(clamp_roi_to_monitor(outside, mon), None);
    }

    #[test]
    fn test_b2_72_clamp_roi_large_u32_width_no_negative_overflow() {
        let mon = CaptureRect::new(0, 0, 1920, 1080);
        let huge = CaptureRect::new(100, 100, u32::MAX, u32::MAX);
        assert_eq!(clamp_roi_to_monitor(huge, mon), Some(CaptureRect::new(100, 100, 1820, 980)));
    }

    #[test]
    fn test_wave2_device_removed_and_crop_bgra_rect() {
        assert_eq!(
            classify_acquire_hr(DXGI_ERROR_DEVICE_REMOVED_CODE),
            AcquireOutcome::DeviceRemoved
        );
        assert_eq!(format_acquire_hr(DXGI_ERROR_DEVICE_REMOVED_CODE), "0x887A0005");

        let full = CaptureRect::new(0, 0, 2, 2);
        let src = [
            1, 2, 3, 255, 4, 5, 6, 255,
            7, 8, 9, 255, 10, 11, 12, 255,
        ];
        let sub = crop_bgra_rect(&src, full, CaptureRect::new(1, 1, 1, 1)).expect("crop 1x1");
        assert_eq!(sub, vec![10, 11, 12, 255]);
        assert!(crop_bgra_rect(&src, full, CaptureRect::new(1, 1, 2, 1)).is_none());
    }

    #[test]
    fn test_14a_dxgi_recovery_backoff_and_hr_classification() {
        assert_eq!(classify_acquire_hr(0), AcquireOutcome::NewFrame);
        assert_eq!(classify_acquire_hr(DXGI_ERROR_WAIT_TIMEOUT.0), AcquireOutcome::UnchangedTimeout);
        assert_eq!(classify_acquire_hr(DXGI_ERROR_ACCESS_LOST.0), AcquireOutcome::AccessLostFallback);

        let mut rec = DxgiRecoveryState::default();
        assert!(rec.can_attempt_dxgi(0));
        assert_eq!(rec.on_access_lost(1000), 250);
        assert!(!rec.can_attempt_dxgi(1249));
        assert!(rec.can_attempt_dxgi(1250));

        assert_eq!(rec.on_access_lost(1250), 1_000);
        assert!(!rec.can_attempt_dxgi(2249));
        assert!(rec.can_attempt_dxgi(2250));

        assert_eq!(rec.on_access_lost(2250), 3_000);
        assert_eq!(rec.on_access_lost(5250), 3_000);

        rec.on_success();
        assert!(rec.can_attempt_dxgi(0));
        assert_eq!(rec.on_access_lost(10_000), 250);
    }
}
