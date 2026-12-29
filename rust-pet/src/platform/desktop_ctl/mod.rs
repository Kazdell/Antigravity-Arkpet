//! Native Win32 Physical Desktop Driver (`dpi`, `capture`, `input`, `windows`).
//! Clean-room sync implementation modeled after OpenAI Skydive / DeskDive core invariants.

pub mod capture;
pub mod dpi;
pub mod dxgi_capture;
pub mod wic_jpeg;
pub mod input;
pub mod killswitch;
pub mod reflex_vision;
pub mod uia;
pub mod windows;

use std::fmt;

/// Physical-pixel rectangle in virtual-desktop coordinates (supports negative multi-monitor origins).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl CaptureRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }
}

/// Physical monitor descriptor reported under Per-Monitor DPI Awareness v2.
#[derive(Debug, Clone, PartialEq)]
pub struct MonitorInfo {
    pub id: String,
    pub bounds: CaptureRect,
    pub scale_factor: f64,
    pub primary: bool,
}

/// Metadata for a top-level Win32 window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub exe: String,
    pub title: String,
    pub bounds: CaptureRect,
    pub is_browser: bool,
    pub is_gemini: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopCtlError(pub String);

impl DesktopCtlError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for DesktopCtlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DesktopCtlError {}
