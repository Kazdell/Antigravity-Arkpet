//! Click-through PRTS annotation overlay (excluded from screen capture, zero wake when hidden).

pub mod props;
pub mod render;

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, SetWindowPos, ShowWindow,
    TranslateMessage, HTTRANSPARENT, HWND_TOPMOST, MSG, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    WM_APP, WM_CLOSE, WM_DESTROY, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use crate::platform::desktop_ctl::capture::set_exclude_from_capture;
use crate::platform::desktop_ctl::dpi::PhysicalPixels;
use crate::platform::desktop_ctl::CaptureRect;
use crate::platform::gfx::{present_layered_surface, wide_null, DibSurface};
use crate::ui::theme::{CatppuccinFlavor, ThemePalette, UiAccent};
pub use props::{PropEntity, PropKind, PropManager};
pub use render::{OverlayGraphic, SessionHudBanner};

pub const DEFAULT_TTL_MS: u64 = 4500;
const WM_SYNC: u32 = WM_APP + 1;
const TTL_TIMER_ID: usize = 1;
const MA_NOACTIVATE_RET: LRESULT = 3;

struct State {
    bounds: CaptureRect,
    graphics: Vec<OverlayGraphic>,
    session_banner: Option<(CaptureRect, SessionHudBanner)>,
    props: Vec<PropEntity>,
    props_bounds: Option<CaptureRect>,
    ttl_ms: u64,
    hidden_for_capture: bool,
    /// Bumped on every `show` so the window thread re-arms the TTL timer.
    epoch: u64,
    /// P4-05: Monotonic revision bumped on any visual state change so unchanged WM_SYNC is O(1).
    render_rev: u64,
    ui_theme: CatppuccinFlavor,
    ui_accent: UiAccent,
}

struct Shared {
    state: Mutex<State>,
    hwnd: AtomicIsize,
}

/// Handle to the overlay window thread. Cheap to call from any thread.
pub struct AnnotationOverlayHandle {
    shared: Arc<Shared>,
}

impl AnnotationOverlayHandle {
    pub fn spawn() -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                bounds: CaptureRect::new(0, 0, 0, 0),
                graphics: Vec::new(),
                session_banner: None,
                props: Vec::new(),
                props_bounds: None,
                ttl_ms: DEFAULT_TTL_MS,
                hidden_for_capture: false,
                epoch: 0,
                render_rev: 1,
                ui_theme: CatppuccinFlavor::Mocha,
                ui_accent: UiAccent::Mauve,
            }),
            hwnd: AtomicIsize::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let th_shared = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name("prts-overlay".into())
            .spawn(move || window_thread(th_shared, tx));
        if spawned.is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(2));
        }
        Self { shared }
    }

    /// Shows `graphics` over `bounds` (physical pixels); auto-hides after `ttl_ms` (0 -> default).
    pub fn show(&self, bounds: CaptureRect, graphics: Vec<OverlayGraphic>, ttl_ms: u64) {
        if let Ok(mut st) = self.shared.state.lock() {
            st.bounds = bounds;
            st.graphics = graphics;
            st.ttl_ms = if ttl_ms == 0 { DEFAULT_TTL_MS } else { ttl_ms };
            st.epoch = st.epoch.wrapping_add(1);
            st.render_rev = st.render_rev.wrapping_add(1);
        }
        self.notify();
    }

    pub fn clear(&self) {
        let changed = if let Ok(mut st) = self.shared.state.lock() {
            if st.graphics.is_empty() {
                false
            } else {
                st.graphics.clear();
                st.render_rev = st.render_rev.wrapping_add(1);
                true
            }
        } else {
            false
        };
        if changed {
            self.notify();
        }
    }

    /// Shows or clears the persistent PRTS Desktop Interact corner frame + status banner.
    pub fn set_session_banner(&self, banner: Option<(CaptureRect, SessionHudBanner)>) {
        let changed = if let Ok(mut st) = self.shared.state.lock() {
            if st.session_banner == banner {
                false
            } else {
                st.session_banner = banner;
                st.render_rev = st.render_rev.wrapping_add(1);
                true
            }
        } else {
            false
        };
        if changed {
            self.notify();
        }
    }

    /// Updates shared 2D props rendered on the click-through overlay (auto-hides when empty).
    pub fn set_props(&self, bounds: CaptureRect, props: Vec<PropEntity>) {
        let changed = if let Ok(mut st) = self.shared.state.lock() {
            let next_bounds = if props.is_empty() { None } else { Some(bounds) };
            if st.props == props && st.props_bounds == next_bounds {
                false
            } else {
                st.props = props;
                st.props_bounds = next_bounds;
                st.render_rev = st.render_rev.wrapping_add(1);
                true
            }
        } else {
            false
        };
        if changed {
            self.notify();
        }
    }

    /// Temporarily hides the overlay (e.g. around a screenshot) without dropping its graphics.
    pub fn set_hidden_for_capture(&self, hidden: bool) {
        let changed = if let Ok(mut st) = self.shared.state.lock() {
            if st.hidden_for_capture == hidden {
                false
            } else {
                st.hidden_for_capture = hidden;
                st.render_rev = st.render_rev.wrapping_add(1);
                true
            }
        } else {
            false
        };
        if changed {
            self.notify();
        }
    }

    pub fn set_theme(&self, flavor: CatppuccinFlavor, accent: UiAccent) {
        let changed = if let Ok(mut st) = self.shared.state.lock() {
            if st.ui_theme == flavor && st.ui_accent == accent {
                false
            } else {
                st.ui_theme = flavor;
                st.ui_accent = accent;
                st.render_rev = st.render_rev.wrapping_add(1);
                true
            }
        } else {
            false
        };
        if changed {
            self.notify();
        }
    }

    fn notify(&self) {
        let h = self.shared.hwnd.load(Ordering::Acquire);
        if h != 0 {
            unsafe {
                PostMessageW(h as HWND, WM_SYNC, 0, 0);
            }
        }
    }
}

impl Drop for AnnotationOverlayHandle {
    fn drop(&mut self) {
        let h = self.shared.hwnd.swap(0, Ordering::AcqRel);
        if h != 0 {
            unsafe {
                PostMessageW(h as HWND, WM_CLOSE, 0, 0);
            }
        }
    }
}

struct Canvas {
    surface: DibSurface,
    rgba: Vec<u8>,
}

struct WinCtx {
    shared: Arc<Shared>,
    canvas: Option<Canvas>,
    armed_epoch: u64,
    last_rendered_rev: u64,
}

fn window_thread(shared: Arc<Shared>, ready: mpsc::Sender<()>) {
    unsafe {
        let cls = wide_null("PetPrtsOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wnd_proc),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        let ctx = Box::into_raw(Box::new(WinCtx {
            shared: Arc::clone(&shared),
            canvas: None,
            armed_epoch: 0,
            last_rendered_rev: 0,
        }));
        let title = wide_null("Pet PRTS Overlay");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            ctx as *const std::ffi::c_void,
        );
        if hwnd.is_null() {
            drop(Box::from_raw(ctx));
            let _ = ready.send(());
            return;
        }
        set_exclude_from_capture(hwnd, true);
        shared.hwnd.store(hwnd as isize, Ordering::Release);
        let _ = ready.send(());
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
            hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
            0,
        );
        shared.hwnd.store(0, Ordering::Release);
        drop(Box::from_raw(ctx));
    }
}

unsafe fn sync_window(hwnd: HWND, ctx: &mut WinCtx) {
    let (gfx_bounds, graphics, session_banner, props, props_bounds, ttl, hidden, epoch, ui_theme, ui_accent, rev) = match ctx.shared.state.lock() {
        Ok(st) => {
            if st.render_rev == ctx.last_rendered_rev {
                return;
            }
            (
                st.bounds,
                st.graphics.clone(),
                st.session_banner.clone(),
                st.props.clone(),
                st.props_bounds,
                st.ttl_ms,
                st.hidden_for_capture,
                st.epoch,
                st.ui_theme,
                st.ui_accent,
                st.render_rev,
            )
        }
        Err(_) => return,
    };
    ctx.last_rendered_rev = rev;
    let has_gfx = !graphics.is_empty() && gfx_bounds.width > 0 && gfx_bounds.height > 0;
    let active_bounds = if has_gfx {
        gfx_bounds
    } else if let Some((b_rect, _)) = session_banner.as_ref().filter(|(b, _)| b.width > 0 && b.height > 0) {
        *b_rect
    } else if let Some(pb) = props_bounds.filter(|b| !props.is_empty() && b.width > 0 && b.height > 0) {
        pb
    } else {
        KillTimer(hwnd, TTL_TIMER_ID);
        ShowWindow(hwnd, SW_HIDE);
        ctx.canvas = None;
        return;
    };
    if hidden {
        ShowWindow(hwnd, SW_HIDE);
        return;
    }
    let (w, h) = (active_bounds.width as i32, active_bounds.height as i32);
    if w <= 0 || h <= 0 || w > 16_384 || h > 16_384 {
        return;
    }
    if ctx.canvas.as_ref().is_none_or(|c| c.surface.w != w || c.surface.h != h) {
        let Some(buf_len) = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)) else {
            return;
        };
        ctx.canvas = Some(Canvas {
            surface: DibSurface::new(w, h),
            rgba: vec![0u8; buf_len],
        });
    }
    let Some(c) = ctx.canvas.as_mut() else {
        return;
    };
    let _dpi = PhysicalPixels::enter();
    let banner_ref = session_banner
        .as_ref()
        .filter(|(br, _)| *br == active_bounds || !has_gfx)
        .map(|(_, b)| b);
    let palette = ThemePalette::for_theme(ui_theme, ui_accent);
    render::render_overlay_full(&mut c.rgba, w as u32, h as u32, (active_bounds.x, active_bounds.y), &graphics, banner_ref, &props, &palette);
    c.surface.present_rgba(&c.rgba);
    present_layered_surface(hwnd, &c.surface, POINT { x: active_bounds.x, y: active_bounds.y });
    SetWindowPos(
        hwnd,
        HWND_TOPMOST,
        active_bounds.x,
        active_bounds.y,
        w,
        h,
        SWP_NOACTIVATE | SWP_SHOWWINDOW,
    );
    if has_gfx && ctx.armed_epoch != epoch {
        ctx.armed_epoch = epoch;
        SetTimer(hwnd, TTL_TIMER_ID, ttl.clamp(100, u32::MAX as u64) as u32, None);
    } else if !has_gfx {
        KillTimer(hwnd, TTL_TIMER_ID);
    }
}

unsafe extern "system" fn overlay_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA, WM_NCCREATE,
        WM_NCDESTROY,
    };
    if msg == WM_NCCREATE {
        let cs = &*(lp as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    match msg {
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE_RET,
        _ => {}
    }
    let ctx = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WinCtx;
    match msg {
        WM_SYNC if !ctx.is_null() => {
            sync_window(hwnd, &mut *ctx);
            0
        }
        WM_TIMER if wp == TTL_TIMER_ID && !ctx.is_null() => {
            KillTimer(hwnd, TTL_TIMER_ID);
            let c = &mut *ctx;
            if let Ok(mut st) = c.shared.state.lock() {
                st.graphics.clear();
                st.render_rev = st.render_rev.wrapping_add(1);
            }
            sync_window(hwnd, c);
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_overlay_handle_state_and_epoch_transitions() {
        let h = AnnotationOverlayHandle::spawn();
        let mon = CaptureRect::new(0, 0, 1280, 720);
        let shapes = vec![
            OverlayGraphic::Box { x: 0.1, y: 0.1, w: 0.2, h: 0.2, label: Some("target".into()) },
            OverlayGraphic::Circle { x: 0.5, y: 0.5, radius_px: 20.0, label: Some("click".into()) },
        ];
        h.show(mon, shapes, 1500);
        {
            let st = h.shared.state.lock().unwrap();
            assert_eq!(st.graphics.len(), 2);
            assert_eq!(st.bounds, mon);
            assert_eq!(st.epoch, 1);
            assert_eq!(st.ttl_ms, 1500);
        }
        h.set_hidden_for_capture(true);
        assert!(h.shared.state.lock().unwrap().hidden_for_capture);
        h.clear();
        assert!(h.shared.state.lock().unwrap().graphics.is_empty());
    }
}
