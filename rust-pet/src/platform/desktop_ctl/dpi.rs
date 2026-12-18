//! Per-Monitor DPI v2 guard, monitor enumeration & normalized-to-physical coordinate mapping.

use std::io;
use std::mem::size_of;

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MONITORINFOF_PRIMARY, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use super::{CaptureRect, DesktopCtlError, MonitorInfo};

/// Scoped RAII Per-Monitor V2 DPI context guard; restores caller context on drop.
pub struct PhysicalPixels(DPI_AWARENESS_CONTEXT);

impl PhysicalPixels {
    pub fn enter() -> Result<Self, DesktopCtlError> {
        let prev = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if prev.is_null() {
            return Err(DesktopCtlError::new(format!(
                "SetThreadDpiAwarenessContext failed: {}",
                io::Error::last_os_error()
            )));
        }
        Ok(Self(prev))
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

pub(super) fn rect_to_capture_rect(raw: RECT) -> CaptureRect {
    CaptureRect {
        x: raw.left,
        y: raw.top,
        width: raw.right.abs_diff(raw.left),
        height: raw.bottom.abs_diff(raw.top),
    }
}

/// Returns physical virtual-screen bounding box spanning all attached displays.
pub fn virtual_screen_bounds() -> Result<CaptureRect, DesktopCtlError> {
    let _dpi = PhysicalPixels::enter()?;
    unsafe {
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0 || height <= 0 {
            return Err(DesktopCtlError::new("GetSystemMetrics virtual screen returned <= 0"));
        }
        Ok(CaptureRect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: width as u32,
            height: height as u32,
        })
    }
}

unsafe extern "system" fn collect_monitor_cb(
    monitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    data: LPARAM,
) -> i32 {
    (&mut *(data as *mut Vec<HMONITOR>)).push(monitor);
    1
}

fn read_monitor_info(monitor: HMONITOR) -> Result<MonitorInfo, DesktopCtlError> {
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) } == 0 {
        return Err(DesktopCtlError::new(format!(
            "GetMonitorInfoW failed: {}",
            io::Error::last_os_error()
        )));
    }
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    let hr = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if hr < 0 || dpi_x == 0 {
        dpi_x = 96;
    }
    let id = crate::platform::sys::wide_to_string_lossy(&info.szDevice);
    Ok(MonitorInfo {
        id,
        bounds: rect_to_capture_rect(info.monitorInfo.rcMonitor),
        scale_factor: f64::from(dpi_x) / 96.0,
        primary: (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0,
    })
}

/// Enumerates all active displays in physical-pixel coordinates.
pub fn enum_monitors() -> Result<Vec<MonitorInfo>, DesktopCtlError> {
    let _dpi = PhysicalPixels::enter()?;
    let mut handles: Vec<HMONITOR> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect_monitor_cb),
            (&raw mut handles) as LPARAM,
        )
    };
    if ok == 0 {
        return Err(DesktopCtlError::new(format!(
            "EnumDisplayMonitors failed: {}",
            io::Error::last_os_error()
        )));
    }
    let mut monitors = Vec::with_capacity(handles.len());
    for h in handles {
        monitors.push(read_monitor_info(h)?);
    }
    Ok(monitors)
}

/// Picks a matching monitor by exact/suffix device id, else the primary monitor.
pub fn select_monitor<'a>(monitors: &'a [MonitorInfo], monitor_id: Option<&str>) -> Option<&'a MonitorInfo> {
    if let Some(q) = monitor_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(exact) = monitors.iter().find(|m| m.id.eq_ignore_ascii_case(q)) {
            return Some(exact);
        }
        let q_lc = q.to_ascii_lowercase();
        let delimited = format!("\\{q_lc}");
        if let Some(suffix) = monitors.iter().find(|m| m.id.to_ascii_lowercase().ends_with(&delimited)) {
            return Some(suffix);
        }
        return None;
    }
    monitors.iter().find(|m| m.primary).or_else(|| monitors.first())
}

/// Converts `[0.0, 1.0]` normalized monitor coordinates into clamped physical desktop coordinates.
pub fn norm_to_physical_px(bounds: CaptureRect, nx: f64, ny: f64) -> Result<(i32, i32), DesktopCtlError> {
    if !nx.is_finite() || !ny.is_finite() || !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
        return Err(DesktopCtlError::new(format!("Normalized point out of [0,1]: ({nx}, {ny})")));
    }
    if bounds.width == 0 || bounds.height == 0 {
        return Err(DesktopCtlError::new("Monitor bounds have zero extent"));
    }
    let px = bounds.x + ((nx * f64::from(bounds.width - 1)).round() as i32);
    let py = bounds.y + ((ny * f64::from(bounds.height - 1)).round() as i32);
    Ok((px, py))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_norm_to_physical_multi_dpi_negative_origin() {
        let disp1 = CaptureRect::new(-2560, -182, 2560, 1440);
        assert_eq!(norm_to_physical_px(disp1, 0.0, 0.0).unwrap(), (-2560, -182));
        assert_eq!(norm_to_physical_px(disp1, 1.0, 1.0).unwrap(), (-1, 1257));
        assert_eq!(norm_to_physical_px(disp1, 0.5, 0.5).unwrap(), (-1280, 538));

        let disp5 = CaptureRect::new(0, 0, 1920, 1080);
        assert_eq!(norm_to_physical_px(disp5, 0.0, 0.0).unwrap(), (0, 0));
        assert_eq!(norm_to_physical_px(disp5, 1.0, 1.0).unwrap(), (1919, 1079));

        assert!(norm_to_physical_px(disp5, -0.01, 0.5).is_err());
        assert!(norm_to_physical_px(disp5, 0.5, 1.01).is_err());
    }

    #[test]
    fn test_select_monitor_exact_suffix_and_default_primary() {
        let mons = vec![
            MonitorInfo {
                id: r"\\.\DISPLAY1".into(),
                bounds: CaptureRect::new(-2560, -182, 2560, 1440),
                scale_factor: 1.75,
                primary: false,
            },
            MonitorInfo {
                id: r"\\.\DISPLAY5".into(),
                bounds: CaptureRect::new(0, 0, 1920, 1080),
                scale_factor: 1.0,
                primary: true,
            },
        ];
        assert_eq!(select_monitor(&mons, None).unwrap().id, r"\\.\DISPLAY5");
        assert_eq!(select_monitor(&mons, Some("DISPLAY1")).unwrap().id, r"\\.\DISPLAY1");
        assert_eq!(select_monitor(&mons, Some(r"\\.\display1")).unwrap().id, r"\\.\DISPLAY1");
        assert!(select_monitor(&mons, Some("DISPLAY99")).is_none());
    }
}
