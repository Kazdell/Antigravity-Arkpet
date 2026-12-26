//! Semantic (non-pixel) actions: URL, window focus, clipboard, Gemini handoff.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::state::{ControlError, SemanticAction};
use crate::platform::desktop_ctl::dpi::{self, PhysicalPixels};
use crate::platform::desktop_ctl::uia::{self, UiElementInfo};
use crate::platform::desktop_ctl::{input, windows, CaptureRect, MouseBtn};
use crate::platform::sys;

const FOCUS_TIMEOUT_MS: u64 = 1500;
const UI_POLL_INTERVAL_MS: u64 = 60;

/// Scene context passed to UIA-aware semantic actions.
pub struct SemanticCtx<'a> {
    pub bounds: CaptureRect,
    pub expected_hwnd: Option<isize>,
    pub cancel: &'a AtomicBool,
}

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
    fn active_hwnd(&mut self) -> Option<isize> {
        None
    }
    fn find_ui_element(
        &mut self,
        _hwnd: isize,
        _bounds: CaptureRect,
        _query: &str,
        _role: Option<&str>,
        _exact: bool,
        _only_enabled: bool,
    ) -> Option<UiElementInfo> {
        None
    }
    fn click_norm(&mut self, _bounds: CaptureRect, _x: f64, _y: f64, _button: MouseBtn, _count: u8) -> Result<(), String> {
        Err("click_norm not implemented".into())
    }
    fn sleep_poll(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

#[derive(Default)]
pub struct SystemPlatform;

impl SemanticPlatform for SystemPlatform {
    fn open_url(&mut self, url: &str) -> bool {
        sys::open_external_url(url)
    }
    fn write_clipboard(&mut self, text: &str) -> bool {
        let ok = sys::write_clipboard_text(text);
        if ok {
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        ok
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
    fn active_hwnd(&mut self) -> Option<isize> {
        windows::active_window_info().map(|w| w.hwnd)
    }
    fn find_ui_element(
        &mut self,
        hwnd: isize,
        bounds: CaptureRect,
        query: &str,
        role: Option<&str>,
        exact: bool,
        only_enabled: bool,
    ) -> Option<UiElementInfo> {
        uia::find_window_ui_element(hwnd, bounds, query, role, exact, only_enabled)
    }
    fn click_norm(&mut self, bounds: CaptureRect, x: f64, y: f64, button: MouseBtn, count: u8) -> Result<(), String> {
        let _dpi = PhysicalPixels::enter().map_err(|e| e.to_string())?;
        let (px, py) = dpi::norm_to_physical_px(bounds, x, y).map_err(|e| e.to_string())?;
        input::click_at(px, py, button, count).map_err(|e| e.to_string())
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

/// Clipboard + focus Gemini; with `auto_paste` the verified-focus semantic path pastes (and may press Enter).
/// A result detail starting with `NOT_PASTED` means the prompt stayed on the clipboard only.
pub fn handoff_prompt_to_gemini_opts(prompt: &str, auto_paste: bool, auto_enter: bool) -> (bool, String) {
    let body = prompt.trim();
    if auto_paste && !body.is_empty() {
        let action = SemanticAction::GeminiHandoff { prompt: body.to_string(), auto_paste, auto_enter };
        return match execute_semantic(&mut SystemPlatform, &action) {
            Ok(msg) => (true, msg),
            Err(e) => (false, e.to_string()),
        };
    }
    if !body.is_empty() {
        sys::write_clipboard_text(body);
    }
    sys::open_or_focus_gemini_app()
}

pub fn execute_semantic(p: &mut dyn SemanticPlatform, action: &SemanticAction) -> Result<String, ControlError> {
    let cancel = AtomicBool::new(false);
    let ctx = SemanticCtx { bounds: CaptureRect::new(0, 0, 0, 0), expected_hwnd: None, cancel: &cancel };
    execute_semantic_ctx(p, action, &ctx)
}

pub fn execute_semantic_ctx(
    p: &mut dyn SemanticPlatform,
    action: &SemanticAction,
    ctx: &SemanticCtx<'_>,
) -> Result<String, ControlError> {
    match action {
        SemanticAction::OpenUrl { url } => open_url(p, url),
        SemanticAction::FocusWindow { query } => focus_window(p, query),
        SemanticAction::ClipboardPaste { text, press_enter } => clipboard_paste(p, text.as_deref(), *press_enter),
        SemanticAction::GeminiHandoff { prompt, auto_paste, auto_enter } => {
            gemini_handoff(p, prompt, *auto_paste, *auto_enter)
        }
        SemanticAction::ClickUi { query, role, exact, must_be_enabled, button, count, timeout_ms } => {
            click_ui(p, ctx, query, role.as_deref(), *exact, *must_be_enabled, *button, *count, *timeout_ms)
        }
        SemanticAction::WaitUi { query, role, exact, must_be_enabled, gone, timeout_ms } => {
            wait_ui(p, ctx, query, role.as_deref(), *exact, *must_be_enabled, *gone, *timeout_ms)
        }
        SemanticAction::FillUi {
            query,
            role,
            exact,
            text,
            clear,
            press_enter,
            submit_query,
            submit_role,
            submit_exact,
            wait_submit_gone_ms,
            timeout_ms,
        } => fill_ui(
            p,
            ctx,
            query,
            role.as_deref(),
            *exact,
            text,
            *clear,
            *press_enter,
            submit_query.as_deref(),
            submit_role.as_deref(),
            *submit_exact,
            *wait_submit_gone_ms,
            *timeout_ms,
        ),
    }
}

fn target_hwnd(p: &mut dyn SemanticPlatform, ctx: &SemanticCtx<'_>) -> Result<isize, ControlError> {
    ctx.expected_hwnd
        .or_else(|| p.active_hwnd())
        .ok_or_else(|| backend_err("no target window hwnd"))
}

struct UiQuery<'a> {
    query: &'a str,
    role: Option<&'a str>,
    exact: bool,
    only_enabled: bool,
}

fn poll_find_ui(
    p: &mut dyn SemanticPlatform,
    ctx: &SemanticCtx<'_>,
    hwnd: isize,
    target: &UiQuery<'_>,
    timeout_ms: u64,
) -> Result<UiElementInfo, ControlError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if ctx.cancel.load(Ordering::Acquire) {
            return Err(ControlError::Cancelled);
        }
        if let Some(el) = p.find_ui_element(
            hwnd,
            ctx.bounds,
            target.query,
            target.role,
            target.exact,
            target.only_enabled,
        ) {
            return Ok(el);
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(backend_err(format!("ui element not found: \"{}\"", target.query)));
        }
        let rem = deadline.saturating_duration_since(now).as_millis() as u64;
        p.sleep_poll(rem.min(UI_POLL_INTERVAL_MS));
    }
}

fn poll_gone_ui(
    p: &mut dyn SemanticPlatform,
    ctx: &SemanticCtx<'_>,
    hwnd: isize,
    target: &UiQuery<'_>,
    timeout_ms: u64,
) -> Result<(), ControlError> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if ctx.cancel.load(Ordering::Acquire) {
            return Err(ControlError::Cancelled);
        }
        if p.find_ui_element(
            hwnd,
            ctx.bounds,
            target.query,
            target.role,
            target.exact,
            target.only_enabled,
        )
        .is_none()
        {
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(backend_err(format!("ui element still visible: \"{}\"", target.query)));
        }
        let rem = deadline.saturating_duration_since(now).as_millis() as u64;
        p.sleep_poll(rem.min(UI_POLL_INTERVAL_MS));
    }
}

#[allow(clippy::too_many_arguments)]
fn click_ui(
    p: &mut dyn SemanticPlatform,
    ctx: &SemanticCtx<'_>,
    query: &str,
    role: Option<&str>,
    exact: bool,
    must_be_enabled: bool,
    button: MouseBtn,
    count: u8,
    timeout_ms: u64,
) -> Result<String, ControlError> {
    let hwnd = target_hwnd(p, ctx)?;
    let target = UiQuery { query, role, exact, only_enabled: must_be_enabled };
    let el = poll_find_ui(p, ctx, hwnd, &target, timeout_ms)?;
    p.click_norm(ctx.bounds, el.center_x, el.center_y, button, count)
        .map_err(backend_err)?;
    Ok(format!("clicked {} \"{}\" ({:.3},{:.3})", el.role, el.name, el.center_x, el.center_y))
}

#[allow(clippy::too_many_arguments)]
fn wait_ui(
    p: &mut dyn SemanticPlatform,
    ctx: &SemanticCtx<'_>,
    query: &str,
    role: Option<&str>,
    exact: bool,
    must_be_enabled: bool,
    gone: bool,
    timeout_ms: u64,
) -> Result<String, ControlError> {
    let hwnd = target_hwnd(p, ctx)?;
    let target = UiQuery { query, role, exact, only_enabled: must_be_enabled };
    if gone {
        poll_gone_ui(p, ctx, hwnd, &target, timeout_ms)?;
        Ok(format!("gone \"{query}\""))
    } else {
        let el = poll_find_ui(p, ctx, hwnd, &target, timeout_ms)?;
        Ok(format!("found {} \"{}\" ({:.3},{:.3})", el.role, el.name, el.center_x, el.center_y))
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_ui(
    p: &mut dyn SemanticPlatform,
    ctx: &SemanticCtx<'_>,
    query: &str,
    role: Option<&str>,
    exact: bool,
    text: &str,
    clear: bool,
    press_enter: bool,
    submit_query: Option<&str>,
    submit_role: Option<&str>,
    submit_exact: bool,
    wait_submit_gone_ms: u64,
    timeout_ms: u64,
) -> Result<String, ControlError> {
    let hwnd = target_hwnd(p, ctx)?;
    let field_target = UiQuery { query, role, exact, only_enabled: true };
    let field = poll_find_ui(p, ctx, hwnd, &field_target, timeout_ms)?;
    p.click_norm(ctx.bounds, field.center_x, field.center_y, MouseBtn::Left, 1)
        .map_err(backend_err)?;
    p.sleep_poll(30);
    if clear {
        p.key_chord(&["ctrl", "a"]).map_err(backend_err)?;
    }
    if !p.write_clipboard(text) {
        return Err(backend_err("clipboard write failed"));
    }
    p.key_chord(&["ctrl", "v"]).map_err(backend_err)?;
    if press_enter {
        p.key_chord(&["enter"]).map_err(backend_err)?;
    }
    let mut summary = format!("filled {} ({} chars)", field.role, text.chars().count());
    if let Some(sub_q) = submit_query.map(str::trim).filter(|s| !s.is_empty()) {
        p.sleep_poll(40);
        let sub_target = UiQuery {
            query: sub_q,
            role: submit_role,
            exact: submit_exact,
            only_enabled: true,
        };
        let sub = poll_find_ui(p, ctx, hwnd, &sub_target, timeout_ms)?;
        p.click_norm(ctx.bounds, sub.center_x, sub.center_y, MouseBtn::Left, 1)
            .map_err(backend_err)?;
        summary.push_str(&format!(", clicked \"{}\"", sub.name));
        if wait_submit_gone_ms > 0 {
            let gone_target = UiQuery {
                query: sub_q,
                role: submit_role,
                exact: submit_exact,
                only_enabled: false,
            };
            poll_gone_ui(p, ctx, hwnd, &gone_target, wait_submit_gone_ms)?;
            summary.push_str(" (closed)");
        }
    }
    Ok(summary)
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
