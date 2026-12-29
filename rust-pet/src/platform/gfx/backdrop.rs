//! Windows 11 Mica/Acrylic backdrop & DWM window attributes with clean Windows 10 Obsidian fallback.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
};

use super::wide_null;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;

const DWMWCP_ROUND: u32 = 2;
const DWMSBT_MAINWINDOW: u32 = 2; // Mica

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackdropKind {
    Mica,
    OpaqueObsidian,
}

/// Returns true on Windows 11 22H2+ (`build >= 22621`) where `DWMWA_SYSTEMBACKDROP_TYPE` is supported.
fn is_mica_supported_build(build: u32) -> bool {
    build >= 22621
}

#[repr(C)]
struct RtlOsVersionInfoW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
}

fn current_windows_build() -> u32 {
    unsafe {
        let ntdll = wide_null("ntdll.dll");
        let hmod = GetModuleHandleW(ntdll.as_ptr());
        if hmod.is_null() {
            return 0;
        }
        let proc = GetProcAddress(hmod, c"RtlGetVersion".as_ptr() as *const u8);
        let Some(func) = proc else {
            return 0;
        };
        let rtl_get_version: unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32 =
            std::mem::transmute(func);
        let mut info: RtlOsVersionInfoW = std::mem::zeroed();
        info.dw_os_version_info_size = std::mem::size_of::<RtlOsVersionInfoW>() as u32;
        if rtl_get_version(&mut info) == 0 {
            info.dw_build_number
        } else {
            0
        }
    }
}

fn reg_dword_hkcu(subkey: &str, value_name: &str) -> Option<u32> {
    unsafe {
        let sub = wide_null(subkey);
        let val = wide_null(value_name);
        let mut data: u32 = 0;
        let mut cb: u32 = std::mem::size_of::<u32>() as u32;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            val.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut u32 as *mut _,
            &mut cb,
        );
        (status == 0).then_some(data)
    }
}

const PERSONALIZE_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";

impl BackdropKind {
    /// Returns `true` when Windows is currently configured for Dark app mode (`AppsUseLightTheme == 0`).
    pub fn is_windows_dark_mode() -> bool {
        reg_dword_hkcu(PERSONALIZE_SUBKEY, "AppsUseLightTheme")
            .map(|v| v == 0)
            .unwrap_or(true)
    }
}

fn is_windows_transparency_enabled() -> bool {
    reg_dword_hkcu(PERSONALIZE_SUBKEY, "EnableTransparency")
        .map(|v| v != 0)
        .unwrap_or(true)
}

unsafe fn set_immersive_dark_mode(hwnd: HWND, is_dark: bool) {
    let dark_mode: u32 = is_dark as u32;
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &dark_mode as *const u32 as *const _,
        std::mem::size_of::<u32>() as u32,
    );
}

/// Applies dark/light mode, rounded corners, and Windows 11 Mica backdrop to `StudioWindow`.
/// Falls back cleanly to `BackdropKind::OpaqueObsidian` on Windows 10, disabled transparency, or DWM error.
pub fn apply_studio_backdrop(hwnd: HWND, is_dark: bool) -> BackdropKind {
    if hwnd.is_null() {
        return BackdropKind::OpaqueObsidian;
    }
    unsafe {
        set_immersive_dark_mode(hwnd, is_dark);
        let round_pref: u32 = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round_pref as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        let build = current_windows_build();
        if !is_mica_supported_build(build) || !is_windows_transparency_enabled() {
            let zero_margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &zero_margins);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            return BackdropKind::OpaqueObsidian;
        }

        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let hr_ext = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let backdrop_type: u32 = DWMSBT_MAINWINDOW;
        let hr_bd = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_type as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );

        if hr_ext != 0 || hr_bd != 0 {
            let zero_margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &zero_margins);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            return BackdropKind::OpaqueObsidian;
        }

        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        BackdropKind::Mica
    }
}

/// Re-applies the immersive dark/light title-bar attribute and forces a frame redraw (live theme switch).
pub(crate) fn apply_window_theme(hwnd: HWND, is_dark: bool) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        set_immersive_dark_mode(hwnd, is_dark);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_mica_supported_build_threshold() {
        assert!(!is_mica_supported_build(19045));
        assert!(!is_mica_supported_build(22620));
        assert!(is_mica_supported_build(22621));
        assert!(is_mica_supported_build(26100));
    }

    #[test]
    fn test_apply_studio_backdrop_null_hwnd_falls_back_to_obsidian() {
        assert_eq!(apply_studio_backdrop(std::ptr::null_mut(), true), BackdropKind::OpaqueObsidian);
    }

    #[test]
    fn test_apply_window_theme_null_hwnd_is_noop() {
        apply_window_theme(std::ptr::null_mut(), false);
    }
}
