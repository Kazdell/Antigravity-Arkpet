mod render;

use std::collections::VecDeque;

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect, SetBkColor,
    SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::Controls::{EM_SETSEL, WC_EDITW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, MoveWindow, PostMessageW,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_HREDRAW, CS_VREDRAW, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
    GWLP_USERDATA, GWLP_WNDPROC, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE,
    SW_HIDE, SW_SHOW, WM_CHAR, WM_CLOSE, WM_CTLCOLOREDIT, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_USER, WNDCLASSW,
    WNDPROC, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE, WS_VSCROLL,
};

pub use crate::bridges::agy_stream::*;
use crate::core::settings::{ChatFeedMsg, ConversationItem, PetSettings, SnapshotMetrics};
use crate::engine::physics::query_screen_metrics;
use crate::platform::gfx::{make_font, wide_null, DibSurface, GdiTextMask};
use crate::platform::sys::{
    discover_skills, is_antigravity_open, open_or_focus_gemini_app, read_clipboard_text,
    wake_or_focus_antigravity, write_clipboard_text,
};
use render::HitRects;

pub(super) const DRAWER_W: i32 = 414;
pub(super) const DRAWER_H: i32 = 520;
const WM_APP_EDIT_SUBMIT: u32 = WM_USER + 101;
const WM_APP_EDIT_ESC: u32 = WM_USER + 102;
const WM_APP_EDIT_TAB: u32 = WM_USER + 103;
const WM_APP_EDIT_NAV: u32 = WM_USER + 104;
const WM_APP_EDIT_CHANGED: u32 = WM_USER + 105;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatTargetMode {
    GeminiApp,
    AntigravityCode,
}

#[derive(Debug, Clone)]
pub enum QuickChatAction {
    SendToAgy { prompt: String, conversation_id: String },
    HandoffGemini { prompt: String },
    LocalCommand { raw: String },
    PickAttachment,
    Closed,
}

fn is_local_command(raw: &str) -> bool {
    let low = raw.trim().to_ascii_lowercase();
    ["/timer", "/note", "/notes", "/remind", "/reminders", "/gemini"]
        .iter()
        .any(|p| low == *p || low.starts_with(&format!("{p} ")))
}

struct EditSubclassState {
    orig_proc: WNDPROC,
    parent_hwnd: HWND,
    slash_open: bool,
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
    let res = CallWindowProcW(st.orig_proc, hwnd, msg, wparam, lparam);
    PostMessageW(st.parent_hwnd, WM_APP_EDIT_CHANGED, 0, 0);
    res
}

unsafe fn handle_edit_destroy(
    ptr: *mut EditSubclassState,
    orig: WNDPROC,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, orig.map(|f| f as usize as isize).unwrap_or(0));
    drop(Box::from_raw(ptr));
    CallWindowProcW(orig, hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn edit_subclass_proc(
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
        WM_DESTROY => handle_edit_destroy(ptr, st.orig_proc, hwnd, msg, wparam, lparam),
        _ => CallWindowProcW(st.orig_proc, hwnd, msg, wparam, lparam),
    }
}

pub struct QuickChatWindow {
    hinstance: HINSTANCE,
    owner: HWND,
    hwnd: HWND,
    edit_hwnd: HWND,
    edit_bg_brush: HBRUSH,
    pub(super) font_title: HFONT,
    pub(super) font_body: HFONT,
    pub(super) font_small: HFONT,
    font_edit: HFONT,
    pub(super) surface: DibSurface,
    pub(super) scratch: GdiTextMask,
    pub(super) rgba: Vec<u8>,
    visible: bool,
    pub(super) mode: ChatTargetMode,
    mode_user_locked: bool,
    lang: String,
    cwd: String,
    pub(super) active_conv_id: String,
    pub(super) selected_conv_id: String,
    pub(super) recent_conversations: Vec<ConversationItem>,
    pub(super) messages: Vec<ChatFeedMsg>,
    pub(super) attached_files: Vec<String>,
    skills: Vec<(String, String)>,
    pub(super) filtered_skills: Vec<(String, String)>,
    pub(super) skill_sel: usize,
    pub(super) slash_open: bool,
    pub(super) busy: bool,
    pub(super) status_text: String,
    pub(super) feed_scroll: i32,
    pub(super) hover_pt: (i32, i32),
    actions: VecDeque<QuickChatAction>,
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
            mode: ChatTargetMode::GeminiApp,
            mode_user_locked: false,
            lang: "vi".to_string(),
            cwd: String::new(),
            active_conv_id: String::new(),
            selected_conv_id: "__auto__".to_string(),
            recent_conversations: Vec::new(),
            messages: Vec::new(),
            attached_files: Vec::new(),
            skills: discover_skills(""),
            filtered_skills: Vec::new(),
            skill_sel: 0,
            slash_open: false,
            busy: false,
            status_text: "Enter để gửi · Shift+Enter xuống dòng".to_string(),
            feed_scroll: 0,
            hover_pt: (-1, -1),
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
                style: CS_HREDRAW | CS_VREDRAW,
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

            let orig = GetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC);
            let orig_proc: WNDPROC = (orig != 0).then(|| {
                std::mem::transmute::<isize, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>(orig)
            });
            let st = Box::new(EditSubclassState {
                orig_proc,
                parent_hwnd: hwnd,
                slash_open: false,
            });
            SetWindowLongPtrW(edit_hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
            SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_subclass_proc as *const () as usize as isize);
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
        let (ax, ay, aw, ah) = anchor;
        self.ensure_window();
        self.sync_snapshot(snap, settings, lang);
        let scr = query_screen_metrics(ax + aw / 2, ay + ah / 2, true);
        let x_left = ax - DRAWER_W - 8;
        let x_right = ax + aw + 8;
        let max_x = (scr.work_right - DRAWER_W - 8).max(scr.work_left + 8);
        let x = if x_left < scr.work_left + 8 { x_right } else { x_left }.clamp(scr.work_left + 8, max_x);
        let max_y = (scr.work_bottom - DRAWER_H - 8).max(scr.work_top + 8);
        let y = (ay + (ah - DRAWER_H) / 2).clamp(scr.work_top + 8, max_y);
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

    pub fn sync_snapshot(&mut self, snap: &SnapshotMetrics, _settings: &PetSettings, lang: &str) {
        self.lang = if lang.is_empty() { "vi".to_string() } else { lang.to_string() };
        if !snap.cwd.is_empty() && snap.cwd != self.cwd {
            self.cwd = snap.cwd.clone();
            self.skills = discover_skills(&self.cwd);
        }
        if !snap.recent_conversations.is_empty() {
            self.recent_conversations = snap.recent_conversations.clone();
            if self.active_conv_id.is_empty() {
                self.active_conv_id = snap.recent_conversations[0].id.clone();
            }
        }
        if !self.busy && !snap.recent_messages.is_empty() {
            self.messages = snap.recent_messages.clone();
        }
        if !self.mode_user_locked {
            self.mode = if is_antigravity_open() {
                ChatTargetMode::AntigravityCode
            } else {
                ChatTargetMode::GeminiApp
            };
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn push_message(&mut self, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if let Some(last) = self.messages.last_mut() {
            if last.role == role && role == "assistant" {
                last.text.push_str(text);
                if self.visible {
                    self.layout_and_repaint();
                }
                return;
            }
        }
        self.messages.push(ChatFeedMsg {
            role: role.to_string(),
            text: text.to_string(),
            ts: 0.0,
        });
        if self.messages.len() > 24 {
            let excess = self.messages.len() - 24;
            self.messages.drain(0..excess);
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn set_busy(&mut self, busy: bool, status_text: &str) {
        self.busy = busy;
        if !status_text.is_empty() {
            self.status_text = status_text.to_string();
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn poll_actions(&mut self) -> Vec<QuickChatAction> {
        self.actions.drain(..).collect()
    }

    pub fn add_attachments(&mut self, paths: &[String]) {
        for p in paths {
            let clean = p.trim();
            if !clean.is_empty()
                && !self.attached_files.iter().any(|x| x == clean)
                && self.attached_files.len() < 5
            {
                self.attached_files.push(clean.to_string());
            }
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    fn get_edit_text(&self) -> String {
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

    fn set_edit_text(&self, text: &str) {
        if self.edit_hwnd.is_null() {
            return;
        }
        let w = wide_null(text);
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowTextW(self.edit_hwnd, w.as_ptr());
            let len = text.encode_utf16().count();
            SendMessageW(self.edit_hwnd, EM_SETSEL, len, len as isize);
        }
    }

    fn sync_edit_slash_flag(&self) {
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

    fn update_slash_autocomplete(&mut self) {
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

    fn accept_selected_skill(&mut self) {
        if let Some((name, _)) = self.filtered_skills.get(self.skill_sel).cloned() {
            self.set_edit_text(&format!("/{name} "));
            self.slash_open = false;
            self.filtered_skills.clear();
            self.sync_edit_slash_flag();
            self.layout_and_repaint();
        }
    }

    fn submit_prompt(&mut self) {
        let raw = self.get_edit_text().trim().to_string();
        if (raw.is_empty() && self.attached_files.is_empty()) || self.busy {
            return;
        }
        if is_local_command(&raw) {
            self.set_edit_text("");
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
            ChatTargetMode::GeminiApp => {
                self.status_text = "✦ Copied & opening Gemini App".to_string();
                self.actions.push_back(QuickChatAction::HandoffGemini { prompt });
            }
            ChatTargetMode::AntigravityCode => {
                let conv_id = match self.selected_conv_id.as_str() {
                    "__auto__" => self.active_conv_id.clone(),
                    "__new__" => String::new(),
                    other => other.to_string(),
                };
                self.push_message("user", &prompt);
                self.status_text = "✦ Sending to Antigravity...".to_string();
                self.actions.push_back(QuickChatAction::SendToAgy {
                    prompt,
                    conversation_id: conv_id,
                });
            }
        }
        self.layout_and_repaint();
    }

    fn layout_and_repaint(&mut self) {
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

    fn copy_last_reply(&mut self) {
        let Some(last) = self.messages.iter().rev().find(|m| m.role != "user") else {
            return;
        };
        if write_clipboard_text(&last.text) {
            self.status_text = "✓ Copied last reply".to_string();
            self.layout_and_repaint();
        }
    }

    fn handle_header_click(&mut self, x: i32, y: i32) -> bool {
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
        if self.rects.mode_gemini.contains(x, y) || self.rects.mode_code.contains(x, y) {
            self.mode = if self.rects.mode_gemini.contains(x, y) {
                ChatTargetMode::GeminiApp
            } else {
                ChatTargetMode::AntigravityCode
            };
            self.mode_user_locked = true;
            self.layout_and_repaint();
            return true;
        }
        false
    }

    fn paste_clipboard_into_edit(&mut self) {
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

    fn handle_compact_chip(&mut self) {
        let is_gem = self.mode == ChatTargetMode::GeminiApp;
        self.set_edit_text(if is_gem { "/note " } else { "/compact" });
        if !is_gem {
            self.submit_prompt();
        }
    }

    fn handle_continue_chip(&mut self) {
        if self.mode == ChatTargetMode::GeminiApp {
            let (ok, _) = open_or_focus_gemini_app();
            self.status_text = if ok {
                "Đã mở Google Gemini App!"
            } else {
                "Không thể mở Gemini App"
            }
            .to_string();
            self.layout_and_repaint();
            return;
        }
        self.set_edit_text("Tiếp tục");
        self.submit_prompt();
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
        if self.rects.chip_compact.contains(x, y) {
            self.handle_compact_chip();
            return true;
        }
        if self.rects.chip_plan.contains(x, y) {
            self.set_edit_text(if self.mode == ChatTargetMode::GeminiApp {
                "/remind 15m "
            } else {
                "/plan "
            });
            return true;
        }
        if self.rects.chip_continue.contains(x, y) {
            self.handle_continue_chip();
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

    fn handle_click(&mut self, x: i32, y: i32) {
        if self.handle_header_click(x, y)
            || self.handle_chip_click(x, y)
            || self.handle_list_click(x, y)
        {
            return;
        }
        if self.rects.send.contains(x, y) && !self.busy {
            self.submit_prompt();
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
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
            WM_MOUSEMOVE => {
                this.hover_pt = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                0
            }
            WM_LBUTTONDOWN => {
                this.handle_click((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
                0
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam >> 16) as i16) as i32;
                this.feed_scroll = (this.feed_scroll - delta / 4).clamp(0, 600);
                InvalidateRect(hwnd, std::ptr::null(), 0);
                0
            }
            WM_APP_EDIT_SUBMIT => {
                this.submit_prompt();
                0
            }
            WM_APP_EDIT_ESC => {
                if wparam == 1 && this.slash_open {
                    this.slash_open = false;
                    this.sync_edit_slash_flag();
                    this.layout_and_repaint();
                } else {
                    this.close();
                }
                0
            }
            WM_APP_EDIT_TAB => {
                this.accept_selected_skill();
                0
            }
            WM_APP_EDIT_NAV => {
                let len = this.filtered_skills.len();
                if len > 0 {
                    this.skill_sel = if (wparam as isize) < 0 {
                        (this.skill_sel + len - 1) % len
                    } else {
                        (this.skill_sel + 1) % len
                    };
                    this.layout_and_repaint();
                }
                0
            }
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
            WM_CLOSE => {
                this.close();
                0
            }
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
    fn test_is_local_command() {
        for cmd in [
            "/timer 25 focus",
            "/note remember milk",
            "/notes",
            "/remind 15m standup",
            "/reminders",
            "/gemini explain this",
        ] {
            assert!(is_local_command(cmd));
        }
        assert!(!is_local_command("/compact"));
        assert!(!is_local_command("hello"));
    }
}
