mod pages;
mod render;
mod render_parts;
mod system_page;
mod tray_icon;

use std::sync::mpsc::Sender;

use tiny_skia::PixmapMut;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, LoadCursorW, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_DPICHANGED, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub use tray_icon::render_tray_icon_rgba;
use render::{TrayFonts, TrayRenderCtx};
use crate::platform::gfx::{
    fill_rr, make_role_font, present_layered_surface, stroke_rr, wide_null, window_dpi_scale,
    DibSurface, FontRole, GdiTextMask, RectI,
};
use crate::ui::theme::{with_alpha, CatppuccinFlavor, DpiScale, ThemePalette, UiAccent, RAD_WINDOW};

#[derive(Debug, Clone)]
pub enum TrayAction {
    ToggleVisible,
    OpenStudio,
    QuickChat,
    ToggleFocusTimer,
    SetMeetingDnd(i32),
    OpenIde,
    OpenGemini,
    ForceReconnectMcp,
    ToggleCurrentFavorite,
    RandomModel,
    SelectPet(String, String),
    ToggleGhost,
    ToggleTopmost,
    ToggleFullscreenHide,
    SetSize(i32),
    PauseDesktopControl,
    ResumeDesktopControl,
    StopDesktopControl,
    FlushRam(crate::platform::sys::memory::FlushMode),
    ToggleRamAlert,
    ToggleRamAlertMode,
    DropAdmin,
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
    pub lang: String,
    pub dev_mode: bool,
    pub ui_theme: CatppuccinFlavor,
    pub ui_accent: UiAccent,
    pub pet_display_name: String,
    pub online: bool,
    pub visible: bool,
    pub metrics_line: String,
    pub hotkey: String,
    pub focus_active: bool,
    pub dnd_remaining_min: Option<u32>,
    pub all_models_count: usize,
    pub current_is_favorite: bool,
    pub favorites: Vec<TrayPetItem>,
    pub ghost_mode: bool,
    pub always_on_top: bool,
    pub auto_hide_fullscreen: bool,
    pub pet_size: i32,
    pub avatar_rgba: Vec<u8>,
    pub avatar_side: usize,
    /// "running" | "reviewing" | "paused" while a Desktop Control session is live.
    pub desktop_ctl_state: Option<String>,
    pub sys_ram: crate::platform::sys::memory::RamSnapshot,
    pub sys_top_procs: Vec<crate::platform::sys::cleanup::TopProcessGroup>,
    pub ram_flush_busy: bool,
    pub ram_alert_enabled: bool,
    pub ram_alert_mode: String,
    pub ram_alert_used_pct: u8,
    pub ram_alert_avail_gb: f32,
    pub is_elevated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuPage {
    Main,
    MeetingDnd,
    Characters,
    DevTools,
    QuickSettings,
    System,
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

const LOGICAL_MENU_W: i32 = 338;

pub(super) fn compute_menu_raw_height(page: MenuPage, snap: &TrayMenuSnapshot) -> i32 {
    match page {
        MenuPage::Main => {
            let dnd_h = if snap.dnd_remaining_min.is_some() { 44 } else { 40 };
            let dev_h = if snap.dev_mode { 32 } else { 0 };
            let ctl_h = if snap.desktop_ctl_state.is_some() { 74 } else { 0 };
            126 + dnd_h + 32 + 32 + 6 + 32 + 32 + 32 + dev_h + ctl_h + 38 + 48
        }
        MenuPage::MeetingDnd => {
            let rows = if snap.dnd_remaining_min.is_some() { 4 } else { 3 };
            52 + rows * 32 + 16
        }
        MenuPage::Characters => 50 + 72 + (snap.favorites.len().max(1) as i32) * 32 + 12,
        MenuPage::DevTools => 50 + 58 + 6 + 3 * 32 + 12,
        MenuPage::QuickSettings => 52 + 3 * 32 + 4 + 8 + 34 + 12,
        MenuPage::System => {
            let rows = snap.sys_top_procs.len().clamp(1, 5) as i32;
            let admin_h = if snap.is_elevated { 34 } else { 0 };
            50 + 78 + 58 + 36 + 78 + admin_h + 22 + rows * 22 + 12
        }
    }
}

fn make_tray_fonts(scale: DpiScale) -> TrayFonts {
    TrayFonts {
        title: make_role_font(FontRole::Display, scale.dp(14), true),
        item: make_role_font(FontRole::Text, scale.dp(13), false),
        sub: make_role_font(FontRole::Text, scale.dp(12), false),
        mono: make_role_font(FontRole::Mono, scale.dp(12), true),
        badge: make_role_font(FontRole::Text, scale.dp(11), true),
    }
}

fn destroy_tray_fonts(fonts: &mut TrayFonts) {
    unsafe {
        for f in [
            &mut fonts.title,
            &mut fonts.item,
            &mut fonts.sub,
            &mut fonts.mono,
            &mut fonts.badge,
        ] {
            if !f.is_null() {
                DeleteObject(*f as _);
                *f = std::ptr::null_mut();
            }
        }
    }
}

struct MenuInner {
    hwnd: HWND,
    action_tx: Sender<TrayAction>,
    snap: Option<TrayMenuSnapshot>,
    palette: ThemePalette,
    page: MenuPage,
    scroll_y: i32,
    max_scroll: i32,
    hover_idx: Option<usize>,
    zones: Vec<HitZone>,
    scale: DpiScale,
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
        destroy_tray_fonts(&mut self.fonts);
    }
}

impl MenuInner {
    fn new(hwnd: HWND, action_tx: Sender<TrayAction>) -> Self {
        let scale = window_dpi_scale(hwnd);
        Self {
            hwnd,
            action_tx,
            snap: None,
            palette: ThemePalette::for_theme(CatppuccinFlavor::Mocha, UiAccent::Mauve),
            page: MenuPage::Main,
            scroll_y: 0,
            max_scroll: 0,
            hover_idx: None,
            zones: Vec::new(),
            scale,
            win_w: scale.dp(LOGICAL_MENU_W),
            win_h: scale.dp(360),
            anchor_pt: POINT { x: 0, y: 0 },
            canvas: Vec::new(),
            surf: None,
            tmask: GdiTextMask::new(scale.dp(380), scale.dp(40)),
            fonts: make_tray_fonts(scale),
            visible: false,
        }
    }

    fn update_dpi(&mut self, next: DpiScale) {
        if (next.0 - self.scale.0).abs() < 0.01 {
            return;
        }
        self.scale = next;
        self.win_w = next.dp(LOGICAL_MENU_W);
        destroy_tray_fonts(&mut self.fonts);
        self.fonts = make_tray_fonts(next);
        self.tmask = GdiTextMask::new(next.dp(380), next.dp(40));
        self.surf = None;
    }

    fn ctx(&mut self) -> TrayRenderCtx<'_> {
        TrayRenderCtx {
            canvas: &mut self.canvas,
            win_w: self.win_w,
            win_h: self.win_h,
            scale: self.scale,
            palette: self.palette,
            hover_idx: self.hover_idx,
            zones: &mut self.zones,
            tmask: &mut self.tmask,
            fonts: &self.fonts,
        }
    }

    fn work_rect(&self) -> RECT {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        unsafe {
            let hmon = MonitorFromPoint(self.anchor_pt, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                rc = mi.rcWork;
            }
        }
        rc
    }

    fn compute_height(&self) -> (i32, i32) {
        let sc = self.scale;
        let Some(snap) = &self.snap else {
            return (sc.dp(200), 0);
        };
        let raw_h = sc.dp(compute_menu_raw_height(self.page, snap));
        let rc = self.work_rect();
        let margin = sc.dp(10);
        let work_cap = (rc.bottom - rc.top - margin * 2).max(sc.dp(160));
        let max_h = sc.dp(640).min(work_cap);
        let clamped = raw_h.clamp(sc.dp(160), max_h);
        (clamped, (raw_h - clamped).max(0))
    }

    fn position_window(&self) {
        let rc = self.work_rect();
        let margin = self.scale.dp(10);
        let x = (self.anchor_pt.x - self.win_w / 2)
            .clamp(rc.left + margin, (rc.right - self.win_w - margin).max(rc.left + margin));
        let mut y = self.anchor_pt.y - self.win_h - margin;
        if y < rc.top + margin {
            y = self.anchor_pt.y + self.scale.dp(12);
        }
        y = y.clamp(rc.top + margin, (rc.bottom - self.win_h - margin).max(rc.top + margin));
        unsafe {
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, self.win_w, self.win_h, SWP_NOACTIVATE);
        }
    }

    fn render(&mut self) {
        let Some(snap) = self.snap.clone() else {
            return;
        };
        self.palette = ThemePalette::for_theme(snap.ui_theme, snap.ui_accent);
        if self.page == MenuPage::DevTools && !snap.dev_mode {
            self.page = MenuPage::Main;
            self.scroll_y = 0;
            self.hover_idx = None;
        }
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

        if let Some(mut pm) =
            PixmapMut::from_bytes(&mut self.canvas, self.win_w as u32, self.win_h as u32)
        {
            let pad = self.scale.dpf(2.0);
            let rad = self.scale.dpf(RAD_WINDOW);
            let r = (pad, pad, self.win_w as f32 - pad * 2.0, self.win_h as f32 - pad * 2.0);
            fill_rr(&mut pm, r, rad, with_alpha(self.palette.bg_mantle, 250));
            stroke_rr(&mut pm, r, rad, 1.0, self.palette.border_subtle);
        }

        match self.page {
            MenuPage::Main => self.build_main_zones(&snap),
            MenuPage::MeetingDnd => self.build_meeting_dnd_zones(&snap),
            MenuPage::Characters => self.build_characters_zones(&snap),
            MenuPage::DevTools => self.build_devtools_zones(&snap),
            MenuPage::QuickSettings => self.build_quick_settings_zones(&snap),
            MenuPage::System => self.build_system_zones(&snap),
        }

        self.present();
    }

    fn present(&mut self) {
        let Some(surf) = &mut self.surf else {
            return;
        };
        surf.present_rgba(&self.canvas);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe {
            GetWindowRect(self.hwnd, &mut rc);
        }
        present_layered_surface(self.hwnd, surf, POINT { x: rc.left, y: rc.top });
    }

    fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.hover_idx = None;
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.surf = None;
        self.canvas.clear();
        self.canvas.shrink_to_fit();
        self.tmask.clear_cache();
        self.snap = None;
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
                LOGICAL_MENU_W,
                360,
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
            st.update_dpi(window_dpi_scale(self.hwnd));
            st.render();
            st.position_window();
            let post_dpi = window_dpi_scale(self.hwnd);
            if (post_dpi.0 - st.scale.0).abs() >= 0.01 {
                st.update_dpi(post_dpi);
                st.render();
                st.position_window();
            }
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

    pub fn dump_snapshot_png(
        &self,
        snap: TrayMenuSnapshot,
        out_path: &std::path::Path,
    ) -> Result<(), String> {
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *mut MenuInner;
            if ptr.is_null() {
                return Err("tray_menu inner is null".into());
            }
            let st = &mut *ptr;
            st.snap = Some(snap);
            st.page = MenuPage::Main;
            st.scroll_y = 0;
            st.hover_idx = None;
            st.render();
            let png = crate::platform::desktop_ctl::capture::encode_rgba_png(
                &st.canvas,
                st.win_w as u32,
                st.win_h as u32,
            )
            .map_err(|e| e.to_string())?;
            if let Some(p) = out_path.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            std::fs::write(out_path, png).map_err(|e| e.to_string())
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
        let step_sz = self.scale.dp(32);
        let step = if delta > 0 { -step_sz } else { step_sz };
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
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            st.update_dpi(DpiScale::from_dpi(new_dpi));
            if st.visible {
                st.render();
                st.position_window();
            }
            0
        }
        WM_KEYDOWN => {
            st.handle_keydown(wparam);
            0
        }
        WM_MOUSEMOVE => {
            st.handle_mousemove(lparam);
            0
        }
        WM_MOUSEWHEEL => {
            st.handle_mousewheel(wparam);
            0
        }
        WM_LBUTTONDOWN => 0,
        WM_LBUTTONUP | WM_RBUTTONUP => {
            st.handle_click(lparam);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snap(dev_mode: bool, dnd_remaining_min: Option<u32>) -> TrayMenuSnapshot {
        TrayMenuSnapshot {
            lang: "vi".into(),
            dev_mode,
            ui_theme: CatppuccinFlavor::Mocha,
            ui_accent: UiAccent::Mauve,
            pet_display_name: "Amiya".into(),
            online: true,
            visible: true,
            metrics_line: "5H 33% · 200K 0%".into(),
            hotkey: "Ctrl+Shift+1".into(),
            focus_active: false,
            dnd_remaining_min,
            all_models_count: 12,
            current_is_favorite: false,
            favorites: vec![
                TrayPetItem { id: "a".into(), label: "Amiya".into(), active: true },
                TrayPetItem { id: "b".into(), label: "Kal'tsit".into(), active: false },
            ],
            ghost_mode: false,
            always_on_top: true,
            auto_hide_fullscreen: true,
            pet_size: 152,
            avatar_rgba: Vec::new(),
            avatar_side: 0,
            desktop_ctl_state: None,
            sys_ram: crate::platform::sys::memory::RamSnapshot::default(),
            sys_top_procs: Vec::new(),
            ram_flush_busy: false,
            ram_alert_enabled: false,
            ram_alert_mode: "percent".into(),
            ram_alert_used_pct: 85,
            ram_alert_avail_gb: 2.0,
            is_elevated: false,
        }
    }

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

    #[test]
    fn test_main_height_slim_and_dev_mode_gating() {
        let h_off = compute_menu_raw_height(MenuPage::Main, &sample_snap(false, None));
        let h_dnd = compute_menu_raw_height(MenuPage::Main, &sample_snap(false, Some(30)));
        assert!(h_off <= 440, "expected <= 440dp when dev_mode=false, got {h_off}");
        assert!(h_dnd <= 440, "expected <= 440dp when dev_mode=false with DND, got {h_dnd}");

        let h_dev = compute_menu_raw_height(MenuPage::Main, &sample_snap(true, None));
        assert_eq!(h_dev - h_off, 32, "dev_mode should add exactly 1 row (32dp)");
    }

    #[test]
    fn test_characters_and_devtools_page_navigation() {
        let daily = pages::main_menu_pages(false);
        assert!(daily.contains(&MenuPage::Characters));
        assert!(daily.contains(&MenuPage::System));
        assert!(daily.contains(&MenuPage::QuickSettings));
        assert!(!daily.contains(&MenuPage::DevTools));

        let dev = pages::main_menu_pages(true);
        assert!(dev.contains(&MenuPage::Characters));
        assert!(dev.contains(&MenuPage::DevTools));

        let snap = sample_snap(true, None);
        assert!(compute_menu_raw_height(MenuPage::Characters, &snap) > 160);
        assert!(compute_menu_raw_height(MenuPage::DevTools, &snap) > 160);
    }
}
