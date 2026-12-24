use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowLongPtrW, SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCCREATE,
};

use super::state::{ApprovalDecision, CardMode};
use super::ApprovalCardWindow;
use crate::platform::sys::write_clipboard_text;

impl ApprovalCardWindow {
    fn copy_active_detail(&self) {
        let Some(req) = &self.active_req else {
            return;
        };
        let d = req
            .get("detail")
            .or_else(|| req.get("target"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !d.is_empty() {
            write_clipboard_text(d);
        }
    }

    fn handle_approval_click(&mut self, x: i32, y: i32) {
        if self.rects.copy.contains(x, y) {
            self.copy_active_detail();
        } else if self.rects.allow.contains(x, y) {
            self.respond_active(ApprovalDecision::Allow, false);
        } else if self.rects.always.contains(x, y) {
            self.respond_active(ApprovalDecision::AllowAlways, false);
        } else if self.rects.deny.contains(x, y) {
            self.respond_active(ApprovalDecision::Deny, false);
        } else if self.rects.folder.w > 0 && self.rects.folder.contains(x, y) && self.active_is_mcp_readonly() {
            self.respond_active(ApprovalDecision::AllowFolder, false);
        } else if self.rects.ask.w > 0 && self.rects.ask.contains(x, y) {
            self.respond_active(ApprovalDecision::Ask, true);
        }
    }

    fn handle_waiting_click(&mut self, x: i32, y: i32) {
        if self.rects.dismiss.contains(x, y) {
            self.dismiss_waiting(false);
        } else if self.rects.focus.contains(x, y) {
            self.dismiss_waiting(true);
        }
    }

    fn handle_lbutton_down(&mut self, x: i32, y: i32) {
        if self.rects.close.contains(x, y) {
            if self.mode == CardMode::Approval {
                let dec = if self.active_is_mcp() {
                    ApprovalDecision::Deny
                } else {
                    ApprovalDecision::Ask
                };
                self.respond_active(dec, false);
            } else {
                self.dismiss_waiting(false);
            }
            return;
        }
        match self.mode {
            CardMode::Approval => self.handle_approval_click(x, y),
            CardMode::Waiting => self.handle_waiting_click(x, y),
            CardMode::Hidden => {}
        }
    }

    fn handle_key_down(&mut self, vk: u32) {
        match self.mode {
            CardMode::Approval => match vk {
                0x59 | 0x0D => self.respond_active(ApprovalDecision::Allow, false),
                0x4E => self.respond_active(ApprovalDecision::Deny, false),
                0x41 | 0x53 => {
                    self.respond_active(ApprovalDecision::AllowAlways, false);
                }
                0x46 if self.active_is_mcp_readonly() => {
                    self.respond_active(ApprovalDecision::AllowFolder, false);
                }
                0x1B => {
                    if self.active_is_mcp() {
                        self.respond_active(ApprovalDecision::Deny, false);
                    } else {
                        self.respond_active(ApprovalDecision::Ask, true);
                    }
                }
                _ => {}
            },
            CardMode::Waiting => match vk {
                0x0D => self.dismiss_waiting(true),
                0x1B => self.dismiss_waiting(false),
                _ => {}
            },
            CardMode::Hidden => {}
        }
    }

    pub(super) unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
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
            WM_MOUSEMOVE => {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                this.hover_pt = (x, y);
                0
            }
            WM_LBUTTONDOWN => {
                // Never let our own synthetic SendInput click an approval.
                if crate::platform::desktop_ctl::input::is_own_input() {
                    return 0;
                }
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                this.handle_lbutton_down(x, y);
                0
            }
            WM_KEYDOWN => {
                if crate::platform::desktop_ctl::input::is_own_input() {
                    return 0;
                }
                this.handle_key_down(wparam as u32);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
