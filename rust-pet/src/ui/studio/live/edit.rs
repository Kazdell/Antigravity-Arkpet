use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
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

use super::super::{StudioWindow, WM_APP_EDIT_ENTER, WM_APP_EDIT_ESC, WM_APP_SEARCH_CHG};

struct EditHookState {
    orig_proc: WNDPROC,
    parent: HWND,
    kind: u8,
}

unsafe fn handle_edit_key(st: &EditHookState, msg: u32, wparam: WPARAM) -> Option<LRESULT> {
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
            InvalidateRect(st.parent, std::ptr::null(), 0);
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
    if let Some(handled) = handle_edit_key(st, msg, wparam) {
        return handled;
    }
    let res = call_orig_wnd_proc(orig, hwnd, msg, wparam, lparam);
    if msg == WM_CHAR {
        if st.kind == 0 {
            PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
        } else if st.kind == 1 || st.kind == 2 {
            InvalidateRect(st.parent, std::ptr::null(), 0);
        }
    } else if msg == WM_SETFOCUS || msg == WM_KILLFOCUS {
        let studio_ptr = GetWindowLongPtrW(st.parent, GWLP_USERDATA) as *mut StudioWindow;
        if !studio_ptr.is_null() {
            let studio = &mut *studio_ptr;
            if msg == WM_SETFOCUS {
                studio.focused_edit = Some(st.kind);
            } else if studio.focused_edit == Some(st.kind) {
                studio.focused_edit = None;
            }
        }
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 1, 0);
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
