mod render;

use std::collections::VecDeque;

use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, InvalidateRect, SetBkColor,
    SetTextColor, HBRUSH, HDC, HFONT, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::Controls::{EM_SETSEL, WC_EDITW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, MoveWindow, PostMessageW,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
    GWLP_USERDATA, GWLP_WNDPROC, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOW, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_USER, WNDCLASSW, WNDPROC, WS_CHILD,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE, WS_VSCROLL,
};

pub use crate::bridges::agy_stream::*;
use crate::core::settings::{ChatFeedMsg, ConversationItem, PetSettings, SnapshotMetrics};
use crate::engine::physics::query_screen_metrics;
use crate::platform::gfx::{make_font, wide_null, DibSurface, GdiTextMask};
use crate::platform::sys::{
    discover_skills, open_or_focus_gemini_app, read_clipboard_text,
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

struct DragState {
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
    pub(super) pet_messages: Vec<ChatFeedMsg>,
    pub(super) agy_messages: Vec<ChatFeedMsg>,
    pub(super) pet_pending_reply: bool,
    pub(super) attached_files: Vec<String>,
    skills: Vec<(String, String)>,
    pub(super) filtered_skills: Vec<(String, String)>,
    pub(super) skill_sel: usize,
    pub(super) slash_open: bool,
    pub(super) busy: bool,
    pub(super) has_local_feed: bool,
    pub(super) status_text: String,
    pub(super) feed_scroll: i32,
    pub(super) hover_pt: (i32, i32),
    last_hover_sig: Option<(i32, i32, i32, i32)>,
    win_pos: (i32, i32),
    saved_pos: Option<(i32, i32)>,
    last_anchor: (i32, i32, i32, i32),
    drag: Option<DragState>,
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

    pub fn sync_snapshot(&mut self, snap: &SnapshotMetrics, _settings: &PetSettings, lang: &str) {
        let new_lang = if lang.is_empty() { "vi" } else { lang };
        let lang_changed = self.lang != new_lang;
        self.lang = new_lang.to_string();
        if lang_changed && !self.busy {
            self.status_text = self.idle_status_for(self.mode).to_string();
        }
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
        if !self.busy
            && self.mode == ChatTargetMode::AntigravityCode
            && !self.has_local_feed
            && !snap.recent_messages.is_empty()
        {
            self.agy_messages = snap.recent_messages.clone();
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn active_messages(&self) -> &[ChatFeedMsg] {
        if self.mode == ChatTargetMode::PetChat {
            &self.pet_messages
        } else {
            &self.agy_messages
        }
    }

    fn push_to_feed(feed: &mut Vec<ChatFeedMsg>, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if let Some(last) = feed.last_mut() {
            if last.role == role && role == "assistant" {
                last.text.push_str(text);
                return;
            }
        }
        feed.push(ChatFeedMsg {
            role: role.to_string(),
            text: text.to_string(),
            ts: 0.0,
        });
        if feed.len() > 24 {
            let excess = feed.len() - 24;
            feed.drain(0..excess);
        }
    }

    pub fn push_message(&mut self, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let is_pet = self.mode == ChatTargetMode::PetChat;
        Self::push_to_feed(
            if is_pet { &mut self.pet_messages } else { &mut self.agy_messages },
            role,
            text,
        );
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn push_agy_message(&mut self, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        Self::push_to_feed(&mut self.agy_messages, role, text);
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub(super) fn tr(&self, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        crate::core::i18n::tr(&self.lang, vi, en, zh)
    }

    fn idle_status_for(&self, mode: ChatTargetMode) -> &'static str {
        match mode {
            ChatTargetMode::PetChat => self.tr(
                "Trả lời ngay trong khung · WinHTTP",
                "Direct in-drawer reply · WinHTTP",
                "弹窗内直接回复 · WinHTTP",
            ),
            ChatTargetMode::AntigravityCode => self.tr(
                "Enter để gửi · Shift+Enter xuống dòng",
                "Enter to send · Shift+Enter newline",
                "Enter 发送 · Shift+Enter 换行",
            ),
            ChatTargetMode::GeminiApp => self.tr(
                "Copy prompt & mở Google Gemini App",
                "Copy prompt & open Google Gemini App",
                "复制提示词并打开 Google Gemini App",
            ),
        }
    }

    pub fn begin_pet_reply(&mut self, model_label: &str) {
        self.busy = true;
        self.pet_pending_reply = true;
        self.status_text = match crate::core::i18n::I18nStore::normalize_lang(&self.lang) {
            "en" => format!("Asking Pet Chat ({model_label})..."),
            "zh" => format!("正在询问 Pet Chat ({model_label})..."),
            _ => format!("Đang hỏi Pet Chat ({model_label})..."),
        };
        self.pet_messages.push(ChatFeedMsg {
            role: "assistant".to_string(),
            text: self.tr("Đang suy nghĩ...", "Thinking...", "正在思考...").to_string(),
            ts: 0.0,
        });
        if self.pet_messages.len() > 24 {
            let excess = self.pet_messages.len() - 24;
            self.pet_messages.drain(0..excess);
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn finish_pet_reply(&mut self, text: &str, ok: bool) {
        self.busy = false;
        self.status_text = if ok {
            self.idle_status_for(ChatTargetMode::PetChat)
        } else {
            self.tr("Pet Chat chưa sẵn sàng", "Pet Chat not ready", "Pet Chat 尚未就绪")
        }
        .to_string();
        if self.pet_pending_reply {
            self.pet_pending_reply = false;
            if let Some(last) = self.pet_messages.last_mut() {
                if last.role == "assistant" {
                    last.text = text.to_string();
                    if self.visible {
                        self.layout_and_repaint();
                    }
                    return;
                }
            }
        }
        self.pet_messages.push(ChatFeedMsg {
            role: "assistant".to_string(),
            text: text.to_string(),
            ts: 0.0,
        });
        if self.pet_messages.len() > 24 {
            let excess = self.pet_messages.len() - 24;
            self.pet_messages.drain(0..excess);
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn pet_history_turns(&self) -> Vec<crate::bridges::pet_chat::PetChatTurn> {
        let len = if self.pet_messages.last().is_some_and(|m| m.role == "user") {
            self.pet_messages.len().saturating_sub(1)
        } else {
            self.pet_messages.len()
        };
        self.pet_messages[..len]
            .iter()
            .filter(|m| !m.text.trim().is_empty())
            .map(|m| crate::bridges::pet_chat::PetChatTurn {
                from_user: m.role == "user",
                text: m.text.clone(),
            })
            .collect()
    }

    pub fn clear_active_feed(&mut self) {
        if self.mode == ChatTargetMode::PetChat {
            self.pet_messages.clear();
            self.pet_pending_reply = false;
        } else {
            self.agy_messages.clear();
            self.has_local_feed = false;
        }
        self.feed_scroll = 0;
        self.status_text = self.tr("✓ Đã xóa hội thoại hiện tại", "✓ Cleared current conversation", "✓ 已清空当前对话").to_string();
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn switch_mode(&mut self, mode: ChatTargetMode) {
        self.mode = mode;
        self.mode_user_locked = true;
        self.feed_scroll = 0;
        if !self.busy {
            self.status_text = self.idle_status_for(mode).to_string();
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
            ChatTargetMode::GeminiApp => {
                self.has_local_feed = true;
                self.status_text = self.tr("Đã copy & mở Gemini App", "Copied & opening Gemini App", "已复制并打开 Gemini App").to_string();
                self.actions.push_back(QuickChatAction::HandoffGemini { prompt });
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
        let Some(last) = self.active_messages().iter().rev().find(|m| m.role != "user") else {
            return;
        };
        let text = last.text.clone();
        if write_clipboard_text(&text) {
            self.status_text = self.tr("✓ Đã copy trả lời gần nhất", "✓ Copied last reply", "✓ 已复制最新回复").to_string();
            self.layout_and_repaint();
        }
    }

    fn emit_save_last_note(&mut self) {
        let reply = self
            .active_messages()
            .iter()
            .rev()
            .find(|m| m.role != "user" && !m.text.trim().is_empty())
            .map(|m| m.text.trim().to_string());
        let text = reply.unwrap_or_else(|| self.get_edit_text().trim().to_string());
        self.actions.push_back(QuickChatAction::SaveLastNote(text));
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
        if self.rects.mode_pet.contains(x, y) {
            self.switch_mode(ChatTargetMode::PetChat);
            return true;
        }
        if self.rects.mode_code.contains(x, y) {
            self.switch_mode(ChatTargetMode::AntigravityCode);
            return true;
        }
        if self.rects.mode_gemini.contains(x, y) {
            self.switch_mode(ChatTargetMode::GeminiApp);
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

    fn handle_extra1_chip(&mut self) {
        match self.mode {
            ChatTargetMode::PetChat | ChatTargetMode::GeminiApp => {
                self.set_edit_text("/note ");
            }
            ChatTargetMode::AntigravityCode => {
                self.set_edit_text("/compact");
                self.submit_prompt();
            }
        }
    }

    fn handle_extra2_chip(&mut self) {
        match self.mode {
            ChatTargetMode::PetChat => {
                self.set_edit_text("/remind 15m ");
            }
            ChatTargetMode::GeminiApp => {
                let (ok, _) = open_or_focus_gemini_app();
                self.status_text = if ok {
                    self.tr("Đã mở Google Gemini App!", "Opened Google Gemini App!", "已打开 Google Gemini App！")
                } else {
                    self.tr("Không thể mở Gemini App", "Could not open Gemini App", "无法打开 Gemini App")
                }
                .to_string();
                self.layout_and_repaint();
            }
            ChatTargetMode::AntigravityCode => {
                self.set_edit_text(self.tr("Tiếp tục", "Continue", "继续"));
                self.submit_prompt();
            }
        }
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

    fn begin_drag(&mut self) {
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

    fn update_drag(&mut self) {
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
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    cx,
                    cy,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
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

    fn reset_position_to_anchor(&mut self) {
        self.saved_pos = None;
        let (x, y) = compute_drawer_pos(self.last_anchor, None);
        self.win_pos = (x, y);
        if !self.hwnd.is_null() {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        self.status_text = self.tr("↺ Đã đặt lại vị trí cạnh pet", "↺ Reset position near pet", "↺ 已重置位置到宠物旁").to_string();
        self.actions.push_back(QuickChatAction::ResetPosition);
        self.layout_and_repaint();
    }

    fn handle_click(&mut self, x: i32, y: i32) {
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
        let fixed = [
            self.rects.copy,
            self.rects.open_ide,
            self.rects.close,
            self.rects.mode_pet,
            self.rects.mode_code,
            self.rects.mode_gemini,
            self.rects.chip_attach,
            self.rects.chip_clip,
            self.rects.chip_clear,
            self.rects.chip_save_note,
            self.rects.chip_extra1,
            self.rects.chip_extra2,
            self.rects.send,
        ];
        fixed
            .into_iter()
            .chain(self.rects.attach_pills.iter().copied())
            .chain(self.rects.skill_rows.iter().copied())
            .find(|r| r.contains(x, y))
            .map(|r| (r.x, r.y, r.w, r.h))
    }

    fn handle_mouse_move(&mut self, hwnd: HWND, lparam: LPARAM) {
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

    fn handle_dblclk(&mut self, lparam: LPARAM) {
        let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        if y < 44
            && !self.rects.copy.contains(x, y)
            && !self.rects.open_ide.contains(x, y)
            && !self.rects.close.contains(x, y)
        {
            self.reset_position_to_anchor();
        }
    }

    fn handle_edit_nav(&mut self, wparam: WPARAM) {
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

    fn handle_edit_esc(&mut self, wparam: WPARAM) {
        if wparam == 1 && self.slash_open {
            self.slash_open = false;
            self.sync_edit_slash_flag();
            self.layout_and_repaint();
        } else {
            self.close();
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

    #[test]
    fn test_sync_snapshot_respects_has_local_feed() {
        let mut win = QuickChatWindow::new(std::ptr::null_mut(), std::ptr::null_mut());
        win.mode = ChatTargetMode::AntigravityCode;
        win.mode_user_locked = true;
        win.has_local_feed = true;
        win.push_message("assistant", "Timer started 25m");

        let mut snap = SnapshotMetrics::default();
        snap.recent_messages.push(ChatFeedMsg {
            role: "user".to_string(),
            text: "from antigravity".to_string(),
            ts: 1.0,
        });

        win.sync_snapshot(&snap, &PetSettings::default(), "vi");
        assert_eq!(win.agy_messages.len(), 1);
        assert_eq!(win.agy_messages[0].text, "Timer started 25m");

        win.has_local_feed = false;
        win.sync_snapshot(&snap, &PetSettings::default(), "vi");
        assert_eq!(win.agy_messages.len(), 1);
        assert_eq!(win.agy_messages[0].text, "from antigravity");
        assert!(win.pet_messages.is_empty());
    }

    #[test]
    fn test_mode_buffers_isolated_and_clear_only_active() {
        let mut win = QuickChatWindow::new(std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(win.mode, ChatTargetMode::PetChat);

        win.push_message("user", "Chào pet");
        win.begin_pet_reply("gemini-2.5-flash");
        win.finish_pet_reply("Chào bạn!", true);
        assert_eq!(win.pet_messages.len(), 2);
        assert!(win.agy_messages.is_empty());

        win.switch_mode(ChatTargetMode::AntigravityCode);
        win.push_message("user", "fix cargo clippy");
        win.push_agy_message("assistant", "Đã sửa xong.");
        assert_eq!(win.agy_messages.len(), 2);
        assert_eq!(win.pet_messages.len(), 2);

        win.switch_mode(ChatTargetMode::GeminiApp);
        assert_eq!(win.active_messages().len(), 2);
        win.clear_active_feed();
        assert!(win.agy_messages.is_empty());
        assert_eq!(win.pet_messages.len(), 2);

        win.switch_mode(ChatTargetMode::PetChat);
        assert_eq!(win.active_messages().len(), 2);
        assert_eq!(win.pet_history_turns().len(), 2);
    }
}
