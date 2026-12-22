use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::UI::Controls::EM_SETSEL;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, PostMessageW,
    SendMessageW, SetWindowTextW, GWLP_USERDATA, WM_CHAR, WM_DESTROY, WM_KEYDOWN, WM_KILLFOCUS,
    WM_SETFOCUS, WM_USER, WNDPROC,
};

use crate::platform::gfx::wide_null;
use crate::platform::sys::{
    call_orig_wnd_proc, read_clipboard_text,
    restore_and_drop_edit_subclass, wake_or_focus_antigravity,
};

use super::{ChatTargetMode, QuickChatAction, QuickChatWindow};

pub(super) const WM_APP_EDIT_SUBMIT: u32 = WM_USER + 101;
pub(super) const WM_APP_EDIT_ESC: u32 = WM_USER + 102;
pub(super) const WM_APP_EDIT_TAB: u32 = WM_USER + 103;
pub(super) const WM_APP_EDIT_NAV: u32 = WM_USER + 104;
pub(super) const WM_APP_EDIT_CHANGED: u32 = WM_USER + 105;
pub(super) const WM_APP_EDIT_FOCUS: u32 = WM_USER + 106;

pub(super) struct EditSubclassState {
    pub orig_proc: WNDPROC,
    pub parent_hwnd: HWND,
    pub slash_open: bool,
}

fn is_local_command(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    ["/timer", "/note", "/notes", "/remind", "/reminders"]
        .iter()
        .any(|p| low == *p || low.starts_with(&format!("{p} ")))
}

fn slash_nav_message(vk: u32, shift: bool) -> Option<(u32, usize)> {
    match vk {
        0x26 => Some((WM_APP_EDIT_NAV, (-1isize) as usize)),
        0x28 => Some((WM_APP_EDIT_NAV, 1)),
        0x09 => Some((WM_APP_EDIT_TAB, 0)),
        0x0D if !shift => Some((WM_APP_EDIT_TAB, 0)),
        0x1B => Some((WM_APP_EDIT_ESC, 1)),
        _ => None,
    }
}

unsafe fn handle_edit_keydown(st: &EditSubclassState, vk: u32) -> bool {
    let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
    let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
    if st.slash_open {
        if let Some((m, wp)) = slash_nav_message(vk, shift) {
            PostMessageW(st.parent_hwnd, m, wp, 0);
            return true;
        }
    }
    if vk == 0x1B {
        PostMessageW(st.parent_hwnd, WM_APP_EDIT_ESC, 0, 0);
        return true;
    }
    if vk == 0x0D && !shift && !ctrl {
        PostMessageW(st.parent_hwnd, WM_APP_EDIT_SUBMIT, 0, 0);
        return true;
    }
    false
}

unsafe fn handle_edit_char(
    st: &EditSubclassState,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
    if (wparam == 0x0D && !shift) || wparam == 0x1B {
        return 0;
    }
    let res = call_orig_wnd_proc(st.orig_proc, hwnd, msg, wparam, lparam);
    PostMessageW(st.parent_hwnd, WM_APP_EDIT_CHANGED, 0, 0);
    res
}

pub(super) unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditSubclassState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &*ptr;
    match msg {
        WM_KEYDOWN if handle_edit_keydown(st, wparam as u32) => 0,
        WM_CHAR => handle_edit_char(st, hwnd, msg, wparam, lparam),
        WM_SETFOCUS => {
            PostMessageW(st.parent_hwnd, WM_APP_EDIT_FOCUS, 1, 0);
            call_orig_wnd_proc(st.orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_KILLFOCUS => {
            PostMessageW(st.parent_hwnd, WM_APP_EDIT_FOCUS, 0, 0);
            call_orig_wnd_proc(st.orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => restore_and_drop_edit_subclass(hwnd, msg, wparam, lparam, ptr, st.orig_proc),
        _ => call_orig_wnd_proc(st.orig_proc, hwnd, msg, wparam, lparam),
    }
}

impl QuickChatWindow {
    pub(super) fn get_edit_text(&self) -> String {
        if self.edit_hwnd.is_null() {
            return String::new();
        }
        unsafe {
            let len = GetWindowTextLengthW(self.edit_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            GetWindowTextW(self.edit_hwnd, buf.as_mut_ptr(), len + 1);
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..end])
        }
    }

    pub(super) fn set_edit_text(&self, text: &str) {
        if self.edit_hwnd.is_null() {
            return;
        }
        let w = wide_null(text);
        unsafe {
            SetWindowTextW(self.edit_hwnd, w.as_ptr());
            let len = text.encode_utf16().count();
            SendMessageW(self.edit_hwnd, EM_SETSEL, len, len as isize);
        }
    }

    pub(super) fn sync_edit_slash_flag(&self) {
        if self.edit_hwnd.is_null() {
            return;
        }
        unsafe {
            let ptr = GetWindowLongPtrW(self.edit_hwnd, GWLP_USERDATA) as *mut EditSubclassState;
            if !ptr.is_null() {
                (*ptr).slash_open = self.slash_open;
            }
        }
    }

    pub(super) fn update_slash_autocomplete(&mut self) {
        let text = self.get_edit_text();
        let trimmed = text.trim_start();
        let Some(after) = trimmed.strip_prefix('/') else {
            self.slash_open = false;
            self.filtered_skills.clear();
            self.sync_edit_slash_flag();
            return;
        };
        if after.contains(' ') {
            self.slash_open = false;
            self.filtered_skills.clear();
        } else {
            let q = after.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            let mut scored: Vec<(u8, String, String)> = self
                .skills
                .iter()
                .filter_map(|(n, d)| {
                    let (nl, dl) = (n.to_ascii_lowercase(), d.to_ascii_lowercase());
                    if q.is_empty() || nl.starts_with(&q) {
                        Some((0, n.clone(), d.clone()))
                    } else if nl.contains(&q) {
                        Some((1, n.clone(), d.clone()))
                    } else if dl.contains(&q) {
                        Some((2, n.clone(), d.clone()))
                    } else {
                        None
                    }
                })
                .collect();
            scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase())));
            self.filtered_skills = scored.into_iter().take(6).map(|(_, n, d)| (n, d)).collect();
            self.skill_sel = 0;
            self.slash_open = !self.filtered_skills.is_empty();
        }
        self.sync_edit_slash_flag();
    }

    pub(super) fn accept_selected_skill(&mut self) {
        if let Some((name, _)) = self.filtered_skills.get(self.skill_sel).cloned() {
            self.set_edit_text(&format!("/{name} "));
            self.slash_open = false;
            self.filtered_skills.clear();
            self.sync_edit_slash_flag();
            self.layout_and_repaint();
        }
    }

    pub(super) fn submit_prompt(&mut self) {
        let raw = self.get_edit_text().trim().to_string();
        if (raw.is_empty() && self.attached_files.is_empty()) || self.busy {
            return;
        }
        if is_local_command(&raw) {
            self.set_edit_text("");
            self.has_local_feed = true;
            self.slash_open = false;
            self.sync_edit_slash_flag();
            self.actions.push_back(QuickChatAction::LocalCommand { raw });
            self.layout_and_repaint();
            return;
        }
        let mut prompt = raw;
        if !self.attached_files.is_empty() {
            let refs: Vec<String> = self.attached_files.iter().map(|p| format!("- {p}")).collect();
            let body = if prompt.is_empty() {
                "Review or explain the attached file(s).".to_string()
            } else {
                prompt
            };
            prompt = format!("{body}\n\nAttached files:\n{}", refs.join("\n"));
        }
        self.set_edit_text("");
        self.attached_files.clear();
        self.slash_open = false;
        self.sync_edit_slash_flag();
        match self.mode {
            ChatTargetMode::PetChat => {
                Self::push_to_feed(&mut self.pet_messages, "user", &prompt);
                self.status_text = self.tr("Đang hỏi Pet Chat...", "Asking Pet Chat...", "正在询问 Pet Chat...").to_string();
                self.actions.push_back(QuickChatAction::SendPrompt {
                    mode: ChatTargetMode::PetChat,
                    prompt,
                });
            }
            ChatTargetMode::AntigravityCode => {
                let conv_id = match self.selected_conv_id.as_str() {
                    "__auto__" => self.active_conv_id.clone(),
                    "__new__" => String::new(),
                    other => other.to_string(),
                };
                self.has_local_feed = false;
                Self::push_to_feed(&mut self.agy_messages, "user", &prompt);
                self.status_text = self.tr("Đang gửi tới Antigravity...", "Sending to Antigravity...", "正在发送至 Antigravity...").to_string();
                self.actions.push_back(QuickChatAction::SendToAgy {
                    prompt,
                    conversation_id: conv_id,
                });
            }
        }
        self.layout_and_repaint();
    }

    pub(super) fn paste_clipboard_into_edit(&mut self) {
        let Some(clip) = read_clipboard_text() else {
            return;
        };
        let snippet: String = clip.trim().chars().take(2000).collect();
        if snippet.is_empty() {
            return;
        }
        let cur = self.get_edit_text();
        let next = if cur.trim().is_empty() {
            format!("Giải thích / xử lý giúp tôi:\n```\n{snippet}\n```")
        } else {
            format!("{cur}\n```\n{snippet}\n```")
        };
        self.set_edit_text(&next);
    }

    pub(super) fn handle_extra1_chip(&mut self) {
        match self.mode {
            ChatTargetMode::PetChat => {
                self.set_edit_text("/note ");
            }
            ChatTargetMode::AntigravityCode => {
                self.set_edit_text("/compact");
                self.submit_prompt();
            }
        }
    }

    pub(super) fn handle_extra2_chip(&mut self) {
        match self.mode {
            ChatTargetMode::PetChat => {
                self.set_edit_text("/remind 15m ");
            }
            ChatTargetMode::AntigravityCode => {
                self.set_edit_text(self.tr("Tiếp tục", "Continue", "继续"));
                self.submit_prompt();
            }
        }
    }

    pub(super) fn handle_edit_nav(&mut self, wparam: WPARAM) {
        let len = self.filtered_skills.len();
        if len == 0 {
            return;
        }
        self.skill_sel = if (wparam as isize) < 0 {
            (self.skill_sel + len - 1) % len
        } else {
            (self.skill_sel + 1) % len
        };
        self.layout_and_repaint();
    }

    pub(super) fn handle_edit_esc(&mut self, wparam: WPARAM) {
        if wparam == 1 && self.slash_open {
            self.slash_open = false;
            self.sync_edit_slash_flag();
            self.layout_and_repaint();
        } else if self.conv_open {
            self.conv_open = false;
            self.layout_and_repaint();
        } else {
            self.close();
        }
    }

    fn handle_header_click(&mut self, x: i32, y: i32) -> bool {
        if self.rects.conv.contains(x, y) {
            self.conv_open = !self.conv_open;
            if self.conv_open {
                self.slash_open = false;
                self.sync_edit_slash_flag();
            }
            self.layout_and_repaint();
            return true;
        }
        if self.rects.close.contains(x, y) {
            self.close();
            return true;
        }
        if self.rects.copy.contains(x, y) {
            self.copy_last_reply();
            return true;
        }
        if self.rects.open_ide.contains(x, y) {
            wake_or_focus_antigravity();
            return true;
        }
        if self.rects.mode_pet.contains(x, y) {
            self.switch_mode(ChatTargetMode::PetChat);
            return true;
        }
        if self.rects.mode_code.contains(x, y) {
            self.switch_mode(ChatTargetMode::AntigravityCode);
            return true;
        }
        false
    }

    fn handle_chip_click(&mut self, x: i32, y: i32) -> bool {
        if self.rects.chip_attach.contains(x, y) {
            self.actions.push_back(QuickChatAction::PickAttachment);
            return true;
        }
        if self.rects.chip_clip.contains(x, y) {
            self.paste_clipboard_into_edit();
            return true;
        }
        if self.rects.chip_clear.contains(x, y) {
            self.clear_active_feed();
            return true;
        }
        if self.rects.chip_save_note.contains(x, y) {
            self.emit_save_last_note();
            return true;
        }
        if self.rects.chip_extra1.contains(x, y) {
            self.handle_extra1_chip();
            return true;
        }
        if self.rects.chip_extra2.contains(x, y) {
            self.handle_extra2_chip();
            return true;
        }
        false
    }

    fn handle_list_click(&mut self, x: i32, y: i32) -> bool {
        if let Some(idx) = self.rects.attach_pills.iter().position(|r| r.contains(x, y)) {
            if idx < self.attached_files.len() {
                self.attached_files.remove(idx);
                self.layout_and_repaint();
            }
            return true;
        }
        if self.slash_open {
            if let Some(idx) = self.rects.skill_rows.iter().position(|r| r.contains(x, y)) {
                self.skill_sel = idx;
                self.accept_selected_skill();
                return true;
            }
        }
        false
    }

    fn select_conversation(&mut self, id: String) {
        self.conv_open = false;
        self.selected_conv_id = id.clone();
        match id.as_str() {
            "__new__" => {
                self.agy_messages.clear();
                self.has_local_feed = true;
            }
            other => {
                self.has_local_feed = false;
                let pin = if other == "__auto__" { String::new() } else { other.to_string() };
                self.actions.push_back(QuickChatAction::SelectConversation(pin));
            }
        }
        self.layout_and_repaint();
    }

    pub(super) fn handle_click(&mut self, x: i32, y: i32) {
        if self.conv_open {
            if let Some((_, id)) = self.rects.conv_rows.iter().find(|(r, _)| r.contains(x, y)).cloned() {
                self.select_conversation(id);
                return;
            }
            if !self.rects.conv.contains(x, y) {
                self.conv_open = false;
                self.layout_and_repaint();
                return;
            }
        }
        if self.handle_header_click(x, y)
            || self.handle_chip_click(x, y)
            || self.handle_list_click(x, y)
        {
            return;
        }
        if self.rects.send.contains(x, y) {
            if !self.busy {
                self.submit_prompt();
            }
            return;
        }
        if !self.rects.feed.contains(x, y) {
            self.begin_drag();
        }
    }

    fn hover_sig(&self, x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
        resolve_hover_rect(self.conv_open, self.slash_open, &self.rects, x, y)
    }

    pub(super) fn handle_mouse_move(&mut self, hwnd: HWND, lparam: LPARAM) {
        if self.drag.is_some() {
            self.update_drag();
            return;
        }
        let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        self.hover_pt = (x, y);
        let sig = self.hover_sig(x, y);
        if sig != self.last_hover_sig {
            self.last_hover_sig = sig;
            unsafe { InvalidateRect(hwnd, std::ptr::null(), 0); }
        }
    }

    pub(super) fn handle_dblclk(&mut self, lparam: LPARAM) {
        let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        if y < self.dp(44)
            && !self.rects.copy.contains(x, y)
            && !self.rects.open_ide.contains(x, y)
            && !self.rects.close.contains(x, y)
        {
            self.reset_position_to_anchor();
        }
    }
}

fn resolve_hover_rect(
    conv_open: bool,
    slash_open: bool,
    rects: &super::render::HitRects,
    x: i32,
    y: i32,
) -> Option<(i32, i32, i32, i32)> {
    if conv_open {
        if let Some(r) = rects
            .conv_rows
            .iter()
            .map(|(r, _)| *r)
            .chain(std::iter::once(rects.conv))
            .find(|r| r.contains(x, y))
        {
            return Some((r.x, r.y, r.w, r.h));
        }
    }
    if slash_open {
        if let Some(r) = rects.skill_rows.iter().copied().find(|r| r.contains(x, y)) {
            return Some((r.x, r.y, r.w, r.h));
        }
    }
    let fixed = [
        rects.conv,
        rects.copy,
        rects.open_ide,
        rects.close,
        rects.mode_pet,
        rects.mode_code,
        rects.chip_attach,
        rects.chip_clip,
        rects.chip_clear,
        rects.chip_save_note,
        rects.chip_extra1,
        rects.chip_extra2,
        rects.send,
    ];
    fixed
        .into_iter()
        .chain(rects.attach_pills.iter().copied())
        .find(|r| r.contains(x, y))
        .map(|r| (r.x, r.y, r.w, r.h))
}

#[cfg(test)]
mod tests {
    use super::{is_local_command, resolve_hover_rect};
    use crate::platform::gfx::RectI;
    use crate::ui::quick_chat::render::HitRects;

    #[test]
    fn test_resolve_hover_rect_popover_precedence() {
        let rects = HitRects {
            mode_pet: RectI::new(14, 44, 100, 28),
            conv_rows: vec![(RectI::new(30, 42, 200, 26), "__auto__".to_string())],
            ..Default::default()
        };
        assert_eq!(
            resolve_hover_rect(true, false, &rects, 40, 52),
            Some((30, 42, 200, 26))
        );
    }

    #[test]
    fn test_is_local_command() {
        for cmd in [
            "/timer 25 focus",
            "/note remember milk",
            "/notes",
            "/remind 15m standup",
            "/reminders",
        ] {
            assert!(is_local_command(cmd));
        }
        assert!(!is_local_command("/compact"));
        assert!(!is_local_command("/gemini explain this"));
        assert!(!is_local_command("hello"));
    }
}
