use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{InvalidateRect, MapWindowPoints};
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows_sys::Win32::UI::Controls::WC_EDITW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, PostMessageW, SendMessageW,
    SetLayeredWindowAttributes, ES_AUTOHSCROLL, GWLP_USERDATA, LWA_ALPHA, WM_CHAR, WM_DESTROY,
    WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_SETFOCUS, WNDPROC, WS_CHILD, WS_EX_LAYERED, WS_VISIBLE,
};

use crate::platform::gfx::{wide_null, RectI};
use crate::platform::sys::{
    call_orig_wnd_proc, install_edit_subclass, restore_and_drop_edit_subclass,
};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW, SetWindowTextW, ShowWindow, SetWindowPos, SW_HIDE, SW_SHOW, SWP_NOZORDER, SWP_NOACTIVATE};
use crate::ui::studio::{StudioTab, StudioWindow, WM_APP_EDIT_ENTER, WM_APP_EDIT_ESC, WM_APP_EDIT_FOCUS, WM_APP_SEARCH_CHG};

struct EditHookState {
    orig_proc: WNDPROC,
    parent: HWND,
    kind: u8,
}

/// P4-03: Invalidate only the edit widget's bounding rect (+6px focus ring padding) in parent client coords.
unsafe fn invalidate_edit_region(hwnd: HWND, parent: HWND) {
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    if GetWindowRect(hwnd, &mut rc) != 0 {
        let mut pts = [
            POINT { x: rc.left, y: rc.top },
            POINT { x: rc.right, y: rc.bottom },
        ];
        MapWindowPoints(std::ptr::null_mut(), parent, pts.as_mut_ptr(), 2);
        let dirty = RECT {
            left: (pts[0].x - 6).max(0),
            top: (pts[0].y - 6).max(0),
            right: pts[1].x + 6,
            bottom: pts[1].y + 6,
        };
        InvalidateRect(parent, &dirty, 0);
    } else {
        InvalidateRect(parent, std::ptr::null(), 0);
    }
}

unsafe fn handle_edit_key(hwnd: HWND, st: &EditHookState, msg: u32, wparam: WPARAM) -> Option<LRESULT> {
    let is_enter_or_esc = wparam == 0x0D || wparam == 0x1B;
    if msg == WM_KEYDOWN && is_enter_or_esc {
        let (app_msg, wp) = if wparam == 0x0D {
            (WM_APP_EDIT_ENTER, st.kind as WPARAM)
        } else {
            (WM_APP_EDIT_ESC, 0)
        };
        PostMessageW(st.parent, app_msg, wp, 0);
        return Some(0);
    }
    if msg == WM_CHAR && is_enter_or_esc {
        return Some(0);
    }
    if msg == WM_KEYUP {
        if st.kind == 0 {
            PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
        } else if st.kind == 1 || st.kind == 2 {
            invalidate_edit_region(hwnd, st.parent);
        }
    }
    None
}

unsafe extern "system" fn edit_sub_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditHookState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &*ptr;
    let orig = st.orig_proc;
    if msg == WM_DESTROY {
        return restore_and_drop_edit_subclass(hwnd, msg, wparam, lparam, ptr, orig);
    }
    if let Some(handled) = handle_edit_key(hwnd, st, msg, wparam) {
        return handled;
    }
    let res = call_orig_wnd_proc(orig, hwnd, msg, wparam, lparam);
    if msg == WM_CHAR {
        if st.kind == 0 {
            PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
        } else if st.kind == 1 || st.kind == 2 {
            invalidate_edit_region(hwnd, st.parent);
        }
    } else if msg == WM_SETFOCUS || msg == WM_KILLFOCUS {
        PostMessageW(st.parent, WM_APP_EDIT_FOCUS, if msg == WM_SETFOCUS { 1 } else { 0 }, st.kind as LPARAM);
    }
    res
}

impl StudioWindow {
    pub(in crate::ui::studio) unsafe fn spawn_edit(&self, r: RectI, kind: u8) -> HWND {
        let empty = wide_null("");
        let eh = CreateWindowExW(
            WS_EX_LAYERED,
            WC_EDITW,
            empty.as_ptr(),
            WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL as u32),
            r.x,
            r.y,
            r.w,
            r.h,
            self.hwnd,
            std::ptr::null_mut(),
            self.hinst,
            std::ptr::null(),
        );
        if !eh.is_null() {
            SetLayeredWindowAttributes(eh, 0, 255, LWA_ALPHA);
        }
        SendMessageW(eh, 0x0030, self.font_body as WPARAM, 1);
        let parent = self.hwnd;
        install_edit_subclass(eh, Some(edit_sub_proc), move |orig_proc| EditHookState {
            orig_proc,
            parent,
            kind,
        });
        eh
    }
}

impl StudioWindow {
    pub(in crate::ui::studio) fn sync_child_edits(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let layouts = self.layouts();
        let cat_l = layouts.catalog;
        let ast_l = layouts.assistant;
        let ws_l = layouts.workspaces;
        let (_, ut_edit_r, _, _, ut_in_view) = self.settings_user_title_rects();
        unsafe {
            let focused = GetFocus();
            for (eh, r, on_tab) in [
                (self.edit_user_title, ut_edit_r, self.tab == StudioTab::Settings && ut_in_view),
                (self.edit_search, cat_l.search_edit, self.tab == StudioTab::Catalog),
                (self.edit_gemini, ast_l.gemini_edit, self.tab == StudioTab::Assistant),
                (self.edit_note, ast_l.note_edit, self.tab == StudioTab::Assistant),
                (self.edit_ws_name, ws_l.name_edit, self.tab == StudioTab::Workspaces),
            ] {
                if !eh.is_null() {
                    SetWindowPos(eh, std::ptr::null_mut(), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_NOZORDER);
                    let show = on_tab && (focused == eh || GetWindowTextLengthW(eh) > 0);
                    ShowWindow(eh, if show { SW_SHOW } else { SW_HIDE });
                }
            }
        }
    }
    pub(in crate::ui::studio) fn edit_has_text(&self, kind: u8) -> bool {
        let eh = match kind {
            1 => self.edit_gemini,
            2 => self.edit_note,
            3 => self.edit_ws_name,
            4 => self.edit_user_title,
            _ => self.edit_search,
        };
        !eh.is_null() && unsafe { GetFocus() == eh || GetWindowTextLengthW(eh) > 0 }
    }
    pub(in crate::ui::studio) fn sync_user_title_edit(&mut self) {
        let eh = self.edit_user_title;
        if eh.is_null() || unsafe { GetFocus() == eh } {
            return;
        }
        if self.read_edit(eh) != self.settings.user_title {
            unsafe { SetWindowTextW(eh, wide_null(&self.settings.user_title).as_ptr()) };
        }
    }
    pub(in crate::ui::studio) fn read_edit(&self, eh: HWND) -> String {
        if eh.is_null() {
            return String::new();
        }
        unsafe {
            let n = GetWindowTextLengthW(eh);
            if n <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (n as usize) + 2];
            let got = GetWindowTextW(eh, buf.as_mut_ptr(), buf.len() as i32);
            if got <= 0 {
                String::new()
            } else {
                String::from_utf16_lossy(&buf[..got as usize]).trim().to_string()
            }
        }
    }
    pub(in crate::ui::studio) fn clear_edit(&self, eh: HWND) {
        if !eh.is_null() {
            unsafe { SetWindowTextW(eh, wide_null("").as_ptr()) };
        }
    }
}