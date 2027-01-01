use tiny_skia::PixmapMut;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowRect, LoadCursorW,
    RegisterClassW, SetCursor, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, IDC_HAND, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SW_HIDE, SW_SHOWNOACTIVATE, WM_LBUTTONUP, WM_MOUSEMOVE, WM_SETCURSOR, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::engine::physics::ScreenMetrics;
use crate::platform::gfx::{
    fill_rr, fill_rr_border, make_role_font, present_layered_surface, wide_null,
    window_dpi_scale, DibSurface, FontRole, GdiTextMask, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::{CatppuccinFlavor, DpiScale, ThemePalette, UiAccent, RAD_CTRL};

const DOCK_PILL_W_DP: i32 = 140;
const DOCK_PILL_W_COMPANION_DP: i32 = 172;
const DOCK_PILL_H_DP: i32 = 36;
const TOOLTIP_H_DP: i32 = 24;
const DOCK_BTN_DP: i32 = 28;
const DOCK_GAP_DP: i32 = 4;
const DOCK_PAD_X_DP: i32 = 8;
const SHADOW_PAD_DP: i32 = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverDockCmd {
    QuickChat,
    ToggleGhost,
    ToggleFocusMode,
    RescuePet,
    OpenStudio,
}

struct HoverDockInner {
    scale: DpiScale,
    ui_theme: CatppuccinFlavor,
    ui_accent: UiAccent,
    hover_idx: Option<usize>,
    tracking_leave: bool,
    language: String,
    ghost_mode: bool,
    has_companions: bool,
    pomodoro_active: bool,
    focus_mode_active: bool,
    encounter_requested: bool,
    pomodoro_toggle_requested: bool,
    throw_prop_requested: bool,
    cmds: Vec<HoverDockCmd>,
    dirty: bool,
}

impl HoverDockInner {
    fn btn_count(&self) -> usize {
        if self.has_companions { 5 } else { 4 }
    }

    fn pill_w_dp(&self) -> i32 {
        if self.has_companions { DOCK_PILL_W_COMPANION_DP } else { DOCK_PILL_W_DP }
    }

    fn tooltip_h_px(&self) -> i32 {
        self.scale.dp(TOOLTIP_H_DP)
    }

    /// Unified button rectangle in DibSurface coordinates (includes `tooltip_h_px` offset).
    fn btn_rect(&self, idx: usize) -> (f32, f32, f32, f32) {
        let tip_h = self.scale.dpf(TOOLTIP_H_DP as f32);
        let pad_s = self.scale.dpf(SHADOW_PAD_DP as f32);
        let pad_x = self.scale.dpf(DOCK_PAD_X_DP as f32);
        let btn = self.scale.dpf(DOCK_BTN_DP as f32);
        let gap = self.scale.dpf(DOCK_GAP_DP as f32);
        let pill_h = self.scale.dpf(DOCK_PILL_H_DP as f32);
        let x = pad_s + pad_x + (idx as f32) * (btn + gap);
        let y = tip_h + pad_s + (pill_h - btn) * 0.5;
        (x, y, btn, btn)
    }

    fn hit_test(&self, lx: i32, ly: i32) -> Option<usize> {
        let fx = lx as f32;
        let fy = ly as f32;
        for i in 0..self.btn_count() {
            let (bx, by, bw, bh) = self.btn_rect(i);
            if fx >= bx && fx <= bx + bw && fy >= by && fy <= by + bh {
                return Some(i);
            }
        }
        None
    }

    fn tooltip_label(&self, idx: usize) -> &'static str {
        let lang = &self.language;
        match idx {
            0 => crate::core::i18n::tr(lang, "Talk · Chat nhanh", "Talk · Quick Chat", "对话 · 快捷聊天"),
            1 => crate::core::i18n::tr(lang, "Click-through · Xuyên chuột", "Click-through", "穿透模式"),
            2 => crate::core::i18n::tr(lang, "Boss / Focus Mode · Pose", "Boss / Focus Mode", "专注 / 老板模式"),
            3 => crate::core::i18n::tr(lang, "Mở Studio", "Open Studio", "打开工坊"),
            4 => crate::core::i18n::tr(lang, "Cứu Pet · Tương tác đàn", "Rescue Pet · Squad", "召回宠物 · 互动"),
            _ => "",
        }
    }
}

pub struct HoverDockOverlay {
    hinstance: HINSTANCE,
    hwnd: HWND,
    surface: DibSurface,
    rgba: Vec<u8>,
    tmask: GdiTextMask,
    tip_font: HFONT,
    tip_font_scale: DpiScale,
    visible: bool,
    capture_excluded: bool,
    last_pos: (i32, i32),
    inner: Box<HoverDockInner>,
}

impl Drop for HoverDockOverlay {
    fn drop(&mut self) {
        if !self.tip_font.is_null() {
            unsafe { DeleteObject(self.tip_font as _) };
            self.tip_font = std::ptr::null_mut();
        }
        if !self.hwnd.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }
}

impl HoverDockOverlay {
    pub fn new(hinstance: HINSTANCE, capture_excluded: bool) -> Self {
        let scale = DpiScale::DEFAULT;
        Self {
            hinstance,
            hwnd: std::ptr::null_mut(),
            surface: DibSurface::empty(),
            rgba: Vec::new(),
            tmask: GdiTextMask::new(scale.dp(220), scale.dp(28)),
            tip_font: make_role_font(FontRole::Text, scale.dp(11), true),
            tip_font_scale: scale,
            visible: false,
            capture_excluded,
            last_pos: (i32::MIN, i32::MIN),
            inner: Box::new(HoverDockInner {
                scale,
                ui_theme: CatppuccinFlavor::Mocha,
                ui_accent: UiAccent::Mauve,
                hover_idx: None,
                tracking_leave: false,
                language: "vi".to_string(),
                ghost_mode: false,
                has_companions: false,
                pomodoro_active: false,
                focus_mode_active: false,
                encounter_requested: false,
                pomodoro_toggle_requested: false,
                throw_prop_requested: false,
                cmds: Vec::new(),
                dirty: true,
            }),
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn contains_cursor(&self, pt: POINT) -> bool {
        if !self.visible || self.hwnd.is_null() {
            return false;
        }
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetWindowRect(self.hwnd, &mut rc) } == 0 {
            return false;
        }
        point_in_pill_rect(pt.x, pt.y, rc.left, rc.top, rc.right, rc.bottom, self.inner.tooltip_h_px())
    }

    pub fn drain_cmds(&mut self) -> Vec<HoverDockCmd> {
        std::mem::take(&mut self.inner.cmds)
    }

    pub fn set_language(&mut self, lang: &str) {
        if self.inner.language != lang {
            self.inner.language = lang.to_string();
            self.inner.dirty = true;
        }
    }

    pub fn set_theme(&mut self, flavor: CatppuccinFlavor, accent: UiAccent) {
        if self.inner.ui_theme != flavor || self.inner.ui_accent != accent {
            self.inner.ui_theme = flavor;
            self.inner.ui_accent = accent;
            self.inner.dirty = true;
            if self.visible && !self.hwnd.is_null() {
                self.render_dock();
                self.inner.dirty = false;
                present_layered_surface(self.hwnd, &self.surface, POINT { x: self.last_pos.0, y: self.last_pos.1 });
            }
        }
    }

    pub fn set_has_companions(&mut self, has_companions: bool) {
        if self.inner.has_companions != has_companions {
            self.inner.has_companions = has_companions;
            self.inner.hover_idx = None;
            self.inner.dirty = true;
        }
    }

    pub fn take_encounter_requested(&mut self) -> bool {
        std::mem::take(&mut self.inner.encounter_requested)
    }

    pub fn set_pomodoro_active(&mut self, active: bool) {
        if self.inner.pomodoro_active != active {
            self.inner.pomodoro_active = active;
            self.inner.dirty = true;
        }
    }

    pub fn set_focus_mode_active(&mut self, active: bool) {
        if self.inner.focus_mode_active != active {
            self.inner.focus_mode_active = active;
            self.inner.dirty = true;
        }
    }

    pub fn take_pomodoro_toggle_requested(&mut self) -> bool {
        std::mem::take(&mut self.inner.pomodoro_toggle_requested)
    }

    #[cfg(test)]
    pub fn request_throw_prop(&mut self) {
        self.inner.throw_prop_requested = true;
    }

    pub fn take_throw_prop_requested(&mut self) -> bool {
        std::mem::take(&mut self.inner.throw_prop_requested)
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        self.inner.hover_idx = None;
        self.inner.tracking_leave = false;
        if !self.hwnd.is_null() {
            unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
        self.surface = DibSurface::empty();
        self.rgba.clear();
        self.rgba.shrink_to_fit();
        self.tmask.clear_cache();
        self.inner.dirty = true;
    }

    pub fn show_at(
        &mut self,
        anchor_cx: i32,
        anchor_top_y: i32,
        anchor_bot_y: i32,
        scr: &ScreenMetrics,
        ghost_mode: bool,
        _has_favorites: bool,
    ) {
        self.ensure_window();
        if self.hwnd.is_null() {
            return;
        }
        let scale = window_dpi_scale(self.hwnd);
        if self.inner.scale != scale {
            self.inner.scale = scale;
            self.inner.dirty = true;
        }
        if self.tip_font_scale != scale {
            if !self.tip_font.is_null() {
                unsafe { DeleteObject(self.tip_font as _) };
            }
            self.tip_font = make_role_font(FontRole::Text, scale.dp(11), true);
            self.tmask = GdiTextMask::new(scale.dp(220), scale.dp(28));
            self.tip_font_scale = scale;
            self.inner.dirty = true;
        }
        if self.inner.ghost_mode != ghost_mode {
            self.inner.ghost_mode = ghost_mode;
            self.inner.dirty = true;
        }

        let win_w = scale.dp(self.inner.pill_w_dp() + SHADOW_PAD_DP * 2);
        let win_h = scale.dp(TOOLTIP_H_DP + DOCK_PILL_H_DP + SHADOW_PAD_DP * 2);
        if self.surface.w != win_w || self.surface.h != win_h {
            self.surface = DibSurface::new(win_w, win_h);
            self.rgba.resize((win_w as usize) * (win_h as usize) * 4, 0);
            self.inner.dirty = true;
        }

        let gap = scale.dp(4);
        let min_x = scr.work_left + 4;
        let max_x = (scr.work_right - win_w - 4).max(min_x);
        let x = (anchor_cx - win_w / 2).clamp(min_x, max_x);
        let y = compute_dock_y(
            anchor_top_y,
            anchor_bot_y,
            win_h,
            self.inner.tooltip_h_px(),
            gap,
            scr.work_top,
            scr.work_bottom,
        );

        if self.inner.dirty {
            self.render_dock();
            self.inner.dirty = false;
            present_layered_surface(self.hwnd, &self.surface, POINT { x, y });
            self.last_pos = (x, y);
        } else if self.last_pos != (x, y) {
            unsafe {
                SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
            }
            self.last_pos = (x, y);
        }

        if !self.visible {
            self.visible = true;
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, win_w, win_h, SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE_IF_SAME(false));
            }
        }
    }

    fn ensure_window(&mut self) {
        if !self.hwnd.is_null() {
            return;
        }
        unsafe {
            let cls = wide_null("RustPetHoverDock");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(hover_dock_wnd_proc),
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
            let title = wide_null("Pet Hover Dock");
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                self.surface.w,
                self.surface.h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self.hinstance,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *self.inner as *mut HoverDockInner as isize);
                self.hwnd = hwnd;
                crate::platform::desktop_ctl::capture::set_exclude_from_capture(hwnd, self.capture_excluded);
            }
        }
    }

    /// Toggles WDA_EXCLUDEFROMCAPTURE following the `captureExcludePet` setting.
    pub fn set_capture_excluded(&mut self, exclude: bool) {
        self.capture_excluded = exclude;
        if !self.hwnd.is_null() {
            crate::platform::desktop_ctl::capture::set_exclude_from_capture(self.hwnd, exclude);
        }
    }

    fn render_dock(&mut self) {
        let w = self.surface.w;
        let h = self.surface.h;
        render_dock_rgba(
            &mut self.rgba,
            &mut self.tmask,
            self.tip_font,
            &self.inner,
            w,
            h,
        );
        self.surface.present_rgba(&self.rgba);
    }

    /// Renders an off-screen sample PNG of the hover dock pill for visual QA.
    pub fn dump_sample_png(
        &self,
        out_path: &std::path::Path,
        flavor: CatppuccinFlavor,
        accent: UiAccent,
        lang: &str,
    ) -> Result<(), String> {
        let scale = self.inner.scale;
        let sample = HoverDockInner {
            scale,
            ui_theme: flavor,
            ui_accent: accent,
            hover_idx: Some(0),
            tracking_leave: false,
            language: lang.to_string(),
            ghost_mode: false,
            has_companions: self.inner.has_companions,
            pomodoro_active: true,
            focus_mode_active: self.inner.focus_mode_active,
            encounter_requested: false,
            pomodoro_toggle_requested: false,
            throw_prop_requested: false,
            cmds: Vec::new(),
            dirty: false,
        };
        let win_w = scale.dp(sample.pill_w_dp() + SHADOW_PAD_DP * 2);
        let win_h = scale.dp(TOOLTIP_H_DP + DOCK_PILL_H_DP + SHADOW_PAD_DP * 2);
        let mut rgba = vec![0u8; (win_w as usize) * (win_h as usize) * 4];
        let mut tmask = GdiTextMask::new(scale.dp(220), scale.dp(28));
        let font = make_role_font(FontRole::Text, scale.dp(11), true);
        render_dock_rgba(&mut rgba, &mut tmask, font, &sample, win_w, win_h);
        if !font.is_null() {
            unsafe { DeleteObject(font as _) };
        }
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| format!("mkdir failed: {e}"))?;
            }
        }
        let png = crate::platform::desktop_ctl::capture::encode_rgba_png(&rgba, win_w as u32, win_h as u32)
            .map_err(|e| format!("encode_rgba_png failed: {e}"))?;
        std::fs::write(out_path, png).map_err(|e| format!("write failed: {e}"))
    }
}

fn render_dock_rgba(
    rgba: &mut [u8],
    tmask: &mut GdiTextMask,
    tip_font: HFONT,
    inner: &HoverDockInner,
    surf_w: i32,
    surf_h: i32,
) {
    let w = surf_w as u32;
    let h = surf_h as u32;
    rgba.fill(0);
    let p = ThemePalette::for_theme(inner.ui_theme, inner.ui_accent);
    let scale = inner.scale;
    let tip_h = scale.dpf(TOOLTIP_H_DP as f32);
    let pad = scale.dpf(SHADOW_PAD_DP as f32);
    let pill_w = scale.dpf(inner.pill_w_dp() as f32);
    let pill_h = scale.dpf(DOCK_PILL_H_DP as f32);

    let tip_draw = inner.hover_idx.and_then(|idx| {
        let lbl = inner.tooltip_label(idx);
        if lbl.is_empty() || tip_font.is_null() {
            return None;
        }
        let (bx, _, bw, _) = inner.btn_rect(idx);
        let max_tw = (surf_w - scale.dp(12)).max(24);
        let trunc = tmask.truncate(tip_font, lbl, max_tw);
        let (tw, th) = tmask.measure(tip_font, &trunc);
        let pw = (tw + scale.dp(12)).min(surf_w - 4);
        let ph = (scale.dp(TOOLTIP_H_DP - 4)).max(th + 4);
        let cx = (bx + bw * 0.5).round() as i32;
        let px = (cx - pw / 2).clamp(2, (surf_w - pw - 2).max(2));
        let py = ((tip_h.round() as i32 - ph) / 2).max(1);
        Some((trunc, RectI::new(px, py, pw, ph), tw, th))
    });

    if let Some(mut pm) = PixmapMut::from_bytes(rgba, w, h) {
        if let Some((_, tr, _, _)) = &tip_draw {
            fill_rr_border(
                &mut pm,
                (tr.x as f32, tr.y as f32, tr.w as f32, tr.h as f32),
                scale.dpf(RAD_CTRL),
                p.bg_surface0,
                p.border_control,
            );
        }

        let pill_rect = (pad, tip_h + pad, pill_w, pill_h);
        // U2.1: Zero Colored Borders (RAD_CTRL = 4px + 1px neutral border_subtle).
        fill_rr_border(&mut pm, pill_rect, scale.dpf(RAD_CTRL), p.bg_mantle, p.border_subtle);

        let mut icons = vec![
            IconKind::Chat,
            IconKind::Eye(!inner.ghost_mode),
            IconKind::Clock,
            IconKind::Sliders,
        ];
        if inner.has_companions {
            icons.push(IconKind::Users);
        }
        let icon_sz = scale.dpf(15.0);
        for (i, kind) in icons.iter().enumerate() {
            let (bx, by, bw, bh) = inner.btn_rect(i);
            let cx = bx + bw * 0.5;
            let cy = by + bh * 0.5;
            let hovered = inner.hover_idx == Some(i);
            let active = (i == 1 && inner.ghost_mode)
                || (i == 2 && (inner.focus_mode_active || inner.pomodoro_active));
            let brect = (bx, by, bw, bh);
            let brad = scale.dpf(RAD_CTRL);

            if hovered {
                fill_rr(&mut pm, brect, brad, p.bg_surface1);
            } else if active {
                fill_rr_border(&mut pm, brect, brad, p.bg_surface0, p.border_subtle);
            }
            let fg = if hovered || active { p.accent_soft_fg } else { p.ink_secondary };
            draw_icon(&mut pm, *kind, cx, cy, icon_sz, fg);
        }
    }

    if let Some((trunc, tr, tw, th)) = tip_draw {
        tmask.draw_text_clipped(
            rgba,
            (surf_w as usize, surf_h as usize),
            (tip_font, p.ink_primary),
            &trunc,
            (tr.x + (tr.w - tw) / 2, tr.y + (tr.h - th) / 2),
            tr,
        );
    }
}

/// Returns true only when `(pt_x, pt_y)` lies inside the bottom pill strip (excluding transparent top tooltip strip).
pub(crate) fn point_in_pill_rect(
    pt_x: i32,
    pt_y: i32,
    win_left: i32,
    win_top: i32,
    win_right: i32,
    win_bottom: i32,
    tooltip_h_px: i32,
) -> bool {
    pt_x >= win_left && pt_x <= win_right && pt_y >= win_top + tooltip_h_px && pt_y <= win_bottom
}

/// Places HoverDock below the pet when bottom clearance is >= `pill_h + 12px`,
/// compensating for the transparent `tooltip_h_px` strip above the pill so the pill stays snug under the pet.
pub(crate) fn compute_dock_y(
    anchor_top_y: i32,
    anchor_bot_y: i32,
    dock_h: i32,
    tooltip_h_px: i32,
    gap: i32,
    work_top: i32,
    work_bottom: i32,
) -> i32 {
    let pill_h = (dock_h - tooltip_h_px).max(1);
    let near_bottom = (work_bottom - anchor_bot_y) < (pill_h + 12);
    let raw_y = if near_bottom {
        anchor_top_y - dock_h - gap
    } else {
        (anchor_bot_y + gap - tooltip_h_px).max(work_top)
    };
    let min_y = work_top;
    let max_y = (work_bottom - dock_h - 4).max(min_y);
    raw_y.clamp(min_y, max_y)
}

#[allow(non_snake_case)]
const fn SWP_NOMOVE_IF_SAME(_same: bool) -> u32 {
    windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
}

unsafe extern "system" fn hover_dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HoverDockInner;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let inner = &mut *ptr;
    match msg {
        WM_MOUSEMOVE => {
            if !inner.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme) != 0 {
                    inner.tracking_leave = true;
                }
            }
            let lx = (lparam as u32 & 0xFFFF) as i16 as i32;
            let ly = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
            let hit = inner.hit_test(lx, ly);
            if hit != inner.hover_idx {
                inner.hover_idx = hit;
                inner.dirty = true;
            }
            0
        }
        WM_MOUSELEAVE => {
            inner.tracking_leave = false;
            if inner.hover_idx.take().is_some() {
                inner.dirty = true;
            }
            0
        }
        WM_SETCURSOR => {
            let cur = if inner.hover_idx.is_some() { IDC_HAND } else { IDC_ARROW };
            SetCursor(LoadCursorW(std::ptr::null_mut(), cur));
            1
        }
        WM_LBUTTONUP => {
            let lx = (lparam as u32 & 0xFFFF) as i16 as i32;
            let ly = ((lparam as u32 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(idx) = inner.hit_test(lx, ly) {
                match idx {
                    0 => inner.cmds.push(HoverDockCmd::QuickChat),
                    1 => inner.cmds.push(HoverDockCmd::ToggleGhost),
                    2 => {
                        inner.pomodoro_toggle_requested = true;
                        inner.cmds.push(HoverDockCmd::ToggleFocusMode);
                    }
                    3 => inner.cmds.push(HoverDockCmd::OpenStudio),
                    4 if inner.has_companions => {
                        inner.encounter_requested = true;
                        inner.cmds.push(HoverDockCmd::RescuePet);
                    }
                    _ => {}
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::{compute_dock_y, point_in_pill_rect, DOCK_PILL_W_COMPANION_DP, DOCK_PILL_W_DP, TOOLTIP_H_DP};

    #[test]
    fn test_hover_dock_flips_above_when_near_taskbar_and_offsets_tooltip_below() {
        // dock_h = 24 (tooltip) + 36 (pill) + 4 (shadow) = 64
        let y_near = compute_dock_y(900, 1032, 64, TOOLTIP_H_DP, 4, 0, 1040);
        assert_eq!(y_near, 900 - 64 - 4);

        // High on a window ledge: pill top sits at anchor_bot_y + gap, so window y = anchor_bot_y + gap - tooltip_h
        let y_high = compute_dock_y(500, 640, 64, TOOLTIP_H_DP, 4, 0, 1040);
        assert_eq!(y_high, 640 + 4 - TOOLTIP_H_DP);
    }

    #[test]
    fn test_hover_dock_wave6_buttons_and_tray_prop_flag() {
        let mut dock = super::HoverDockOverlay::new(std::ptr::null_mut(), true);
        assert_eq!(dock.inner.btn_count(), 4);
        assert_eq!(dock.inner.pill_w_dp(), DOCK_PILL_W_DP);
        dock.set_has_companions(true);
        assert_eq!(dock.inner.btn_count(), 5);
        assert_eq!(dock.inner.pill_w_dp(), DOCK_PILL_W_COMPANION_DP);
        dock.inner.pomodoro_toggle_requested = true;
        assert!(dock.take_pomodoro_toggle_requested());
        assert!(!dock.take_pomodoro_toggle_requested());
        dock.request_throw_prop();
        assert!(dock.take_throw_prop_requested());
        assert!(!dock.take_throw_prop_requested());
    }

    #[test]
    fn test_hover_dock_tooltip_strip_ignored_by_hit_test_and_contains_cursor() {
        let dock = super::HoverDockOverlay::new(std::ptr::null_mut(), true);
        let (bx, by, bw, bh) = dock.inner.btn_rect(0);
        // Transparent tooltip area above pill must NOT hit buttons or cursor containment
        assert_eq!(dock.inner.hit_test((bx + bw * 0.5) as i32, TOOLTIP_H_DP / 2), None);
        assert!(!point_in_pill_rect(120, 110, 100, 100, 244, 164, TOOLTIP_H_DP));
        // Inside pill strip hits button 0 and returns true for contains_cursor
        assert_eq!(dock.inner.hit_test((bx + bw * 0.5) as i32, (by + bh * 0.5) as i32), Some(0));
        assert!(point_in_pill_rect(120, 100 + TOOLTIP_H_DP + 10, 100, 100, 244, 164, TOOLTIP_H_DP));
    }

    #[test]
    fn test_hover_dock_tooltip_labels_follow_i18n_language() {
        let mut dock = super::HoverDockOverlay::new(std::ptr::null_mut(), true);
        dock.set_language("en");
        assert_eq!(dock.inner.tooltip_label(0), "Talk · Quick Chat");
        assert_eq!(dock.inner.tooltip_label(4), "Rescue Pet · Squad");
        dock.set_language("zh");
        assert_eq!(dock.inner.tooltip_label(0), "对话 · 快捷聊天");
        assert_eq!(dock.inner.tooltip_label(2), "专注 / 老板模式");
        dock.set_language("vi");
        assert_eq!(dock.inner.tooltip_label(0), "Talk · Chat nhanh");
    }

    #[test]
    fn test_hover_dock_lazy_surface_and_release_on_hide() {
        let mut dock = super::HoverDockOverlay::new(std::ptr::null_mut(), true);
        // Lazy init: empty surface and zero-capacity RGBA buffer
        assert_eq!(dock.surface.w, 0);
        assert_eq!(dock.surface.h, 0);
        assert_eq!(dock.rgba.capacity(), 0);

        // Simulate open + populated buffers & glyph cache, then hide()
        dock.visible = true;
        dock.surface = crate::platform::gfx::DibSurface::new(64, 32);
        dock.rgba = vec![255u8; 64 * 32 * 4];
        dock.tmask.draw_text(&mut dock.rgba, (64, 32), dock.tip_font, "Hi", (0, 0), [255, 255, 255, 255]);
        dock.hide();

        assert!(!dock.visible);
        assert_eq!(dock.surface.w, 0);
        assert_eq!(dock.surface.h, 0);
        assert_eq!(dock.rgba.len(), 0);
        assert_eq!(dock.rgba.capacity(), 0);
        assert_eq!(dock.tmask.cache_len(), 0);
        assert_eq!(dock.tmask.cache_bytes(), 0);
    }
}