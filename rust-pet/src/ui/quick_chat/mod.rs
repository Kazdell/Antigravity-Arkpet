mod input;
mod render;
mod stream;

use std::collections::VecDeque;

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect, SetBkColor,
    SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::Controls::WC_EDITW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetWindowLongPtrW,
    LoadCursorW, MoveWindow, RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_WANTRETURN, GWLP_USERDATA, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, WM_CAPTURECHANGED, WM_CLOSE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCREATE, WM_NCHITTEST, WM_PAINT, WNDCLASSW, WS_CHILD, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE, WS_VSCROLL,
};

pub use crate::bridges::agy_stream::*;
use crate::core::settings::{ChatFeedMsg, ConversationItem, PetSettings, SnapshotMetrics};
use crate::engine::physics::query_screen_metrics;
use crate::platform::gfx::{make_font, wide_null, DibSurface, GdiTextMask};
use crate::platform::sys::{discover_skills, install_edit_subclass};
use input::{
    edit_subclass_proc, EditSubclassState, WM_APP_EDIT_CHANGED, WM_APP_EDIT_ESC,
    WM_APP_EDIT_NAV, WM_APP_EDIT_SUBMIT, WM_APP_EDIT_TAB,
};
use render::HitRects;

pub(super) const DRAWER_W: i32 = 414;
pub(super) const DRAWER_H: i32 = 520;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTargetMode {
    PetChat,
    AntigravityCode,
    GeminiApp,
}

#[derive(Debug, Clone)]
pub enum QuickChatAction {
    SendPrompt { mode: ChatTargetMode, prompt: String },
    SendToAgy { prompt: String, conversation_id: String },
    HandoffGemini { prompt: String },
    LocalCommand { raw: String },
    SaveLastNote(String),
    PickAttachment,
    Moved { x: i32, y: i32 },
    ResetPosition,
    Closed,
}

pub(super) struct DragState {
    start_cursor: (i32, i32),
    start_win: (i32, i32),
    cur_win: (i32, i32),
    moved: bool,
}

fn clamp_drawer_pos(x: i32, y: i32) -> (i32, i32) {
    let scr = query_screen_metrics(x + DRAWER_W / 2, y + DRAWER_H / 2, true);
    let max_x = (scr.work_right - DRAWER_W - 8).max(scr.work_left + 8);
    let max_y = (scr.work_bottom - DRAWER_H - 8).max(scr.work_top + 8);
    (
        x.clamp(scr.work_left + 8, max_x),
        y.clamp(scr.work_top + 8, max_y),
    )
}

pub(crate) fn compute_drawer_pos(
    anchor: (i32, i32, i32, i32),
    saved: Option<(i32, i32)>,
) -> (i32, i32) {
    if let Some((sx, sy)) = saved {
        return clamp_drawer_pos(sx, sy);
    }
    let (ax, ay, aw, ah) = anchor;
    let scr = query_screen_metrics(ax + aw / 2, ay + ah / 2, true);
    let x_left = ax - DRAWER_W - 8;
    let x_right = ax + aw + 8;
    let max_x = (scr.work_right - DRAWER_W - 8).max(scr.work_left + 8);
    let x = if x_left < scr.work_left + 8 { x_right } else { x_left }.clamp(scr.work_left + 8, max_x);
    let max_y = (scr.work_bottom - DRAWER_H - 8).max(scr.work_top + 8);
    let y = (ay + (ah - DRAWER_H) / 2).clamp(scr.work_top + 8, max_y);
    (x, y)
}

pub struct QuickChatWindow {
    hinstance: HINSTANCE,
    owner: HWND,
    hwnd: HWND,
    pub(super) edit_hwnd: HWND,
    edit_bg_brush: HBRUSH,
    pub(super) font_title: HFONT,
    pub(super) font_body: HFONT,
    pub(super) font_small: HFONT,
    font_edit: HFONT,
    pub(super) surface: DibSurface,
    pub(super) scratch: GdiTextMask,
    pub(super) rgba: Vec<u8>,
    pub(super) visible: bool,
    pub(super) mode: ChatTargetMode,
    pub(super) mode_user_locked: bool,
    pub(super) lang: String,
    pub(super) cwd: String,
    pub(super) active_conv_id: String,
    pub(super) selected_conv_id: String,
    pub(super) recent_conversations: Vec<ConversationItem>,
    pub(super) pet_messages: Vec<ChatFeedMsg>,
    pub(super) agy_messages: Vec<ChatFeedMsg>,
    pub(super) pet_pending_reply: bool,
    pub(super) attached_files: Vec<String>,
    pub(super) skills: Vec<(String, String)>,
    pub(super) filtered_skills: Vec<(String, String)>,
    pub(super) skill_sel: usize,
    pub(super) slash_open: bool,
    pub(super) busy: bool,
    pub(super) has_local_feed: bool,
    pub(super) status_text: String,
    pub(super) feed_scroll: i32,
    pub(super) hover_pt: (i32, i32),
    pub(super) last_hover_sig: Option<(i32, i32, i32, i32)>,
    win_pos: (i32, i32),
    saved_pos: Option<(i32, i32)>,
    last_anchor: (i32, i32, i32, i32),
    pub(super) drag: Option<DragState>,
    pub(super) actions: VecDeque<QuickChatAction>,
    rects: HitRects,
}

impl QuickChatWindow {
    pub fn new(hinstance: HINSTANCE, owner: HWND) -> Self {
        Self {
            hinstance,
            owner,
            hwnd: std::ptr::null_mut(),
            edit_hwnd: std::ptr::null_mut(),
            edit_bg_brush: unsafe { CreateSolidBrush(0x001C_120E as COLORREF) },
            font_title: make_font(13, true),
            font_body: make_font(12, false),
            font_small: make_font(11, true),
            font_edit: make_font(14, false),
            surface: DibSurface::new(DRAWER_W, DRAWER_H),
            scratch: GdiTextMask::new(400, 40),
            rgba: vec![0u8; (DRAWER_W * DRAWER_H * 4) as usize],
            visible: false,
            mode: ChatTargetMode::PetChat,
            mode_user_locked: false,
            lang: "vi".to_string(),
            cwd: String::new(),
            active_conv_id: String::new(),
            selected_conv_id: "__auto__".to_string(),
            recent_conversations: Vec::new(),
            pet_messages: Vec::new(),
            agy_messages: Vec::new(),
            pet_pending_reply: false,
            attached_files: Vec::new(),
            skills: discover_skills(""),
            filtered_skills: Vec::new(),
            skill_sel: 0,
            slash_open: false,
            busy: false,
            has_local_feed: false,
            status_text: "Trả lời ngay trong khung · WinHTTP".to_string(),
            feed_scroll: 0,
            hover_pt: (-1, -1),
            last_hover_sig: None,
            win_pos: (100, 100),
            saved_pos: None,
            last_anchor: (100, 100, 152, 152),
            drag: None,
            actions: VecDeque::new(),
            rects: HitRects::default(),
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    fn ensure_window(&mut self) {
        if !self.hwnd.is_null() {
            return;
        }
        unsafe {
            let cls = wide_null("AntigravityQuickChatClass");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(Self::wnd_proc),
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
            let title = wide_null("Antigravity Quick Chat");
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                100,
                100,
                DRAWER_W,
                DRAWER_H,
                self.owner,
                std::ptr::null_mut(),
                self.hinstance,
                self as *mut Self as *mut std::ffi::c_void,
            );
            self.hwnd = hwnd;
            let pref: u32 = 2;
            let _ = DwmSetWindowAttribute(hwnd, 33, &pref as *const u32 as *const std::ffi::c_void, 4);

            let empty = wide_null("");
            let style = WS_CHILD
                | WS_VISIBLE
                | WS_VSCROLL
                | (ES_MULTILINE as u32)
                | (ES_AUTOVSCROLL as u32)
                | (ES_WANTRETURN as u32);
            let edit_hwnd = CreateWindowExW(
                0,
                WC_EDITW,
                empty.as_ptr(),
                style,
                14,
                396,
                DRAWER_W - 28,
                72,
                hwnd,
                std::ptr::null_mut(),
                self.hinstance,
                std::ptr::null(),
            );
            self.edit_hwnd = edit_hwnd;
            SendMessageW(edit_hwnd, 0x0030, self.font_edit as WPARAM, 1);

            install_edit_subclass(edit_hwnd, Some(edit_subclass_proc), |orig_proc| {
                EditSubclassState {
                    orig_proc,
                    parent_hwnd: hwnd,
                    slash_open: false,
                }
            });
        }
    }

    pub fn open_near(
        &mut self,
        anchor: (i32, i32, i32, i32),
        lang: &str,
        snap: &SnapshotMetrics,
        settings: &PetSettings,
        prefill: Option<&str>,
    ) {
        self.ensure_window();
        self.sync_snapshot(snap, settings, lang);
        self.last_anchor = anchor;
        self.saved_pos = settings.quick_chat_x.zip(settings.quick_chat_y);
        let (x, y) = compute_drawer_pos(anchor, self.saved_pos);
        self.win_pos = (x, y);
        self.drag = None;
        if let Some(txt) = prefill {
            self.set_edit_text(txt);
        }
        unsafe {
            let topmost = if settings.always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
            SetWindowPos(self.hwnd, topmost, x, y, DRAWER_W, DRAWER_H, SWP_NOACTIVATE);
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
            SetFocus(self.edit_hwnd);
        }
        self.visible = true;
        self.layout_and_repaint();
    }

    pub fn close(&mut self) {
        if !self.hwnd.is_null() && self.visible {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
        self.visible = false;
        self.actions.push_back(QuickChatAction::Closed);
    }

    pub fn poll_actions(&mut self) -> Vec<QuickChatAction> {
        self.actions.drain(..).collect()
    }

    pub(super) fn layout_and_repaint(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let edit_h = if self.slash_open { 64 } else { 78 };
        let edit_y = DRAWER_H - 44 - edit_h - 6;
        if !self.edit_hwnd.is_null() {
            unsafe { MoveWindow(self.edit_hwnd, 16, edit_y, DRAWER_W - 32, edit_h, 1) };
        }
        unsafe { InvalidateRect(self.hwnd, std::ptr::null(), 0) };
    }

    pub(super) fn begin_drag(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let mut pt = POINT { x: 0, y: 0 };
        unsafe {
            GetCursorPos(&mut pt);
            SetCapture(self.hwnd);
        }
        self.drag = Some(DragState {
            start_cursor: (pt.x, pt.y),
            start_win: self.win_pos,
            cur_win: self.win_pos,
            moved: false,
        });
    }

    pub(super) fn update_drag(&mut self) {
        let Some(d) = self.drag.as_mut() else {
            return;
        };
        let mut pt = POINT { x: 0, y: 0 };
        unsafe { GetCursorPos(&mut pt) };
        let nx = d.start_win.0 + (pt.x - d.start_cursor.0);
        let ny = d.start_win.1 + (pt.y - d.start_cursor.1);
        let (cx, cy) = clamp_drawer_pos(nx, ny);
        if cx != d.cur_win.0 || cy != d.cur_win.1 {
            d.cur_win = (cx, cy);
            d.moved = d.moved || cx != d.start_win.0 || cy != d.start_win.1;
            self.win_pos = (cx, cy);
            unsafe {
                SetWindowPos(self.hwnd, std::ptr::null_mut(), cx, cy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    fn end_drag(&mut self, release_capture: bool) {
        let Some(d) = self.drag.take() else {
            return;
        };
        if release_capture {
            unsafe { ReleaseCapture() };
        }
        if !self.edit_hwnd.is_null() && self.visible {
            unsafe { SetFocus(self.edit_hwnd) };
        }
        if d.moved {
            self.saved_pos = Some(d.cur_win);
            self.win_pos = d.cur_win;
            self.actions.push_back(QuickChatAction::Moved {
                x: d.cur_win.0,
                y: d.cur_win.1,
            });
        }
    }

    pub(super) fn reset_position_to_anchor(&mut self) {
        self.saved_pos = None;
        let (x, y) = compute_drawer_pos(self.last_anchor, None);
        self.win_pos = (x, y);
        if !self.hwnd.is_null() {
            unsafe {
                SetWindowPos(self.hwnd, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        self.status_text = self.tr("↺ Đã đặt lại vị trí cạnh pet", "↺ Reset position near pet", "↺ 已重置位置到宠物旁").to_string();
        self.actions.push_back(QuickChatAction::ResetPosition);
        self.layout_and_repaint();
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return 1;
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let this = &mut *ptr;
        match msg {
            WM_PAINT => {
                this.render_canvas();
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                BitBlt(hdc, 0, 0, DRAWER_W, DRAWER_H, this.surface.hdc, 0, 0, SRCCOPY);
                EndPaint(hwnd, &ps);
                0
            }
            WM_CTLCOLOREDIT => {
                let hdc = wparam as HDC;
                SetTextColor(hdc, 0x00FC_F6F3);
                SetBkColor(hdc, 0x001C_120E);
                this.edit_bg_brush as LRESULT
            }
            WM_MOUSEMOVE => { this.handle_mouse_move(hwnd, lparam); 0 }
            WM_LBUTTONDOWN => {
                this.handle_click((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
                0
            }
            WM_LBUTTONUP => { this.end_drag(true); 0 }
            WM_CAPTURECHANGED => { this.end_drag(false); 0 }
            WM_LBUTTONDBLCLK => { this.handle_dblclk(lparam); 0 }
            WM_MOUSEWHEEL => {
                let delta = ((wparam >> 16) as i16) as i32;
                this.feed_scroll = (this.feed_scroll - delta / 4).clamp(0, 600);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                0
            }
            WM_APP_EDIT_SUBMIT => { this.submit_prompt(); 0 }
            WM_APP_EDIT_ESC => { this.handle_edit_esc(wparam); 0 }
            WM_APP_EDIT_TAB => { this.accept_selected_skill(); 0 }
            WM_APP_EDIT_NAV => { this.handle_edit_nav(wparam); 0 }
            WM_APP_EDIT_CHANGED => {
                this.update_slash_autocomplete();
                this.layout_and_repaint();
                0
            }
            WM_NCHITTEST => {
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => { this.close(); 0 }
            WM_DESTROY => {
                this.hwnd = std::ptr::null_mut();
                this.visible = false;
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

impl Drop for QuickChatWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            for f in [self.font_title, self.font_body, self.font_small, self.font_edit] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
            if !self.edit_bg_brush.is_null() {
                DeleteObject(self.edit_bg_brush as _);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_drawer_pos_uses_saved_and_clamps() {
        let anchor = (500, 400, 152, 152);
        let default_pos = compute_drawer_pos(anchor, None);
        assert_ne!(default_pos, (180, 120));

        let saved_pos = compute_drawer_pos(anchor, Some((180, 120)));
        assert_eq!(saved_pos, (180, 120));

        let clamped = compute_drawer_pos(anchor, Some((-9999, -9999)));
        let scr = query_screen_metrics(-9999 + DRAWER_W / 2, -9999 + DRAWER_H / 2, true);
        assert_eq!(clamped, (scr.work_left + 8, scr.work_top + 8));
    }
}
