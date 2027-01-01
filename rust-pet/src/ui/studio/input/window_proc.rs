use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, EndPaint, GetMonitorInfoW, MonitorFromPoint, SetBkColor, SetTextColor,
    HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, IsZoomed, KillTimer, LoadCursorW, LoadIconW, LoadImageW, RegisterClassW,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, ICON_BIG, ICON_SMALL, IDC_ARROW, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTCOLOR, MINMAXINFO, NCCALCSIZE_PARAMS, SIZE_MINIMIZED, SM_CXPADDEDBORDER,
    SM_CXSIZEFRAME, SM_CYSIZEFRAME, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, WM_CHAR, WM_CLOSE, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP,
    WM_SETICON, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN,
    WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use crate::platform::gfx::backdrop::apply_studio_backdrop;
use crate::platform::gfx::{wide_null, window_dpi_scale, RectI};

use super::super::{
    HitCmd, StudioTab, StudioWindow, DEFAULT_STUDIO_H, DEFAULT_STUDIO_W, TIMER_PREVIEW,
    TIMER_STUDIO_ANIM, WM_APP_EDIT_ENTER, WM_APP_EDIT_ESC, WM_APP_EDIT_FOCUS, WM_APP_MODELS_READY,
    WM_APP_SEARCH_CHG, WM_APP_THUMB_READY,
};

impl StudioWindow {
    pub(in crate::ui::studio) fn ensure_window(&mut self) {
        if !self.hwnd.is_null() {
            return;
        }
        unsafe {
            let cls = wide_null("AntigravityPureStudioClass");
            let app_icon_res = std::ptr::without_provenance::<u16>(1);
            let mut hicon_big =
                LoadImageW(self.hinst, app_icon_res, IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR);
            if hicon_big.is_null() {
                hicon_big = LoadIconW(self.hinst, app_icon_res) as _;
            }
            if hicon_big.is_null() {
                hicon_big = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) as _;
            }
            let mut hicon_small =
                LoadImageW(self.hinst, app_icon_res, IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR);
            if hicon_small.is_null() {
                hicon_small = hicon_big;
            }
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(Self::wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: self.hinst,
                hIcon: hicon_big as _,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);

            let mut cur = POINT { x: 960, y: 540 };
            GetCursorPos(&mut cur);
            let hmon = MonitorFromPoint(cur, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            let has_mon = !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0;
            if has_mon {
                let w = mi.rcWork;
                self.win_w = self.win_w.min((w.right - w.left - 24).max(760));
                self.win_h = self.win_h.min((w.bottom - w.top - 24).max(520));
            }
            let (mut sx, mut sy) = if has_mon {
                let w = mi.rcWork;
                (
                    w.left + ((w.right - w.left - self.win_w) / 2).max(12),
                    w.top + ((w.bottom - w.top - self.win_h) / 2).max(12),
                )
            } else {
                (200, 120)
            };

            let title = wide_null("Antigravity Pet Studio");
            self.hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP
                    | WS_CAPTION
                    | WS_THICKFRAME
                    | WS_MINIMIZEBOX
                    | WS_SYSMENU
                    | WS_CLIPCHILDREN,
                sx,
                sy,
                self.win_w,
                self.win_h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self.hinst,
                self as *mut Self as *mut _,
            );
            if !hicon_big.is_null() {
                SendMessageW(self.hwnd, WM_SETICON, ICON_BIG as usize, hicon_big as isize);
            }
            if !hicon_small.is_null() {
                SendMessageW(
                    self.hwnd,
                    WM_SETICON,
                    ICON_SMALL as usize,
                    hicon_small as isize,
                );
            }
            let init_scale = window_dpi_scale(self.hwnd);
            self.os_dpi_scale = init_scale;
            if init_scale != self.dpi_scale {
                self.dpi_scale = init_scale;
                self.rebuild_fonts();
                let mut nw = init_scale.dp(DEFAULT_STUDIO_W);
                let mut nh = init_scale.dp(DEFAULT_STUDIO_H);
                if has_mon {
                    let w = mi.rcWork;
                    nw = nw.min((w.right - w.left - 24).max(760));
                    nh = nh.min((w.bottom - w.top - 24).max(520));
                    sx = w.left + ((w.right - w.left - nw) / 2).max(12);
                    sy = w.top + ((w.bottom - w.top - nh) / 2).max(12);
                }
                self.win_w = nw;
                self.win_h = nh;
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    sx,
                    sy,
                    self.win_w,
                    self.win_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            self.sync_effective_scale();
            self.restore_rc = RECT {
                left: sx,
                top: sy,
                right: sx + self.win_w,
                bottom: sy + self.win_h,
            };
            let layouts = self.layouts();
            let cat_l = layouts.catalog;
            let ast_l = layouts.assistant;
            let ws_l = layouts.workspaces;
            self.edit_search = self.spawn_edit(cat_l.search_edit, 0);
            self.edit_gemini = self.spawn_edit(ast_l.gemini_edit, 1);
            self.edit_note = self.spawn_edit(ast_l.note_edit, 2);
            self.edit_ws_name = self.spawn_edit(ws_l.name_edit, 3);
            self.edit_user_title = self.spawn_edit(RectI::new(0, 0, 10, 10), 4);
            self.refresh_theme_resources();
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            self.sync_user_title_edit();
            self.sync_child_edits();
        }
    }

    pub(in crate::ui::studio) unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = &*(lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return 1;
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let this = &mut *ptr;

        match msg {
            WM_NCCALCSIZE => {
                if wparam != 0 && IsZoomed(hwnd) != 0 {
                    let p = &mut *(lparam as *mut NCCALCSIZE_PARAMS);
                    let pad = GetSystemMetrics(SM_CXPADDEDBORDER);
                    let fx = GetSystemMetrics(SM_CXSIZEFRAME) + pad;
                    let fy = GetSystemMetrics(SM_CYSIZEFRAME) + pad;
                    p.rgrc[0].left += fx;
                    p.rgrc[0].top += fy;
                    p.rgrc[0].right -= fx;
                    p.rgrc[0].bottom -= fy;
                }
                0
            }
            WM_NCACTIVATE => {
                this.invalidate();
                1
            }
            WM_NCHITTEST => {
                if !this.maximized {
                    let sx = (lparam & 0xFFFF) as i16 as i32;
                    let sy = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                    let mut wr: RECT = std::mem::zeroed();
                    if GetWindowRect(hwnd, &mut wr) != 0 {
                        let border = this.dpi_scale.dp(6).max(4);
                        let left = sx < wr.left + border;
                        let right = sx >= wr.right - border;
                        let top = sy < wr.top + border;
                        let bottom = sy >= wr.bottom - border;
                        let ht = match (left, right, top, bottom) {
                            (true, _, true, _) => HTTOPLEFT,
                            (_, true, true, _) => HTTOPRIGHT,
                            (true, _, _, true) => HTBOTTOMLEFT,
                            (_, true, _, true) => HTBOTTOMRIGHT,
                            (true, _, _, _) => HTLEFT,
                            (_, true, _, _) => HTRIGHT,
                            (_, _, true, _) => HTTOP,
                            (_, _, _, true) => HTBOTTOM,
                            _ => HTCLIENT,
                        };
                        return ht as LRESULT;
                    }
                }
                HTCLIENT as LRESULT
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lparam as *mut MINMAXINFO);
                mmi.ptMinTrackSize.x = this.os_dpi_scale.dp(960);
                mmi.ptMinTrackSize.y = this.os_dpi_scale.dp(620);
                0
            }
            WM_SETTINGCHANGE => {
                this.os_dark_mode = crate::platform::gfx::backdrop::BackdropKind::is_windows_dark_mode();
                this.backdrop = apply_studio_backdrop(hwnd, this.palette().is_dark());
                this.refresh_theme_resources();
                this.anim_refresh_reduced_motion();
                if !this.anim_is_active() {
                    this.stop_anim_timer();
                }
                this.invalidate();
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                if !this.visible {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    BeginPaint(hwnd, &mut ps);
                    EndPaint(hwnd, &ps);
                    return 0;
                }
                this.ensure_surface_buffers();
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let rc_paint = RectI::new(
                    ps.rcPaint.left,
                    ps.rcPaint.top,
                    (ps.rcPaint.right - ps.rcPaint.left).max(0),
                    (ps.rcPaint.bottom - ps.rcPaint.top).max(0),
                );
                let paint_clamped = super::super::layout::clamp_rect_to_viewport(
                    rc_paint,
                    this.win_w,
                    this.win_h,
                );
                let only_preview = this.has_full_frame
                    && !this.full_dirty
                    && !this.layout_cache.has_dirty_rect()
                    && this.preview_dirty
                    && this.tab == StudioTab::Catalog
                    && !this.has_active_overlay_popover();
                if only_preview {
                    let box_r = this.render_preview_only();
                    this.preview_dirty = false;
                    let prc = ps.rcPaint;
                    let inside_box = prc.left >= box_r.x
                        && prc.top >= box_r.y
                        && prc.right <= box_r.x + box_r.w
                        && prc.bottom <= box_r.y + box_r.h;
                    if inside_box {
                        BitBlt(hdc, box_r.x, box_r.y, box_r.w, box_r.h, this.surf.hdc, box_r.x, box_r.y, SRCCOPY);
                    } else {
                        BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                    }
                } else if !this.full_dirty && !this.layout_cache.has_dirty_rect() && !this.preview_dirty && this.has_full_frame {
                    if let Some(r) = paint_clamped {
                        BitBlt(hdc, r.x, r.y, r.w, r.h, this.surf.hdc, r.x, r.y, SRCCOPY);
                    } else {
                        BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                    }
                } else if !this.full_dirty && this.layout_cache.has_dirty_rect() && this.has_full_frame {
                    let effective = this.layout_cache.resolve_effective_dirty(
                        paint_clamped,
                        this.win_w,
                        this.win_h,
                    );
                    this.preserve_zones_on_partial = effective.is_some();
                    this.render_canvas_no_present();
                    this.preserve_zones_on_partial = false;
                    this.surf.present_rgba_dirty(&this.canvas, effective);
                    this.preview_dirty = false;
                    if let Some(r) = effective {
                        BitBlt(hdc, r.x, r.y, r.w, r.h, this.surf.hdc, r.x, r.y, SRCCOPY);
                    } else {
                        BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                    }
                } else {
                    this.layout_cache.clear_dirty_rect();
                    this.render_canvas();
                    this.full_dirty = false;
                    this.preview_dirty = false;
                    this.has_full_frame = true;
                    BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_SIZE => {
                if wparam == SIZE_MINIMIZED as usize {
                    this.stop_anim_timer();
                    this.anim_snap_all();
                    return 0;
                }
                let (nw, nh) = (
                    (lparam & 0xFFFF) as i16 as i32,
                    ((lparam >> 16) & 0xFFFF) as i16 as i32,
                );
                if nw > 0 && nh > 0 {
                    let bp = this.os_dpi_scale.dp(super::super::layout::SIDEBAR_AUTO_COMPACT_W_DP);
                    let was_narrow = this.win_w < bp;
                    let is_narrow = nw < bp;
                    if is_narrow != was_narrow {
                        this.sidebar_auto_collapsed = is_narrow && !this.settings.sidebar_collapsed;
                        this.anim_set_sidebar_expanded(!this.is_sidebar_collapsed());
                        this.ensure_anim_timer();
                    }
                    this.resize_buffers(nw, nh);
                    this.sync_effective_scale();
                }
                0
            }
            WM_EXITSIZEMOVE => {
                this.shrink_buffers_if_excess();
                0
            }
            WM_DPICHANGED => {
                let new_scale = window_dpi_scale(hwnd);
                if new_scale != this.os_dpi_scale {
                    this.os_dpi_scale = new_scale;
                    this.dpi_scale = new_scale;
                    this.rebuild_fonts();
                    this.tmask.clear_cache();
                this.text_cache.borrow_mut().clear();
                    this.anim_snap_all();
                    let sug = &*(lparam as *const RECT);
                    let nw = (sug.right - sug.left).max(new_scale.dp(960));
                    let nh = (sug.bottom - sug.top).max(new_scale.dp(620));
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        sug.left,
                        sug.top,
                        nw,
                        nh,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    this.resize_buffers(nw, nh);
                    this.sync_effective_scale();
                    this.invalidate();
                }
                0
            }
            WM_LBUTTONDBLCLK => {
                this.handle_double_click(
                    (lparam & 0xFFFF) as i16 as i32,
                    ((lparam >> 16) & 0xFFFF) as i16 as i32,
                );
                0
            }
            WM_KEYDOWN => {
                if this.handle_shortcut_key(wparam) {
                    0
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_CHAR => {
                let ws_rename_handled = if this.tab == StudioTab::Workspaces && this.ws_renaming_id.is_some() {
                    if let Some(ch) = char::from_u32(wparam as u32) {
                        if ch >= ' ' && !ch.is_control() && this.ws_rename_buf.chars().count() < 80 {
                            this.ws_rename_buf.push(ch);
                            this.invalidate();
                        }
                    }
                    true
                } else {
                    false
                };
                let handled = (matches!(this.overlay.active, super::super::widgets::overlay_state::ActiveOverlay::CmdPalette) && this.handle_palette_char(wparam as u32)) || (matches!(this.overlay.active, super::super::widgets::overlay_state::ActiveOverlay::CompanionPicker { .. }) && this.handle_companion_picker_char(wparam as u32))
                    || (this.tab == StudioTab::System
                        && this.sys_tab.editing_field.is_some()
                        && this.handle_sys_numeric_char(wparam as u32))
                    || ws_rename_handled;
                if handled {
                    0
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_CTLCOLOREDIT => {
                let pal = this.palette();
                SetTextColor(wparam as HDC, pal.edit_fg_colorref());
                SetBkColor(wparam as HDC, pal.edit_bg_colorref());
                this.edit_brush as LRESULT
            }
            WM_TIMER => {
                if wparam == TIMER_STUDIO_ANIM {
                    this.handle_anim_timer();
                } else {
                    this.handle_preview_timer(wparam);
                }
                0
            }
            WM_MOUSEMOVE => {
                this.handle_mouse_move(hwnd, lparam);
                0
            }
            WM_LBUTTONDOWN => {
                this.handle_click(
                    (lparam & 0xFFFF) as i16 as i32,
                    ((lparam >> 16) & 0xFFFF) as i16 as i32,
                );
                0
            }
            WM_LBUTTONUP => {
                if this.dragging || this.scroll_drag.is_some() {
                    this.dragging = false;
                    this.scroll_drag = None;
                    ReleaseCapture();
                    this.invalidate();
                }
                0
            }
            WM_MOUSEWHEEL => {
                this.handle_mouse_wheel(hwnd, wparam);
                0
            }
            WM_RBUTTONUP => {
                this.handle_right_click(
                    (lparam & 0xFFFF) as i16 as i32,
                    ((lparam >> 16) & 0xFFFF) as i16 as i32,
                );
                0
            }
            WM_APP_SEARCH_CHG => {
                if wparam == 1 {
                    this.sync_child_edits();
                    this.invalidate();
                } else {
                    this.handle_search_changed();
                }
                0
            }
            WM_APP_EDIT_ENTER => {
                this.handle_edit_enter(wparam);
                0
            }
            WM_APP_EDIT_ESC => {
                let _ = this.handle_shortcut_key(0x1B);
                0
            }
            WM_APP_EDIT_FOCUS => {
                let kind = lparam as u8;
                if wparam != 0 {
                    this.focused_edit = Some(kind);
                } else if this.focused_edit == Some(kind) {
                    this.focused_edit = None;
                }
                this.sync_child_edits();
                this.invalidate();
                0
            }
            WM_APP_THUMB_READY => {
                if this.tab == StudioTab::Catalog {
                    this.thumb_cache.retain(|_, v| v.is_some());
                    this.thumb_cache_bytes = StudioWindow::recompute_thumb_bytes(
                        &this.thumb_cache,
                        &mut this.thumb_cache_order,
                    );
                    this.invalidate();
                } else {
                    this.pending_chibi.clear();
                }
                0
            }
            WM_APP_MODELS_READY => {
                this.handle_models_ready();
                0
            }
            WM_CLOSE => {
                this.dispatch_cmd(HitCmd::Close);
                0
            }
            WM_DESTROY => {
                KillTimer(hwnd, TIMER_PREVIEW);
                this.anim_reset_on_close(hwnd);
                this.tmask.clear_cache();
                this.text_cache.borrow_mut().clear();
                this.hwnd = std::ptr::null_mut();
                this.visible = false;
                crate::platform::sys::activity::app_activity().set_studio_open(false);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}