mod pages;
mod render;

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

pub use render::render_tray_icon_rgba;
use render::{with_alpha, TrayFonts, TrayRenderCtx};
use crate::platform::gfx::{
    fill_rr, make_role_font, present_layered_surface, stroke_rr, wide_null, window_dpi_scale,
    DibSurface, FontRole, GdiTextMask, RectI,
};
use crate::ui::theme::{DpiScale, BG_RAIL, BORDER_INSET, RAD_WINDOW};

#[derive(Debug, Clone)]
pub enum TrayAction {
    ToggleVisible,
    OpenStudio,
    QuickChat,
    ToggleFocusTimer,
    ThrowProp,
    SetMeetingDnd(i32),
    OpenIde,
    OpenGemini,
    ForceReconnectMcp,
    ToggleCurrentFavorite,
    RandomModel,
    SelectPet(String, String),
    SetPetAction(Option<String>),
    AddRandomCompanion,
    GatherCompanions,
    ShuffleSwarmModels,
    ClearCompanions,
    RemoveCompanion(String),
    ToggleRoam,
    TogglePhysics,
    ToggleBubble,
    ToggleGhost,
    ToggleTopmost,
    ToggleFullscreenHide,
    ToggleCaptureExclude,
    ToggleStartup,
    SetSize(i32),
    SetHudStyle(String),
    PauseDesktopControl,
    ResumeDesktopControl,
    StopDesktopControl,
    Quit,
}

#[derive(Debug, Clone)]
pub struct TrayPetItem {
    pub id: String,
    pub label: String,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct TrayActionItem {
    pub clip: String,
    pub label: String,
    pub duration_sec: f32,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct TrayMenuSnapshot {
    pub lang: String,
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
    pub pinned_action: Option<String>,
    pub actions: Vec<TrayActionItem>,
    pub companions: Vec<TrayPetItem>,
    pub max_companions: usize,
    pub free_roam: bool,
    pub window_physics: bool,
    pub show_bubble: bool,
    pub ghost_mode: bool,
    pub always_on_top: bool,
    pub auto_hide_fullscreen: bool,
    pub capture_exclude_pet: bool,
    pub windows_startup: bool,
    pub pet_size: i32,
    pub hud_style: String,
    pub avatar_rgba: Vec<u8>,
    pub avatar_side: usize,
    /// "running" | "reviewing" | "paused" while a PRTS-Dive session is live.
    pub desktop_ctl_state: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuPage {
    Main,
    MeetingDnd,
    Favorites,
    Actions,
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

const LOGICAL_MENU_W: i32 = 348;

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
            page: MenuPage::Main,
            scroll_y: 0,
            max_scroll: 0,
            hover_idx: None,
            zones: Vec::new(),
            scale,
            win_w: scale.dp(LOGICAL_MENU_W),
            win_h: scale.dp(420),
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
        let raw_h = match self.page {
            MenuPage::Main => {
                let base = if snap.dnd_remaining_min.is_some() { 598 } else { 594 };
                sc.dp(base + if snap.desktop_ctl_state.is_some() { 66 } else { 0 })
            }
            MenuPage::MeetingDnd => {
                let rows = if snap.dnd_remaining_min.is_some() { 4 } else { 3 };
                sc.dp(52 + rows * 32 + 16)
            }
            MenuPage::Favorites => sc.dp(50 + 40 + (snap.favorites.len().max(1) as i32) * 32 + 12),
            MenuPage::Actions => sc.dp(50 + 40 + (snap.actions.len().max(1) as i32) * 32 + 12),
            MenuPage::Companions => sc.dp(50 + 132 + (snap.companions.len() as i32) * 32 + 12),
            MenuPage::Settings => sc.dp(50 + 8 * 32 + 92 + 12),
        };
        let rc = self.work_rect();
        let margin = sc.dp(10);
        let work_cap = (rc.bottom - rc.top - margin * 2).max(sc.dp(160));
        let max_h = sc.dp(600).min(work_cap);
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
            let pad = self.scale.dpf(2.0);
            let rad = self.scale.dpf(RAD_WINDOW);
            let r = (pad, pad, self.win_w as f32 - pad * 2.0, self.win_h as f32 - pad * 2.0);
            fill_rr(&mut pm, r, rad, with_alpha(BG_RAIL, 250));
            stroke_rr(&mut pm, r, rad, 1.0, BORDER_INSET);
        }

        match self.page {
            MenuPage::Main => self.build_main_zones(&snap),
            MenuPage::MeetingDnd => self.build_meeting_dnd_zones(&snap),
            MenuPage::Favorites => self.build_favorites_zones(&snap),
            MenuPage::Actions => self.build_actions_zones(&snap),
            MenuPage::Companions => self.build_companions_zones(&snap),
            MenuPage::Settings => self.build_settings_zones(&snap),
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

    pub fn dump_snapshot_png(&self, snap: TrayMenuSnapshot, out_path: &std::path::Path) -> Result<(), String> {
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
