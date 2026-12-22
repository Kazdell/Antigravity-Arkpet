use tiny_skia::PixmapMut;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowRect, LoadCursorW,
    RegisterClassW, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, IDC_HAND, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETCURSOR, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::engine::physics::ScreenMetrics;
use crate::platform::gfx::{
    draw_prts_panel, fill_rr, fill_rr_border, present_layered_surface, wide_null, window_dpi_scale,
    DibSurface,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{
    DpiScale, ACCENT_PRTS, ACCENT_RING, ACCENT_SOFT_BG, ACCENT_SOFT_FG, BG_BTN_HOV, BG_SURFACE,
    BORDER_CONTROL, INK_SECONDARY, RAD_CARD, RAD_CTRL,
};

const DOCK_PILL_W_DP: i32 = 136;
const DOCK_PILL_H_DP: i32 = 36;
const DOCK_BTN_DP: i32 = 28;
const DOCK_GAP_DP: i32 = 4;
const DOCK_PAD_X_DP: i32 = 6;
const SHADOW_PAD_DP: i32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverDockCmd {
    QuickChat,
    NextFavorite,
    ToggleGhost,
    OpenStudio,
}

struct HoverDockInner {
    scale: DpiScale,
    hover_idx: Option<usize>,
    ghost_mode: bool,
    has_favorites: bool,
    cmds: Vec<HoverDockCmd>,
    dirty: bool,
}

impl HoverDockInner {
    fn btn_rect(&self, idx: usize) -> (f32, f32, f32, f32) {
        let pad_s = self.scale.dpf(SHADOW_PAD_DP as f32);
        let pad_x = self.scale.dpf(DOCK_PAD_X_DP as f32);
        let btn = self.scale.dpf(DOCK_BTN_DP as f32);
        let gap = self.scale.dpf(DOCK_GAP_DP as f32);
        let pill_h = self.scale.dpf(DOCK_PILL_H_DP as f32);
        let x = pad_s + pad_x + (idx as f32) * (btn + gap);
        let y = pad_s + (pill_h - btn) * 0.5;
        (x, y, btn, btn)
    }

    fn hit_test(&self, lx: i32, ly: i32) -> Option<usize> {
        let fx = lx as f32;
        let fy = ly as f32;
        for i in 0..4 {
            let (bx, by, bw, bh) = self.btn_rect(i);
            if fx >= bx && fx <= bx + bw && fy >= by && fy <= by + bh {
                return Some(i);
            }
        }
        None
    }
}

pub struct HoverDockOverlay {
    hinstance: HINSTANCE,
    hwnd: HWND,
    surface: DibSurface,
    rgba: Vec<u8>,
    visible: bool,
    capture_excluded: bool,
    last_pos: (i32, i32),
    inner: Box<HoverDockInner>,
}

impl Drop for HoverDockOverlay {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }
}

impl HoverDockOverlay {
    pub fn new(hinstance: HINSTANCE, capture_excluded: bool) -> Self {
        let scale = DpiScale::DEFAULT;
        let w = scale.dp(DOCK_PILL_W_DP + SHADOW_PAD_DP * 2);
        let h = scale.dp(DOCK_PILL_H_DP + SHADOW_PAD_DP * 2);
        Self {
            hinstance,
            hwnd: std::ptr::null_mut(),
            surface: DibSurface::new(w, h),
            rgba: vec![0u8; (w as usize) * (h as usize) * 4],
            visible: false,
            capture_excluded,
            last_pos: (i32::MIN, i32::MIN),
            inner: Box::new(HoverDockInner {
                scale,
                hover_idx: None,
                ghost_mode: false,
                has_favorites: false,
                cmds: Vec::new(),
                dirty: true,
            }),
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn contains_cursor(&self, pt: POINT) -> bool {
        if !self.visible || self.hwnd.is_null() {
            return false;
        }
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(self.hwnd, &mut rc) } == 0 {
            return false;
        }
        pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom
    }

    pub fn drain_cmds(&mut self) -> Vec<HoverDockCmd> {
        std::mem::take(&mut self.inner.cmds)
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.inner.hover_idx = None;
        if !self.hwnd.is_null() {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }

    pub fn show_at(
        &mut self,
        anchor_cx: i32,
        anchor_top_y: i32,
        anchor_bot_y: i32,
        scr: &ScreenMetrics,
        ghost_mode: bool,
        has_favorites: bool,
    ) {
        self.ensure_window();
        if self.hwnd.is_null() {
            return;
        }
        let scale = window_dpi_scale(self.hwnd);
        if self.inner.scale != scale {
            self.inner.scale = scale;
            self.inner.dirty = true;
        }
        if self.inner.ghost_mode != ghost_mode || self.inner.has_favorites != has_favorites {
            self.inner.ghost_mode = ghost_mode;
            self.inner.has_favorites = has_favorites;
            self.inner.dirty = true;
        }

        let win_w = scale.dp(DOCK_PILL_W_DP + SHADOW_PAD_DP * 2);
        let win_h = scale.dp(DOCK_PILL_H_DP + SHADOW_PAD_DP * 2);
        if self.surface.w != win_w || self.surface.h != win_h {
            self.surface = DibSurface::new(win_w, win_h);
            self.rgba.resize((win_w as usize) * (win_h as usize) * 4, 0);
            self.inner.dirty = true;
        }

        let gap = scale.dp(4);
        let above_y = anchor_top_y - win_h - gap;
        let raw_y = if above_y >= scr.work_top + 4 {
            above_y
        } else {
            anchor_bot_y + gap
        };
        let min_x = scr.work_left + 4;
        let max_x = (scr.work_right - win_w - 4).max(min_x);
        let min_y = scr.work_top + 4;
        let max_y = (scr.work_bottom - win_h - 4).max(min_y);
        let x = (anchor_cx - win_w / 2).clamp(min_x, max_x);
        let y = raw_y.clamp(min_y, max_y);

        if self.inner.dirty {
            self.render_dock();
            self.inner.dirty = false;
            present_layered_surface(self.hwnd, &self.surface, POINT { x, y });
            self.last_pos = (x, y);
        } else if self.last_pos != (x, y) {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            self.last_pos = (x, y);
        }

        if !self.visible {
            self.visible = true;
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    win_w,
                    win_h,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE_IF_SAME(false),
                );
            }
        }
    }

    fn ensure_window(&mut self) {
        if !self.hwnd.is_null() {
            return;
        }
        unsafe {
            let cls = wide_null("RustPetHoverDock");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(hover_dock_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: self.hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);
            let title = wide_null("Pet Hover Dock");
            let w = self.surface.w;
            let h = self.surface.h;
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self.hinstance,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                SetWindowLongPtrW(
                    hwnd,
                    GWLP_USERDATA,
                    &mut *self.inner as *mut HoverDockInner as isize,
                );
                self.hwnd = hwnd;
                crate::platform::desktop_ctl::capture::set_exclude_from_capture(hwnd, self.capture_excluded);
            }
        }
    }

    /// Toggles WDA_EXCLUDEFROMCAPTURE following the `captureExcludePet` setting.
    pub fn set_capture_excluded(&mut self, exclude: bool) {
        self.capture_excluded = exclude;
        if !self.hwnd.is_null() {
            crate::platform::desktop_ctl::capture::set_exclude_from_capture(self.hwnd, exclude);
        }
    }

    fn render_dock(&mut self) {
        let w = self.surface.w as u32;
        let h = self.surface.h as u32;
        self.rgba.fill(0);
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.rgba, w, h) {
            let scale = self.inner.scale;
            let pad = scale.dpf(SHADOW_PAD_DP as f32);
            let pill_w = scale.dpf(DOCK_PILL_W_DP as f32);
            let pill_h = scale.dpf(DOCK_PILL_H_DP as f32);
            let pill_rect = (pad, pad, pill_w, pill_h);

            draw_prts_panel(&mut pm, pill_rect, scale.dpf(RAD_CARD), scale, BG_SURFACE, BORDER_CONTROL, ACCENT_PRTS);

            let icons = [
                IconKind::Chat,
                IconKind::Star(self.inner.has_favorites),
                IconKind::Eye(!self.inner.ghost_mode),
                IconKind::Sliders,
            ];
            let icon_sz = scale.dpf(15.0);
            for (i, kind) in icons.iter().enumerate() {
                let (bx, by, bw, bh) = self.inner.btn_rect(i);
                let cx = bx + bw * 0.5;
                let cy = by + bh * 0.5;
                let hovered = self.inner.hover_idx == Some(i);
                let active_ghost = i == 2 && self.inner.ghost_mode;
                let brect = (bx, by, bw, bh);
                let brad = scale.dpf(RAD_CTRL);

                if hovered {
                    fill_rr(&mut pm, brect, brad, BG_BTN_HOV);
                } else if active_ghost {
                    fill_rr_border(&mut pm, brect, brad, ACCENT_SOFT_BG, ACCENT_RING);
                }

                let fg = if hovered || active_ghost {
                    ACCENT_SOFT_FG
                } else {
                    INK_SECONDARY
                };
                draw_icon(&mut pm, *kind, cx, cy, icon_sz, fg);
            }
        }
        self.surface.present_rgba(&self.rgba);
    }
}

#[allow(non_snake_case)]
const fn SWP_NOMOVE_IF_SAME(_same: bool) -> u32 {
    windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
}

unsafe extern "system" fn hover_dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HoverDockInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let inner = &mut *ptr;
    match msg {
        WM_MOUSEMOVE => {
            let lx = (lparam as u32 & 0xFFFF) as i16 as i32;
            let ly = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
            let hit = inner.hit_test(lx, ly);
            if hit != inner.hover_idx {
                inner.hover_idx = hit;
                inner.dirty = true;
            }
            0
        }
        WM_SETCURSOR => {
            let cur = if inner.hover_idx.is_some() {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            SetCursor(LoadCursorW(std::ptr::null_mut(), cur));
            1
        }
        WM_LBUTTONUP => {
            let lx = (lparam as u32 & 0xFFFF) as i16 as i32;
            let ly = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(idx) = inner.hit_test(lx, ly) {
                let cmd = match idx {
                    0 => HoverDockCmd::QuickChat,
                    1 => HoverDockCmd::NextFavorite,
                    2 => HoverDockCmd::ToggleGhost,
                    _ => HoverDockCmd::OpenStudio,
                };
                inner.cmds.push(cmd);
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
