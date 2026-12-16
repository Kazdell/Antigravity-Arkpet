use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongW, LoadCursorW, RegisterClassW,
    SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use crate::engine::physics::ScreenMetrics;
use crate::platform::gfx::{present_layered_surface, wide_null, window_dpi_scale, DibSurface};
use crate::ui::hud::HudRenderer;
use crate::ui::theme::DpiScale;

const BUBBLE_W_DP: i32 = 288;
const BUBBLE_H_DP: i32 = 68;

pub struct SocialBubbleOverlay {
    hinstance: HINSTANCE,
    hwnd: HWND,
    surface: DibSurface,
    rgba: Vec<u8>,
    hud: HudRenderer,
    visible: bool,
    topmost: bool,
    last_pos: (i32, i32),
    last_text: String,
    last_tail_x_local: i32,
    last_scale_bits: u32,
    last_ghost_dim: bool,
}

impl Drop for SocialBubbleOverlay {
    fn drop(&mut self) {
        self.destroy();
    }
}

impl SocialBubbleOverlay {
    pub fn new(hinstance: HINSTANCE) -> Self {
        let scale = DpiScale::DEFAULT;
        let w = scale.dp(BUBBLE_W_DP);
        let h = scale.dp(BUBBLE_H_DP);
        Self {
            hinstance,
            hwnd: std::ptr::null_mut(),
            surface: DibSurface::new(w, h),
            rgba: vec![0u8; (w as usize) * (h as usize) * 4],
            hud: HudRenderer::new(),
            visible: false,
            topmost: true,
            last_pos: (i32::MIN, i32::MIN),
            last_text: String::new(),
            last_tail_x_local: i32::MIN,
            last_scale_bits: scale.0.to_bits(),
            last_ghost_dim: false,
        }
    }

    pub fn show_for_companion(
        &mut self,
        anchor_screen_x: i32,
        head_screen_y: i32,
        text: &str,
        scr: &ScreenMetrics,
        always_on_top: bool,
        ghost_dim: bool,
    ) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.hide();
            return;
        }

        let approx_x = (anchor_screen_x - BUBBLE_W_DP / 2).clamp(
            scr.work_left + 4,
            (scr.work_right - BUBBLE_W_DP - 4).max(scr.work_left + 4),
        );
        let approx_y = (head_screen_y - BUBBLE_H_DP - 4).clamp(
            scr.work_top + 4,
            (scr.work_bottom - BUBBLE_H_DP - 4).max(scr.work_top + 4),
        );
        self.ensure_window(approx_x, approx_y);
        if self.hwnd.is_null() {
            return;
        }

        let scale = window_dpi_scale(self.hwnd);
        let win_w = scale.dp(BUBBLE_W_DP);
        let win_h = scale.dp(BUBBLE_H_DP);
        if self.surface.w != win_w || self.surface.h != win_h {
            self.surface = DibSurface::new(win_w, win_h);
            self.rgba.resize((win_w as usize) * (win_h as usize) * 4, 0);
        }

        let min_x = scr.work_left + 4;
        let max_x = (scr.work_right - win_w - 4).max(min_x);
        let win_x = (anchor_screen_x - win_w / 2).clamp(min_x, max_x);

        let gap = scale.dp(4);
        let min_y = scr.work_top + 4;
        let max_y = (scr.work_bottom - win_h - 4).max(min_y);
        let win_y = (head_screen_y - win_h - gap).clamp(min_y, max_y);

        let tail_x_local = (anchor_screen_x - win_x).clamp(0, win_w);
        let scale_bits = scale.0.to_bits();

        let needs_redraw = self.last_text != trimmed
            || self.last_tail_x_local != tail_x_local
            || self.last_scale_bits != scale_bits
            || self.last_ghost_dim != ghost_dim;

        if needs_redraw {
            self.rgba.fill(0);
            self.hud.draw_speech_bubble(
                &mut self.rgba,
                (win_w as u32, win_h as u32),
                trimmed,
                (tail_x_local as f32, (win_h as f32) - 2.0),
                scale,
            );
            if ghost_dim {
                for ch in self.rgba.iter_mut() {
                    *ch = ((*ch as u32 * 209) >> 8) as u8;
                }
            }
            self.surface.present_rgba(&self.rgba);
            present_layered_surface(self.hwnd, &self.surface, POINT { x: win_x, y: win_y });

            self.last_text.clear();
            self.last_text.push_str(trimmed);
            self.last_tail_x_local = tail_x_local;
            self.last_scale_bits = scale_bits;
            self.last_ghost_dim = ghost_dim;
            self.last_pos = (win_x, win_y);
        } else if self.last_pos != (win_x, win_y) {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    win_x,
                    win_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            self.last_pos = (win_x, win_y);
        }

        self.sync_topmost(always_on_top);

        if !self.visible {
            self.visible = true;
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    pub fn sync_topmost(&mut self, always_on_top: bool) {
        if self.hwnd.is_null() {
            self.topmost = always_on_top;
            return;
        }
        let ex = unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 };
        let has_top = (ex & WS_EX_TOPMOST) != 0;
        if always_on_top == self.topmost && always_on_top == has_top {
            return;
        }
        self.topmost = always_on_top;
        let z = if always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            SetWindowPos(
                self.hwnd,
                z,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        if !self.hwnd.is_null() {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    pub fn destroy(&mut self) {
        self.visible = false;
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }

    fn ensure_window(&mut self, init_x: i32, init_y: i32) {
        if !self.hwnd.is_null() {
            return;
        }
        static REGISTER_CLASS_ONCE: std::sync::Once = std::sync::Once::new();
        let cls = wide_null("RustDesktopPetSocialBubble");
        let hinstance = self.hinstance;
        REGISTER_CLASS_ONCE.call_once(|| unsafe {
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);
        });
        unsafe {
            let title = wide_null("Companion Speech Bubble");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                init_x,
                init_y,
                self.surface.w,
                self.surface.h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self.hinstance,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                self.hwnd = hwnd;
            }
        }
    }
}
