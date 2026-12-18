//! Semantic (non-pixel) actions: URL, window focus, clipboard, Gemini handoff.

use super::state::{ControlError, SemanticAction};
use crate::platform::desktop_ctl::{input, windows};
use crate::platform::sys;

const FOCUS_TIMEOUT_MS: u64 = 1500;

/// OS surface used by semantic actions (mockable in tests).
pub trait SemanticPlatform {
    fn open_url(&mut self, url: &str) -> bool;
    fn write_clipboard(&mut self, text: &str) -> bool;
    fn open_gemini(&mut self) -> (bool, String);
    fn find_gemini_hwnd(&mut self) -> Option<isize>;
    fn find_window_hwnd(&mut self, query: &str) -> Option<isize>;
    fn focus_verified(&mut self, hwnd: isize, timeout_ms: u64) -> bool;
    fn active_is_gemini(&mut self) -> bool;
    fn key_chord(&mut self, chord: &[&str]) -> Result<(), String>;
}

#[derive(Default)]
pub struct SystemPlatform;

impl SemanticPlatform for SystemPlatform {
    fn open_url(&mut self, url: &str) -> bool {
        sys::open_external_url(url)
    }
    fn write_clipboard(&mut self, text: &str) -> bool {
        sys::write_clipboard_text(text)
    }
    fn open_gemini(&mut self) -> (bool, String) {
        sys::open_or_focus_gemini_app()
    }
    fn find_gemini_hwnd(&mut self) -> Option<isize> {
        windows::find_gemini_window().map(|w| w.hwnd)
    }
    fn find_window_hwnd(&mut self, query: &str) -> Option<isize> {
        windows::find_windows_by_query(query).first().map(|w| w.hwnd)
    }
    fn focus_verified(&mut self, hwnd: isize, timeout_ms: u64) -> bool {
        windows::focus_hwnd_verified(hwnd, timeout_ms)
    }
    fn active_is_gemini(&mut self) -> bool {
        windows::active_window_info().is_some_and(|w| w.is_gemini)
    }
    fn key_chord(&mut self, chord: &[&str]) -> Result<(), String> {
        let owned: Vec<String> = chord.iter().map(|k| k.to_string()).collect();
        input::key_chord(&owned).map_err(|e| e.to_string())
    }
}

/// Only plain `http(s)://host...` URLs; no option-injection, whitespace or control chars.
pub fn validate_open_url(url: &str) -> Result<(), String> {
    if url.starts_with('-') {
        return Err("url must not start with '-'".into());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("url contains whitespace or control characters".into());
    }
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or("only http/https urls are allowed")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("url must not contain userinfo".into());
    }
    let host = authority.split(':').next().unwrap_or("");
    if host.is_empty() {
        return Err("url has no host".into());
    }
    Ok(())
}

pub fn execute_semantic(p: &mut dyn SemanticPlatform, action: &SemanticAction) -> Result<String, ControlError> {
    match action {
        SemanticAction::OpenUrl { url } => open_url(p, url),
        SemanticAction::FocusWindow { query } => focus_window(p, query),
        SemanticAction::ClipboardPaste { text, press_enter } => clipboard_paste(p, text.as_deref(), *press_enter),
        SemanticAction::GeminiHandoff { prompt, auto_paste, auto_enter } => {
            gemini_handoff(p, prompt, *auto_paste, *auto_enter)
        }
    }
}

fn backend_err(msg: impl Into<String>) -> ControlError {
    ControlError::Backend(msg.into())
}

fn open_url(p: &mut dyn SemanticPlatform, url: &str) -> Result<String, ControlError> {
    validate_open_url(url).map_err(ControlError::Blocked)?;
    if p.open_url(url) {
        Ok("url opened".into())
    } else {
        Err(backend_err("failed to open url"))
    }
}

fn focus_window(p: &mut dyn SemanticPlatform, query: &str) -> Result<String, ControlError> {
    let hwnd = p.find_window_hwnd(query).ok_or_else(|| backend_err("window not found"))?;
    if p.focus_verified(hwnd, FOCUS_TIMEOUT_MS) {
        Ok("window focused".into())
    } else {
        Err(backend_err("focus not verified"))
    }
}

fn clipboard_paste(p: &mut dyn SemanticPlatform, text: Option<&str>, enter: bool) -> Result<String, ControlError> {
    if let Some(t) = text {
        if !p.write_clipboard(t) {
            return Err(backend_err("clipboard write failed"));
        }
    }
    p.key_chord(&["ctrl", "v"]).map_err(backend_err)?;
    if enter {
        p.key_chord(&["enter"]).map_err(backend_err)?;
    }
    Ok("pasted".into())
}

/// Focus Gemini and re-verify focus before each key send.
/// On any focus failure the prompt stays in the clipboard and nothing is sent.
fn gemini_handoff(
    p: &mut dyn SemanticPlatform,
    prompt: &str,
    auto_paste: bool,
    auto_enter: bool,
) -> Result<String, ControlError> {
    if !p.write_clipboard(prompt) {
        return Err(backend_err("clipboard write failed"));
    }
    let (opened, msg) = p.open_gemini();
    if !auto_paste {
        return Ok(format!("prompt in clipboard (gemini opened={opened}: {msg})"));
    }
    if !opened || !gemini_focused(p) {
        return Ok("NOT_PASTED: gemini focus not verified; prompt left in clipboard".into());
    }
    // Focus can be lost in the gap since `gemini_focused`; recheck right before sending keys.
    if !p.active_is_gemini() {
        return Ok("NOT_PASTED: focus lost before paste; prompt left in clipboard".into());
    }
    p.key_chord(&["ctrl", "v"]).map_err(backend_err)?;
    if !auto_enter {
        return Ok("pasted into gemini".into());
    }
    if !p.active_is_gemini() {
        return Ok("pasted; enter skipped (focus changed)".into());
    }
    p.key_chord(&["enter"]).map_err(backend_err)?;
    Ok("pasted and sent to gemini".into())
}

fn gemini_focused(p: &mut dyn SemanticPlatform) -> bool {
    let Some(hwnd) = p.find_gemini_hwnd() else {
        return false;
    };
    p.focus_verified(hwnd, FOCUS_TIMEOUT_MS) && p.active_is_gemini()
}
