mod render;

use std::sync::mpsc::Sender;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetMonitorInfoW, MonitorFromPoint, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, LoadCursorW,
    RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SW_HIDE, SW_SHOW, ULW_ALPHA, WA_INACTIVE, WM_ACTIVATE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub use render::render_tray_icon_rgba;
use render::{IconKind, TrayFonts, TrayRenderCtx};
use crate::platform::gfx::{
    fill_ambient_glow, fill_circle, fill_rr, make_font, stroke_rr, stroke_top_rim, wide_null,
    DibSurface, GdiTextMask, RectI,
};

#[derive(Debug, Clone)]
pub enum TrayAction {
    ToggleVisible,
    OpenStudio,
    QuickChat,
    AskClipboard,
    ToggleFocusTimer,
    OpenIde,
    OpenGemini,
    RandomModel,
    SelectPet(String, String),
    AddRandomCompanion,
    ClearCompanions,
    RemoveCompanion(String),
    ToggleRoam,
    TogglePhysics,
    ToggleBubble,
    ToggleGhost,
    ToggleTopmost,
    ToggleFullscreenHide,
    ToggleStartup,
    SetSize(i32),
    SetHudStyle(String),
    Quit,
}

#[derive(Debug, Clone)]
pub struct TrayPetItem {
    pub id: String,
    pub label: String,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct TrayMenuSnapshot {
    pub pet_display_name: String,
    pub online: bool,
    pub visible: bool,
    pub metrics_line: String,
    pub hotkey: String,
    pub focus_active: bool,
    pub all_models_count: usize,
    pub favorites: Vec<TrayPetItem>,
    pub profiles: Vec<TrayPetItem>,
    pub companions: Vec<TrayPetItem>,
    pub free_roam: bool,
    pub window_physics: bool,
    pub show_bubble: bool,
    pub ghost_mode: bool,
    pub always_on_top: bool,
    pub auto_hide_fullscreen: bool,
    pub windows_startup: bool,
    pub pet_size: i32,
    pub hud_style: String,
    pub avatar_rgba: Vec<u8>,
    pub avatar_side: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuPage {
    Main,
    Favorites,
    Profiles,
    Companions,
    Settings,
}

#[derive(Debug, Clone)]
pub(super) enum HitAction {
    GoPage(MenuPage),
    Emit(TrayAction, bool),
}

#[derive(Debug, Clone)]
pub(super) struct HitZone {
    pub rect: RectI,
    pub action: HitAction,
}

struct MenuInner {
    hwnd: HWND,
    action_tx: Sender<TrayAction>,
    snap: Option<TrayMenuSnapshot>,
    page: MenuPage,
    scroll_y: i32,
    max_scroll: i32,
    hover_idx: Option<usize>,
    zones: Vec<HitZone>,
    win_w: i32,
    win_h: i32,
    anchor_pt: POINT,
    canvas: Vec<u8>,
    surf: Option<DibSurface>,
    tmask: GdiTextMask,
    fonts: TrayFonts,
    visible: bool,
}

impl Drop for MenuInner {
    fn drop(&mut self) {
        unsafe {
            for f in [self.fonts.title, self.fonts.item, self.fonts.sub, self.fonts.badge] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
    }
}

impl MenuInner {
    fn new(hwnd: HWND, action_tx: Sender<TrayAction>) -> Self {
        Self {
            hwnd,
            action_tx,
            snap: None,
            page: MenuPage::Main,
            scroll_y: 0,
            max_scroll: 0,
            hover_idx: None,
            zones: Vec::new(),
            win_w: 304,
            win_h: 420,
            anchor_pt: POINT { x: 0, y: 0 },
            canvas: Vec::new(),
            surf: None,
            tmask: GdiTextMask::new(340, 36),
            fonts: TrayFonts {
                title: make_font(14, true),
                item: make_font(13, false),
                sub: make_font(11, false),
                badge: make_font(10, true),
            },
            visible: false,
        }
    }

    fn ctx(&mut self) -> TrayRenderCtx<'_> {
        TrayRenderCtx {
            canvas: &mut self.canvas,
            win_w: self.win_w,
            win_h: self.win_h,
            hover_idx: self.hover_idx,
            zones: &mut self.zones,
            tmask: &mut self.tmask,
            fonts: &self.fonts,
        }
    }

    fn compute_height(&self) -> (i32, i32) {
        let Some(snap) = &self.snap else {
            return (200, 0);
        };
        let raw_h = match self.page {
            MenuPage::Main => 486,
            MenuPage::Favorites => 50 + (snap.favorites.len().max(1) as i32) * 32 + 12,
            MenuPage::Profiles => 50 + (snap.profiles.len().max(1) as i32) * 32 + 12,
            MenuPage::Companions => 50 + 68 + (snap.companions.len() as i32) * 32 + 12,
            MenuPage::Settings => 50 + 7 * 32 + 78 + 12,
        };
        let clamped = raw_h.clamp(160, 512);
        (clamped, (raw_h - clamped).max(0))
    }

    fn position_window(&self) {
        let mut rc = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        unsafe {
            let hmon = MonitorFromPoint(self.anchor_pt, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                rc = mi.rcWork;
            }
            let margin = 10;
            let x = (self.anchor_pt.x - self.win_w / 2)
                .clamp(rc.left + margin, (rc.right - self.win_w - margin).max(rc.left + margin));
            let mut y = self.anchor_pt.y - self.win_h - 10;
            if y < rc.top + margin {
                y = self.anchor_pt.y + 12;
            }
            y = y.clamp(rc.top + margin, (rc.bottom - self.win_h - margin).max(rc.top + margin));
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, self.win_w, self.win_h, SWP_NOACTIVATE);
        }
    }

    fn render(&mut self) {
        let Some(snap) = self.snap.clone() else {
            return;
        };
        let (target_h, max_scroll) = self.compute_height();
        self.max_scroll = max_scroll;
        self.scroll_y = self.scroll_y.clamp(0, max_scroll);
        if self.win_h != target_h || self.surf.is_none() {
            self.win_h = target_h;
            self.surf = Some(DibSurface::new(self.win_w, self.win_h));
            self.canvas.resize((self.win_w as usize) * (self.win_h as usize) * 4, 0);
            self.position_window();
        }
        self.canvas.fill(0);
        self.zones.clear();

        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.canvas, self.win_w as u32, self.win_h as u32) {
            fill_rr(&mut pm, (2.0, 2.0, self.win_w as f32 - 4.0, self.win_h as f32 - 4.0), 14.0, [18, 21, 30, 250]);
            stroke_rr(&mut pm, (2.0, 2.0, self.win_w as f32 - 4.0, self.win_h as f32 - 4.0), 14.0, 1.0, [255, 255, 255, 22]);
        }

        match self.page {
            MenuPage::Main => self.build_main_zones(&snap),
            MenuPage::Favorites => self.build_pet_list_zones("Bộ sưu tập Yêu thích", &snap.favorites, "Chưa có nhân vật yêu thích trong Studio"),
            MenuPage::Profiles => self.build_pet_list_zones("Nhân vật Custom Pose", &snap.profiles, "Chưa có profile Custom Pose"),
            MenuPage::Companions => self.build_companions_zones(&snap),
            MenuPage::Settings => self.build_settings_zones(&snap),
        }

        self.present();
    }

    fn build_main_zones(&mut self, snap: &TrayMenuSnapshot) {
        self.build_main_header(snap);
        self.build_main_rows(snap);
    }

    fn build_main_header(&mut self, snap: &TrayMenuSnapshot) {
        let win_w = self.win_w;
        let win_h = self.win_h;
        if let Some(mut pm) = PixmapMut::from_bytes(&mut self.canvas, win_w as u32, win_h as u32) {
            let hdr_r = (10.0, 10.0, win_w as f32 - 20.0, 86.0);
            fill_rr(&mut pm, hdr_r, 10.0, [23, 27, 38, 255]);
            stroke_top_rim(&mut pm, hdr_r, 10.0, [255, 255, 255, 20]);
            fill_ambient_glow(&mut pm, (36.0, 36.0), 90.0, hdr_r, 10.0, [59, 130, 246], 20);
        }

        let (status_txt, status_col) = if snap.online {
            ("Online", [126, 206, 158, 255])
        } else {
            ("Offline", [98, 109, 130, 245])
        };

        let mut c = self.ctx();
        c.blit_avatar_badge(18, 18, 36, snap);
        if let Some(mut pm) = PixmapMut::from_bytes(c.canvas, win_w as u32, win_h as u32) {
            fill_circle(&mut pm, 49.0, 49.0, 5.0, [18, 23, 36, 255]);
            fill_circle(&mut pm, 49.0, 49.0, 3.6, [status_col[0], status_col[1], status_col[2], 255]);
        }

        let name = c.tmask.truncate(c.fonts.title, &snap.pet_display_name, win_w - 135);
        c.draw_text(c.fonts.title, &name, (62, 17), [241, 245, 249, 255]);

        let (sw, _) = c.tmask.measure(c.fonts.badge, status_txt);
        c.draw_text(c.fonts.badge, status_txt, (win_w - 20 - sw, 20), status_col);

        let sub = if snap.metrics_line.is_empty() {
            "Desktop Companion · Live Spine 3.8".to_string()
        } else {
            c.tmask.truncate(c.fonts.sub, &snap.metrics_line, win_w - 86)
        };
        c.draw_text(c.fonts.sub, &sub, (62, 36), [156, 173, 198, 240]);

        let half_w = (win_w - 44) / 2;
        let vis_lbl = if snap.visible { "Ẩn xuống khay" } else { "Hiện trên Desktop" };
        c.draw_header_pill(RectI::new(18, 62, half_w, 26), IconKind::Eye, vis_lbl, [96, 165, 250], HitAction::Emit(TrayAction::ToggleVisible, true));
        c.draw_header_pill(RectI::new(24 + half_w, 62, half_w, 26), IconKind::Studio, "Pet Studio", [217, 117, 165], HitAction::Emit(TrayAction::OpenStudio, true));
    }

    fn build_main_rows(&mut self, snap: &TrayMenuSnapshot) {
        let mut c = self.ctx();
        let mut y = 104;
        let qc_hint = if snap.hotkey.is_empty() { "" } else { snap.hotkey.as_str() };
        c.draw_menu_row(y, IconKind::Chat, [96, 165, 250], "Chat nhanh với Pet", qc_hint, HitAction::Emit(TrayAction::QuickChat, true));
        y += 32;
        c.draw_menu_row(y, IconKind::Clipboard, [129, 140, 248], "Hỏi Antigravity về Clipboard", "", HitAction::Emit(TrayAction::AskClipboard, true));
        y += 32;
        let (focus_lbl, focus_badge) = if snap.focus_active {
            ("Tắt hẹn giờ tập trung", "ON")
        } else {
            ("Hẹn giờ tập trung (25p)", "")
        };
        c.draw_menu_row(y, IconKind::Clock, [251, 191, 36], focus_lbl, focus_badge, HitAction::Emit(TrayAction::ToggleFocusTimer, true));
        y += 32;
        c.draw_menu_row(y, IconKind::Ide, [56, 189, 248], "Mở / Đánh thức Antigravity", "", HitAction::Emit(TrayAction::OpenIde, true));
        y += 32;
        c.draw_menu_row(y, IconKind::Sparkle, [45, 212, 191], "Mở Gemini App", "", HitAction::Emit(TrayAction::OpenGemini, true));
        y += 36;
        c.draw_separator(y);
        y += 6;

        c.draw_menu_row(y, IconKind::Star, [251, 191, 36], &format!("Bộ sưu tập Yêu thích ({})", snap.favorites.len()), "›", HitAction::GoPage(MenuPage::Favorites));
        y += 32;
        c.draw_menu_row(y, IconKind::Shuffle, [167, 139, 250], "Đổi nhân vật ngẫu nhiên", &format!("{} models", snap.all_models_count), HitAction::Emit(TrayAction::RandomModel, true));
        y += 32;
        c.draw_menu_row(y, IconKind::Mask, [244, 114, 182], &format!("Nhân vật Custom Pose ({})", snap.profiles.len()), "›", HitAction::GoPage(MenuPage::Profiles));
        y += 32;
        c.draw_menu_row(y, IconKind::Users, [74, 222, 128], &format!("Pet phụ & Swarm ({}/3)", snap.companions.len()), "›", HitAction::GoPage(MenuPage::Companions));
        y += 32;
        c.draw_menu_row(y, IconKind::Sliders, [148, 163, 184], "Cài đặt nhanh & HUD", "›", HitAction::GoPage(MenuPage::Settings));
        y += 36;
        c.draw_separator(y);
        y += 6;
        c.draw_danger_row(y, IconKind::Close, "Đóng Desktop Pet", HitAction::Emit(TrayAction::Quit, true));
    }

    fn build_pet_list_zones(&mut self, title: &str, items: &[TrayPetItem], empty_msg: &str) {
        let (scroll_y, win_h) = (self.scroll_y, self.win_h);
        let mut c = self.ctx();
        c.draw_subpage_header(title);
        if items.is_empty() {
            c.draw_text(c.fonts.sub, empty_msg, (18, 66), [148, 163, 184, 230]);
            return;
        }
        let mut y = 52 - scroll_y;
        for it in items {
            if y >= 48 && y + 30 <= win_h - 6 {
                let badge = if it.active { "Đang dùng" } else { "" };
                c.draw_selectable_row(y, &it.label, badge, it.active, HitAction::Emit(TrayAction::SelectPet(it.id.clone(), it.label.clone()), true));
            }
            y += 32;
        }
    }

    fn build_companions_zones(&mut self, snap: &TrayMenuSnapshot) {
        let win_h = self.win_h;
        let mut c = self.ctx();
        c.draw_subpage_header(&format!("Pet phụ & Swarm ({}/3)", snap.companions.len()));
        let mut y = 52;
        c.draw_menu_row(y, IconKind::Sparkle, [74, 222, 128], "+ Thả Pet phụ ngẫu nhiên", "", HitAction::Emit(TrayAction::AddRandomCompanion, false));
        y += 32;
        c.draw_danger_row(y, IconKind::Close, "Gỡ tất cả Pet phụ", HitAction::Emit(TrayAction::ClearCompanions, false));
        y += 36;
        c.draw_separator(y);
        y += 6;
        if snap.companions.is_empty() {
            c.draw_text(c.fonts.sub, "Chưa có Pet phụ nào đang chạy", (18, y + 6), [148, 163, 184, 220]);
        } else {
            for item in &snap.companions {
                if y + 30 <= win_h - 6 {
                    c.draw_menu_row(y, IconKind::Users, [96, 165, 250], &item.label, "Gỡ ×", HitAction::Emit(TrayAction::RemoveCompanion(item.id.clone()), false));
                }
                y += 32;
            }
        }
    }

    fn build_settings_zones(&mut self, snap: &TrayMenuSnapshot) {
        let (scroll_y, win_w, win_h) = (self.scroll_y, self.win_w, self.win_h);
        let mut c = self.ctx();
        c.draw_subpage_header("Cài đặt nhanh & HUD");
        let mut y = 52 - scroll_y;
        let toggles: [(&str, bool, TrayAction); 7] = [
            ("Đi lại tự do (Free Roam)", snap.free_roam, TrayAction::ToggleRoam),
            ("Trọng lực & Nóc cửa sổ", snap.window_physics, TrayAction::TogglePhysics),
            ("Hiện bong bóng thoại", snap.show_bubble, TrayAction::ToggleBubble),
            ("Ghost Mode (Giữ Alt kéo)", snap.ghost_mode, TrayAction::ToggleGhost),
            ("Luôn nổi trên cùng", snap.always_on_top, TrayAction::ToggleTopmost),
            ("Tự ẩn khi Fullscreen", snap.auto_hide_fullscreen, TrayAction::ToggleFullscreenHide),
            ("Chạy cùng Windows", snap.windows_startup, TrayAction::ToggleStartup),
        ];
        for (lbl, on, act) in toggles {
            if y >= 46 && y + 30 <= win_h - 82 {
                c.draw_toggle_row(y, lbl, on, HitAction::Emit(act, false));
            }
            y += 32;
        }

        let sy = win_h - 76;
        c.draw_text(c.fonts.sub, "Kích thước", (16, sy + 6), [156, 173, 198, 240]);
        let seg_x0 = 104;
        let seg_w = (win_w - seg_x0 - 14 - 8) / 3;
        for (i, (val, txt)) in [(128, "Nhỏ"), (152, "Vừa"), (184, "Lớn")].iter().enumerate() {
            let active = match i {
                0 => snap.pet_size <= 136,
                1 => snap.pet_size > 136 && snap.pet_size <= 168,
                _ => snap.pet_size > 168,
            };
            c.draw_seg_pill(RectI::new(seg_x0 + i as i32 * (seg_w + 4), sy + 1, seg_w, 24), txt, active, HitAction::Emit(TrayAction::SetSize(*val), false));
        }

        let hy = win_h - 42;
        c.draw_text(c.fonts.sub, "Số liệu HUD", (16, hy + 6), [156, 173, 198, 240]);
        for (i, (val, txt)) in [("top", "Trên đầu"), ("right", "Bên phải"), ("off", "Ẩn")].iter().enumerate() {
            let active = match *val {
                "right" => snap.hud_style == "right",
                "off" => snap.hud_style == "off",
                _ => snap.hud_style != "right" && snap.hud_style != "off",
            };
            c.draw_seg_pill(RectI::new(seg_x0 + i as i32 * (seg_w + 4), hy + 1, seg_w, 24), txt, active, HitAction::Emit(TrayAction::SetHudStyle((*val).to_string()), false));
        }
    }

    fn present(&mut self) {
        let Some(surf) = &mut self.surf else {
            return;
        };
        surf.present_rgba(&self.canvas);
        let sz = SIZE { cx: self.win_w, cy: self.win_h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                std::ptr::null_mut(),
                std::ptr::null(),
                &sz,
                surf.hdc,
                &pt_src,
                0 as COLORREF,
                &blend,
                ULW_ALPHA,
            );
        }
    }

    fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.hover_idx = None;
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
}

pub struct TrayMenuWindow {
    hwnd: HWND,
}

impl TrayMenuWindow {
    pub fn new(hinst: HINSTANCE, action_tx: Sender<TrayAction>) -> Self {
        unsafe {
            let cls = wide_null("AntigravityTrayMenuClass");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(tray_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);

            let title = wide_null("Antigravity Tray Menu");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                304,
                420,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            let inner = Box::new(MenuInner::new(hwnd, action_tx));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(inner) as isize);
            Self { hwnd }
        }
    }

    pub fn open_at_cursor(&self, snap: TrayMenuSnapshot) {
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut MenuInner;
            if ptr.is_null() {
                return;
            }
            let st = &mut *ptr;
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            st.snap = Some(snap);
            st.page = MenuPage::Main;
            st.scroll_y = 0;
            st.hover_idx = None;
            st.anchor_pt = pt;
            st.visible = true;
            st.render();
            st.position_window();
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
    }

    pub fn refresh_if_open(&self, snap: TrayMenuSnapshot) {
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut MenuInner;
            if ptr.is_null() {
                return;
            }
            let st = &mut *ptr;
            st.snap = Some(snap);
            if st.visible {
                st.render();
            }
        }
    }

    pub fn is_open(&self) -> bool {
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const MenuInner;
            !ptr.is_null() && (*ptr).visible
        }
    }

    pub fn close(&self) {
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut MenuInner;
            if !ptr.is_null() {
                (*ptr).hide();
            }
        }
    }
}

impl Drop for TrayMenuWindow {
    fn drop(&mut self) {
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut MenuInner;
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

impl MenuInner {
    fn handle_keydown(&mut self, wparam: WPARAM) {
        if wparam != 0x1B {
            return;
        }
        if self.page != MenuPage::Main {
            self.page = MenuPage::Main;
            self.scroll_y = 0;
            self.hover_idx = None;
            self.render();
        } else {
            self.hide();
        }
    }

    fn handle_mousemove(&mut self, lparam: LPARAM) {
        let mx = (lparam & 0xFFFF) as i16 as i32;
        let my = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        let next = self.zones.iter().position(|z| z.rect.contains(mx, my));
        if next != self.hover_idx {
            self.hover_idx = next;
            self.render();
        }
    }

    fn handle_mousewheel(&mut self, wparam: WPARAM) {
        if self.max_scroll <= 0 {
            return;
        }
        let delta = ((wparam >> 16) as i16) as i32;
        let step = if delta > 0 { -32 } else { 32 };
        let ns = (self.scroll_y + step).clamp(0, self.max_scroll);
        if ns != self.scroll_y {
            self.scroll_y = ns;
            self.render();
        }
    }

    fn handle_click(&mut self, lparam: LPARAM) {
        let mx = (lparam & 0xFFFF) as i16 as i32;
        let my = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        let Some(z) = self.zones.iter().find(|z| z.rect.contains(mx, my)).cloned() else {
            return;
        };
        match z.action {
            HitAction::GoPage(p) => {
                self.page = p;
                self.scroll_y = 0;
                self.hover_idx = None;
                self.render();
            }
            HitAction::Emit(act, close_after) => {
                let _ = self.action_tx.send(act);
                if close_after {
                    self.hide();
                }
            }
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut MenuInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    match msg {
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                st.hide();
            }
            0
        }
        WM_KEYDOWN => { st.handle_keydown(wparam); 0 }
        WM_MOUSEMOVE => { st.handle_mousemove(lparam); 0 }
        WM_MOUSEWHEEL => { st.handle_mousewheel(wparam); 0 }
        WM_LBUTTONDOWN => 0,
        WM_LBUTTONUP | WM_RBUTTONUP => { st.handle_click(lparam); 0 }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_tray_icon_fallback_and_pet_rgba() {
        let fb = render_tray_icon_rgba(&[], 0, false);
        assert_eq!(fb.len(), 32 * 32 * 4);
        assert!(fb.iter().skip(3).step_by(4).any(|&a| a > 0));

        let pet = vec![255u8; 64 * 64 * 4];
        let ic = render_tray_icon_rgba(&pet, 64, true);
        assert_eq!(ic.len(), 32 * 32 * 4);
        assert!(ic.as_chunks::<4>().0.iter().any(|px| px[1] > 200 && px[3] > 200));
    }
}
