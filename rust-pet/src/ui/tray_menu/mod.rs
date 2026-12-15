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
    SWP_NOACTIVATE, SW_HIDE, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub use render::render_tray_icon_rgba;
use render::{TrayFonts, TrayRenderCtx};
use crate::platform::gfx::{
    fill_rr, make_font, present_layered_surface, stroke_rr, wide_null, DibSurface, GdiTextMask,
    RectI,
};

#[derive(Debug, Clone)]
pub enum TrayAction {
    ToggleVisible,
    OpenStudio,
    QuickChat,
    ToggleFocusTimer,
    OpenIde,
    OpenGemini,
    ToggleCurrentFavorite,
    RandomModel,
    SelectPet(String, String),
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
    pub lang: String,
    pub pet_display_name: String,
    pub online: bool,
    pub visible: bool,
    pub metrics_line: String,
    pub hotkey: String,
    pub focus_active: bool,
    pub all_models_count: usize,
    pub current_is_favorite: bool,
    pub favorites: Vec<TrayPetItem>,
    pub profiles: Vec<TrayPetItem>,
    pub companions: Vec<TrayPetItem>,
    pub max_companions: usize,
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
            MenuPage::Favorites => 50 + 40 + (snap.favorites.len().max(1) as i32) * 32 + 12,
            MenuPage::Profiles => 50 + (snap.profiles.len().max(1) as i32) * 32 + 12,
            MenuPage::Companions => 50 + 132 + (snap.companions.len() as i32) * 32 + 12,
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
            MenuPage::Favorites => self.build_favorites_zones(&snap),
            MenuPage::Profiles => self.build_pet_list_zones(
                &snap,
                Self::tr(&snap, "Nhân vật Custom Pose", "Custom Pose Characters", "自定义动作角色"),
                &snap.profiles,
                Self::tr(&snap, "Chưa có profile Custom Pose", "No Custom Pose profiles yet", "暂无自定义动作配置"),
            ),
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
