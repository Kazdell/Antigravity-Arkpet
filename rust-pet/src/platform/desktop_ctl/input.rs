//! Win32 `SendInput` driver with anti-echo marker, 15ms Unicode pacing, full input release & takeover sampling.

use std::io;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetLastInputInfo, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD,
    INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, LASTINPUTINFO, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT,
    VK_LBUTTON, VK_LEFT, VK_LWIN, VK_MBUTTON, VK_MENU, VK_NEXT, VK_PRIOR, VK_RBUTTON, VK_RETURN,
    VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetMessageExtraInfo, WHEEL_DELTA};

use super::dpi::{virtual_screen_bounds, PhysicalPixels};
use super::{DesktopCtlError, MouseBtn};

/// `dwExtraInfo` tag identifying synthetic `rust-pet` desktop automation events ("PETD").
pub const PET_INPUT_MARKER: usize = 0x5045_5444;
/// Delay between Win11 `VK_PACKET` bursts so Chrome/Edge/Notepad don't drop Unicode/Vietnamese chars.
pub const TEXT_CHAR_GAP: Duration = Duration::from_millis(15);

static LAST_BOT_CURSOR_X: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_BOT_CURSOR_Y: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_BOT_TICK: AtomicU32 = AtomicU32::new(0);
/// Tick (ms) of the last bot pointer action (move/button/wheel); 0 = never.
static LAST_BOT_MOVE_TICK: AtomicU32 = AtomicU32::new(0);
/// Tick (ms) of the last synthetic `VK_ESCAPE` chord; 0 = never.
static LAST_BOT_ESC_TICK: AtomicU32 = AtomicU32::new(0);
static BOT_BUSY: AtomicBool = AtomicBool::new(false);

/// Window in which a physical-looking Esc edge is attributed to our own synthetic Esc.
const BOT_ESC_WINDOW_MS: u32 = 250;
/// Window in which cursor drift while busy is attributed to our own pointer action.
const BOT_MOVE_WINDOW_MS: u32 = 150;
/// Hard cap on `type_unicode_text_cancellable` length (characters).
pub const MAX_TEXT_CHARS: usize = 2000;

pub fn set_bot_busy(busy: bool) {
    BOT_BUSY.store(busy, Ordering::SeqCst);
}

fn stamp_move() {
    LAST_BOT_MOVE_TICK.store(unsafe { GetTickCount() }.max(1), Ordering::Relaxed);
}

fn stamp_esc() {
    LAST_BOT_ESC_TICK.store(unsafe { GetTickCount() }.max(1), Ordering::Relaxed);
}

fn within(last: u32, now: u32, window_ms: u32) -> bool {
    last != 0 && now.abs_diff(last) <= window_ms
}

pub fn is_own_input() -> bool {
    unsafe { GetMessageExtraInfo() as usize == PET_INPUT_MARKER }
}

fn stamp_bot_activity() {
    let now = unsafe { GetTickCount() };
    LAST_BOT_TICK.store(now, Ordering::Relaxed);
}

fn send_raw(inputs: &[INPUT]) -> Result<(), DesktopCtlError> {
    if inputs.is_empty() {
        return Ok(());
    }
    stamp_bot_activity();
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) } as usize;
    if sent != inputs.len() {
        let err = io::Error::last_os_error();
        // Release half-completed Unicode keydown if a pair split mid-batch.
        if sent % 2 == 1 {
            unsafe {
                SendInput(1, &inputs[sent], size_of::<INPUT>() as i32);
            }
        }
        return Err(DesktopCtlError::new(format!(
            "SendInput ({sent}/{}): {err}",
            inputs.len()
        )));
    }
    Ok(())
}

fn make_mouse(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: PET_INPUT_MARKER,
            },
        },
    }
}

fn make_key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: PET_INPUT_MARKER,
            },
        },
    }
}

/// Maps a physical virtual-screen coordinate onto `[0..65535]` SendInput axis targeting pixel center.
pub fn absolute_virtual_coord(pixel: i32, origin: i32, extent: u32) -> Result<i32, DesktopCtlError> {
    let offset = i64::from(pixel) - i64::from(origin);
    if !(0..i64::from(extent)).contains(&offset) {
        return Err(DesktopCtlError::new(format!(
            "Coordinate {pixel} outside virtual span [{origin}, {})",
            origin + extent as i32
        )));
    }
    Ok(((2 * offset + 1) * 32768 / i64::from(extent)) as i32)
}

pub fn move_to(x: i32, y: i32) -> Result<(), DesktopCtlError> {
    let _dpi = PhysicalPixels::enter()?;
    let bounds = virtual_screen_bounds()?;
    let ax = absolute_virtual_coord(x, bounds.x, bounds.width)?;
    let ay = absolute_virtual_coord(y, bounds.y, bounds.height)?;
    LAST_BOT_CURSOR_X.store(x, Ordering::Relaxed);
    LAST_BOT_CURSOR_Y.store(y, Ordering::Relaxed);
    stamp_move();
    send_raw(&[make_mouse(
        ax,
        ay,
        0,
        MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE,
    )])
}

pub fn mouse_button(btn: MouseBtn, pressed: bool) -> Result<(), DesktopCtlError> {
    let flag = match (btn, pressed) {
        (MouseBtn::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseBtn::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseBtn::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseBtn::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseBtn::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseBtn::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };
    stamp_move();
    send_raw(&[make_mouse(0, 0, 0, flag)])
}

pub fn click_at(x: i32, y: i32, btn: MouseBtn, count: u8) -> Result<(), DesktopCtlError> {
    move_to(x, y)?;
    let n = count.clamp(1, 5);
    for i in 0..n {
        mouse_button(btn, true)?;
        mouse_button(btn, false)?;
        if i + 1 < n {
            thread::sleep(Duration::from_millis(25));
        }
    }
    Ok(())
}

pub fn drag(x0: i32, y0: i32, x1: i32, y1: i32) -> Result<(), DesktopCtlError> {
    move_to(x0, y0)?;
    mouse_button(MouseBtn::Left, true)?;
    let res = (|| -> Result<(), DesktopCtlError> {
        thread::sleep(Duration::from_millis(20));
        const STEPS: i32 = 8;
        for step in 1..=STEPS {
            let t = f64::from(step) / f64::from(STEPS);
            let ix = x0 + ((f64::from(x1 - x0) * t).round() as i32);
            let iy = y0 + ((f64::from(y1 - y0) * t).round() as i32);
            move_to(ix, iy)?;
            thread::sleep(Duration::from_millis(6));
        }
        thread::sleep(Duration::from_millis(12));
        Ok(())
    })();
    let up = mouse_button(MouseBtn::Left, false);
    res.and(up)
}

pub fn scroll_at(x: i32, y: i32, delta_notches: i32) -> Result<(), DesktopCtlError> {
    move_to(x, y)?;
    let amount = delta_notches.saturating_mul(WHEEL_DELTA as i32) as u32;
    stamp_move();
    send_raw(&[make_mouse(0, 0, amount, MOUSEEVENTF_WHEEL)])
}

pub fn parse_vk(key: &str) -> Option<(u16, bool)> {
    let k = key.trim().to_ascii_lowercase();
    let extended = matches!(
        k.as_str(),
        "up" | "down" | "left" | "right" | "home" | "end" | "insert" | "ins" | "delete" | "del" | "pgup" | "pageup" | "pgdn" | "pagedown"
    );
    let vk: u16 = match k.as_str() {
        "ctrl" | "control" => VK_CONTROL,
        "alt" | "menu" => VK_MENU,
        "shift" => VK_SHIFT,
        "win" | "super" | "meta" | "windows" => VK_LWIN,
        "esc" | "escape" => VK_ESCAPE,
        "enter" | "return" => VK_RETURN,
        "tab" => VK_TAB,
        "space" => VK_SPACE,
        "backspace" | "back" => VK_BACK,
        "delete" | "del" => VK_DELETE,
        "insert" | "ins" => VK_INSERT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pgup" | "pageup" | "page_up" => VK_PRIOR,
        "pgdn" | "pagedown" | "page_down" => VK_NEXT,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        _ => {
            if let Some(n) = k.strip_prefix('f').and_then(|s| s.parse::<u16>().ok()) {
                if (1..=24).contains(&n) {
                    return Some((0x70 + (n - 1), false));
                }
            }
            if k.len() == 1 {
                let b = k.as_bytes()[0];
                if b.is_ascii_lowercase() {
                    return Some((u16::from(b - b'a' + b'A'), false));
                }
                if b.is_ascii_digit() {
                    return Some((u16::from(b), false));
                }
            }
            return None;
        }
    };
    Some((vk, extended))
}

pub fn key_chord(chord: &[String]) -> Result<(), DesktopCtlError> {
    if chord.is_empty() {
        return Err(DesktopCtlError::new("Key chord cannot be empty"));
    }
    let mut resolved = Vec::with_capacity(chord.len());
    for part in chord {
        let parsed = parse_vk(part).ok_or_else(|| DesktopCtlError::new(format!("Unknown key: {part}")))?;
        resolved.push(parsed);
    }
    let has_esc = resolved.iter().any(|&(vk, _)| vk == VK_ESCAPE);
    if has_esc {
        stamp_esc();
    }
    let mut down = Vec::with_capacity(resolved.len());
    let mut scans = Vec::with_capacity(resolved.len());
    for &(vk, ext) in &resolved {
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
        scans.push(scan);
        let flags = if ext { KEYEVENTF_EXTENDEDKEY } else { 0 };
        down.push(make_key(vk, scan, flags));
    }
    let down_res = send_raw(&down);
    if down_res.is_ok() {
        thread::sleep(Duration::from_millis(15));
    }
    let mut up = Vec::with_capacity(resolved.len());
    for (&(vk, ext), &scan) in resolved.iter().zip(scans.iter()).rev() {
        let flags = KEYEVENTF_KEYUP | if ext { KEYEVENTF_EXTENDEDKEY } else { 0 };
        up.push(make_key(vk, scan, flags));
    }
    let up_res = send_raw(&up);
    if has_esc {
        stamp_esc();
    }
    down_res.and(up_res)
}

/// Types `text` (max `MAX_TEXT_CHARS` chars), aborting between UTF-16 units once `cancel` is set.
pub fn type_unicode_text_cancellable(text: &str, cancel: &AtomicBool) -> Result<(), DesktopCtlError> {
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(DesktopCtlError::new(format!("Text exceeds {MAX_TEXT_CHARS} characters")));
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    for (idx, &code) in units.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Err(DesktopCtlError::new("cancelled"));
        }
        let pair = [
            make_key(0, code, KEYEVENTF_UNICODE),
            make_key(0, code, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ];
        send_raw(&pair)?;
        if idx + 1 < units.len() {
            thread::sleep(TEXT_CHAR_GAP);
        }
    }
    Ok(())
}

fn is_vk_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000) != 0 }
}

fn build_release_inputs(held: &[u16]) -> Vec<INPUT> {
    let mut inputs = Vec::new();
    for vk in [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN] {
        if held.contains(&vk) {
            let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
            inputs.push(make_key(vk, scan, KEYEVENTF_KEYUP));
        }
    }
    for (vk, flag) in [
        (VK_LBUTTON, MOUSEEVENTF_LEFTUP),
        (VK_RBUTTON, MOUSEEVENTF_RIGHTUP),
        (VK_MBUTTON, MOUSEEVENTF_MIDDLEUP),
    ] {
        if held.contains(&vk) {
            inputs.push(make_mouse(0, 0, 0, flag));
        }
    }
    inputs
}

/// Releases only modifier keys and mouse buttons that are actually held down
/// (avoids sending stray `MOUSEEVENTF_RIGHTUP` -> `WM_CONTEXTMENU` on Electron/Chromium).
pub fn release_all_inputs() {
    let tracked = [
        VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
    ];
    let held: Vec<u16> = tracked.into_iter().filter(|&vk| is_vk_down(vk)).collect();
    let inputs = build_release_inputs(&held);
    if !inputs.is_empty() {
        let _ = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    #[test]
    fn release_inputs_empty_when_nothing_held() {
        assert!(build_release_inputs(&[]).is_empty());
    }

    #[test]
    fn release_inputs_only_emits_held_keys_and_buttons() {
        let only_ctrl = build_release_inputs(&[VK_CONTROL]);
        assert_eq!(only_ctrl.len(), 1);
        assert_eq!(only_ctrl[0].r#type, INPUT_KEYBOARD);
        assert_eq!(unsafe { only_ctrl[0].Anonymous.ki.wVk }, VK_CONTROL);

        let right_btn = build_release_inputs(&[VK_RBUTTON]);
        assert_eq!(right_btn.len(), 1);
        assert_eq!(right_btn[0].r#type, INPUT_MOUSE);
        assert_eq!(unsafe { right_btn[0].Anonymous.mi.dwFlags }, MOUSEEVENTF_RIGHTUP);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeoverSignal {
    None,
    PointerMoved,
    EscapePressed,
    PhysicalKeyOrClick,
}

/// Lightweight physical-takeover monitor comparing cursor drift and OS input timestamps against bot writes.
#[derive(Debug, Clone)]
pub struct TakeoverSampler {
    anchor_x: i32,
    anchor_y: i32,
    last_os_tick: u32,
    prev_esc_down: bool,
}

impl TakeoverSampler {
    pub fn reset() -> Self {
        let pt = current_cursor_px().unwrap_or((0, 0));
        LAST_BOT_CURSOR_X.store(pt.0, Ordering::Relaxed);
        LAST_BOT_CURSOR_Y.store(pt.1, Ordering::Relaxed);
        Self {
            anchor_x: pt.0,
            anchor_y: pt.1,
            last_os_tick: os_last_input_tick(),
            prev_esc_down: false,
        }
    }

    pub fn sync_bot_cursor(&mut self) {
        let bx = LAST_BOT_CURSOR_X.load(Ordering::Relaxed);
        let by = LAST_BOT_CURSOR_Y.load(Ordering::Relaxed);
        if bx != i32::MIN && by != i32::MIN {
            self.anchor_x = bx;
            self.anchor_y = by;
        } else if let Some(pt) = current_cursor_px() {
            self.anchor_x = pt.0;
            self.anchor_y = pt.1;
        }
    }

    /// Re-baselines OS input tick, Esc edge state and cursor reference (call on resume).
    pub fn sync_tick(&mut self) {
        self.last_os_tick = os_last_input_tick();
        self.prev_esc_down = unsafe { (GetAsyncKeyState(VK_ESCAPE as i32) as u16 & 0x8000) != 0 };
        if let Some(pt) = current_cursor_px() {
            LAST_BOT_CURSOR_X.store(pt.0, Ordering::Relaxed);
            LAST_BOT_CURSOR_Y.store(pt.1, Ordering::Relaxed);
            self.anchor_x = pt.0;
            self.anchor_y = pt.1;
        }
    }

    /// Esc is only suppressed when it is our own synthetic Esc (<=250ms); busy never hides a physical Esc.
    /// Pointer drift is only suppressed while busy AND within 150ms of a bot pointer action.
    pub fn poll(&mut self, deadband_px: f64, bot_busy: bool) -> TakeoverSignal {
        let now = unsafe { GetTickCount() };
        let esc_now = unsafe { (GetAsyncKeyState(VK_ESCAPE as i32) as u16 & 0x8000) != 0 };
        let esc_edge = esc_now && !self.prev_esc_down;
        self.prev_esc_down = esc_now;
        if esc_edge && !within(LAST_BOT_ESC_TICK.load(Ordering::Relaxed), now, BOT_ESC_WINDOW_MS) {
            return TakeoverSignal::EscapePressed;
        }

        if let Some((cx, cy)) = current_cursor_px() {
            let bx = LAST_BOT_CURSOR_X.load(Ordering::Relaxed);
            let by = LAST_BOT_CURSOR_Y.load(Ordering::Relaxed);
            let ref_x = if bx != i32::MIN { bx } else { self.anchor_x };
            let ref_y = if by != i32::MIN { by } else { self.anchor_y };
            let dist = (((cx - ref_x) as f64).powi(2) + ((cy - ref_y) as f64).powi(2)).sqrt();
            let bot_moving = bot_busy && within(LAST_BOT_MOVE_TICK.load(Ordering::Relaxed), now, BOT_MOVE_WINDOW_MS);
            if dist > deadband_px && !bot_moving {
                return TakeoverSignal::PointerMoved;
            }
        }

        let tick = os_last_input_tick();
        if tick != self.last_os_tick {
            self.last_os_tick = tick;
            let bot_tick = LAST_BOT_TICK.load(Ordering::Relaxed);
            // Ignore OS last-input changes within 120ms of our own SendInput burst when not busy.
            if !bot_busy && tick.abs_diff(bot_tick) > 120 {
                return TakeoverSignal::PhysicalKeyOrClick;
            }
        }
        TakeoverSignal::None
    }
}

fn current_cursor_px() -> Option<(i32, i32)> {
    let _dpi = PhysicalPixels::enter().ok()?;
    let mut pt: POINT = unsafe { std::mem::zeroed() };
    if unsafe { GetCursorPos(&mut pt) } != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

fn os_last_input_tick() -> u32 {
    let mut lii = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut lii) } != 0 {
        lii.dwTime
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_absolute_virtual_coord_supports_negative_monitors() {
        // Virtual screen spanning DISPLAY1 (-2560..-1) + DISPLAY5 (0..1919) => origin=-2560, extent=4480
        let left_edge = absolute_virtual_coord(-2560, -2560, 4480).unwrap();
        let seam = absolute_virtual_coord(0, -2560, 4480).unwrap();
        let right_edge = absolute_virtual_coord(1919, -2560, 4480).unwrap();
        assert!(left_edge < seam && seam < right_edge);
        assert!(right_edge <= 65535);
        assert!(absolute_virtual_coord(-2561, -2560, 4480).is_err());
        assert!(absolute_virtual_coord(1920, -2560, 4480).is_err());
    }

    #[test]
    fn test_parse_vk_covers_modifiers_nav_and_fn_keys() {
        assert_eq!(parse_vk("ctrl"), Some((VK_CONTROL, false)));
        assert_eq!(parse_vk("Delete"), Some((VK_DELETE, true)));
        assert_eq!(parse_vk("f12"), Some((0x7B, false)));
        assert_eq!(parse_vk("v"), Some((b'V' as u16, false)));
        assert_eq!(parse_vk("unknown_key"), None);
    }
}
