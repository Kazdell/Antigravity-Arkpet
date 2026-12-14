mod render;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, HFONT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_MENU,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW,
    GetWindowLongW, GetWindowRect, LoadCursorW, RegisterClassW, SetWindowLongPtrW, SetWindowLongW,
    SetWindowPos, ShowWindow, CS_DBLCLKS, GWL_EXSTYLE, GWLP_USERDATA, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE,
    WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::engine::catalog::CatalogVariant as CatalogEntry;
use crate::engine::physics::{query_screen_metrics, PetPhysics, ScreenMetrics, StepCtx, WindowBarrier};
use crate::engine::poses::CustomPoseStore;
use crate::engine::spine::{find_rig_files, SpinePlayer};
use crate::engine::PetPlayer;
use crate::platform::gfx::{compute_visible_vbounds, make_font, wide_null, DibSurface, GdiTextMask};
use render::{render_companion_frame, status_rgb, SlotRenderCtx};

const MAX_PINNED_COMPANIONS: usize = 3;
const MAX_SWARM_COMPANIONS: usize = 3;

static REGISTER_CLASS_ONCE: Once = Once::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionInteraction {
    pub slot_key: String,
    pub pet_id: String,
    pub pet_increment: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompanionRole {
    Pinned,
    Swarm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DesiredSlot {
    slot_key: String,
    pet_id: String,
    role: CompanionRole,
    badge_label: String,
    swarm_status: String,
}

fn is_active_swarm_status(status: &str) -> bool {
    matches!(status, "thinking" | "coding" | "running" | "waiting")
}

fn collect_available_ark_models(catalog: &[CatalogEntry], rig_cache: &Path) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out: Vec<String> = catalog
        .iter()
        .filter(|e| e.id.starts_with("ark:") && seen.insert(e.id.clone()))
        .filter(|e| find_rig_files(rig_cache, &e.ark_key).is_some())
        .map(|e| e.id.clone())
        .collect();
    if out.is_empty() {
        if let Ok(rd) = std::fs::read_dir(rig_cache) {
            out = rd
                .flatten()
                .filter_map(|ent| {
                    let p = ent.path();
                    let name = p.is_dir().then(|| p.file_name()?.to_str().map(str::to_string)).flatten()?;
                    find_rig_files(rig_cache, &name).map(|_| format!("ark:{name}"))
                })
                .collect();
            out.sort();
        }
    }
    out
}

fn compute_desired_slots(
    settings: &PetSettings,
    snap: &SnapshotMetrics,
    available_models: &[String],
) -> Vec<DesiredSlot> {
    let mut slots: Vec<DesiredSlot> = settings
        .companion_pets
        .iter()
        .filter(|s| !s.trim().is_empty())
        .take(MAX_PINNED_COMPANIONS)
        .enumerate()
        .map(|(idx, pid)| DesiredSlot {
            slot_key: format!("pinned:{idx}"),
            pet_id: pid.trim().to_string(),
            role: CompanionRole::Pinned,
            badge_label: String::new(),
            swarm_status: String::new(),
        })
        .collect();

    if !settings.swarm_companions {
        return slots;
    }
    let fallback: Vec<String> = available_models.iter().filter(|m| m.as_str() != settings.pet_id.as_str()).cloned().collect();
    let pool = if fallback.is_empty() { available_models } else { fallback.as_slice() };

    let mut swarm_idx = 0usize;
    for ag in &snap.active_agents {
        if swarm_idx >= MAX_SWARM_COMPANIONS {
            break;
        }
        if ag.id.is_empty() || !ag.is_subagent || !is_active_swarm_status(&ag.status) {
            continue;
        }
        let configured = settings.swarm_pet_models.get(swarm_idx).map(|s| s.trim()).filter(|s| !s.is_empty()).map(str::to_string);
        let pet_id = configured
            .or_else(|| (!pool.is_empty()).then(|| pool[swarm_idx % pool.len()].clone()))
            .unwrap_or_else(|| settings.pet_id.clone());
        let badge_label = if ag.title.trim().is_empty() { ag.id.clone() } else { ag.title.trim().to_string() };
        slots.push(DesiredSlot {
            slot_key: format!("swarm:{}", ag.id),
            pet_id,
            role: CompanionRole::Swarm,
            badge_label,
            swarm_status: ag.status.clone(),
        });
        swarm_idx += 1;
    }
    slots
}

struct CompanionInputState {
    dragging: bool,
    drag_moved: bool,
    drag_off_x: i32,
    drag_off_y: i32,
    press_cursor: POINT,
    last_cursor: POINT,
    last_cursor_t: Instant,
    press_at: Instant,
    drag_vx: f32,
    drag_vy: f32,
    win_x: i32,
    win_y: i32,
    has_moved_pos: bool,
    pending_release: Option<(bool, i32, i32, f32, f32)>, // (was_drag, x, y, vx, vy)
    pending_clicks: u64,
}

impl CompanionInputState {
    fn new(x: i32, y: i32) -> Self {
        let now = Instant::now();
        Self {
            dragging: false, drag_moved: false, drag_off_x: 0, drag_off_y: 0,
            press_cursor: POINT { x: 0, y: 0 }, last_cursor: POINT { x: 0, y: 0 },
            last_cursor_t: now, press_at: now, drag_vx: 0.0, drag_vy: 0.0,
            win_x: x, win_y: y, has_moved_pos: false, pending_release: None, pending_clicks: 0,
        }
    }
}

unsafe extern "system" fn companion_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut CompanionInputState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    match msg {
        WM_LBUTTONDOWN => {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            let mut rc = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
            GetWindowRect(hwnd, &mut rc);
            {
                let st = &mut *ptr;
                st.dragging = true;
                st.drag_moved = false;
                st.press_cursor = cur;
                st.last_cursor = cur;
                st.last_cursor_t = Instant::now();
                st.press_at = st.last_cursor_t;
                st.drag_off_x = cur.x - rc.left;
                st.drag_off_y = cur.y - rc.top;
                st.drag_vx = 0.0;
                st.drag_vy = 0.0;
            }
            SetCapture(hwnd);
            return 0;
        }
        WM_MOUSEMOVE if (*ptr).dragging => {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            let (wx, wy) = {
                let st = &mut *ptr;
                if (cur.x - st.press_cursor.x).abs() + (cur.y - st.press_cursor.y).abs() > 5 {
                    st.drag_moved = true;
                }
                let now = Instant::now();
                let dt = now.duration_since(st.last_cursor_t).as_secs_f32().max(0.004);
                st.drag_vx = st.drag_vx * 0.5 + ((cur.x - st.last_cursor.x) as f32 / dt) * 0.5;
                st.drag_vy = st.drag_vy * 0.5 + ((cur.y - st.last_cursor.y) as f32 / dt) * 0.5;
                st.last_cursor = cur;
                st.last_cursor_t = now;
                st.win_x = cur.x - st.drag_off_x;
                st.win_y = cur.y - st.drag_off_y;
                st.has_moved_pos = true;
                (st.win_x, st.win_y)
            };
            SetWindowPos(hwnd, std::ptr::null_mut(), wx, wy, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
            return 0;
        }
        WM_CAPTURECHANGED if (*ptr).dragging => {
            let st = &mut *ptr;
            st.dragging = false;
            st.drag_moved = false;
            return 0;
        }
        WM_LBUTTONUP if (*ptr).dragging => {
            {
                let st = &mut *ptr;
                let was_drag = st.drag_moved || st.press_at.elapsed().as_secs_f32() >= 0.18;
                st.dragging = false;
                st.drag_moved = false;
                if was_drag {
                    st.pending_release = Some((true, st.win_x, st.win_y, st.drag_vx.clamp(-900.0, 900.0), st.drag_vy.clamp(-900.0, 900.0)));
                } else {
                    st.pending_clicks += 1;
                    st.pending_release = Some((false, st.win_x, st.win_y, 0.0, 0.0));
                }
            }
            ReleaseCapture();
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_companion_window_class(hinstance: HINSTANCE) -> Vec<u16> {
    let cls_name = wide_null("RustDesktopPetCompanion");
    REGISTER_CLASS_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_DBLCLKS, lpfnWndProc: Some(companion_wnd_proc), cbClsExtra: 0, cbWndExtra: 0,
            hInstance: hinstance, hIcon: std::ptr::null_mut(), hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(), lpszMenuName: std::ptr::null(), lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);
    });
    cls_name
}

struct CompanionSlot {
    slot_key: String,
    pet_id: String,
    role: CompanionRole,
    badge_label: String,
    swarm_status: String,
    needs_load: bool,
    hwnd: HWND,
    input: Box<CompanionInputState>,
    player: PetPlayer,
    phys: PetPhysics,
    surface: DibSurface,
    canvas_rgba: Vec<u8>,
    sprite_rgba: Vec<u8>,
    pet_size: i32,
    pet_h: i32,
    win_w: i32,
    win_h: i32,
    hearts: Vec<(f32, f32, f32)>,
    visible_now: bool,
    topmost_now: bool,
    ghost_now: bool,
}

impl CompanionSlot {
    fn compute_dims(desktop_size: i32) -> (i32, i32, i32, i32) {
        let ps = desktop_size.clamp(96, 176);
        let ph = ((ps as f32) * (208.0 / 192.0)).round() as i32;
        let ww = (ps + 28).max(152);
        let wh = ph + 44;
        (ps, ph, ww, wh)
    }

    fn foot_offset(&self) -> i32 {
        self.win_h - 14
    }

    fn resize_if_needed(&mut self, desktop_size: i32, work_top: i32) {
        let (ps, ph, ww, wh) = Self::compute_dims(desktop_size);
        if ps == self.pet_size && ww == self.win_w && wh == self.win_h { return; }
        let old_h = self.win_h;
        (self.pet_size, self.pet_h, self.win_w, self.win_h) = (ps, ph, ww, wh);
        self.phys.y = (self.phys.y - (wh - old_h) as f32).max(work_top as f32);
        self.surface = DibSurface::new(ww, wh);
        self.canvas_rgba.resize((ww as usize) * (wh as usize) * 4, 0);
        unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                self.phys.x.round() as i32,
                self.phys.y.round() as i32,
                ww,
                wh,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }

    fn load_primary_player(&self, rig_cache: &Path, poses: &CustomPoseStore) -> Option<PetPlayer> {
        let p = PetPlayer::load_by_id(&self.pet_id, rig_cache, poses);
        (!matches!(p, PetPlayer::None)).then_some(p)
    }

    fn ensure_player_loaded(&mut self, rig_cache: &Path, poses: &CustomPoseStore) {
        if !self.needs_load { return; }
        self.needs_load = false;
        self.player = self
            .load_primary_player(rig_cache, poses)
            .unwrap_or_else(|| load_fallback_spine(rig_cache, poses));
    }

    fn sync_topmost_flag(&mut self, always_on_top: bool, force_topmost: bool) {
        let ex = unsafe { GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 };
        let missing_top = always_on_top && (ex & WS_EX_TOPMOST) == 0;
        let stale_top = !always_on_top && (ex & WS_EX_TOPMOST) != 0;
        if always_on_top == self.topmost_now && !missing_top && !stale_top && !(always_on_top && force_topmost) {
            return;
        }
        self.topmost_now = always_on_top;
        let z = if always_on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe { SetWindowPos(self.hwnd, z, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
    }

    fn sync_window_flags(&mut self, visible: bool, always_on_top: bool, want_ghost: bool, force_topmost: bool) -> bool {
        let mut just_shown = false;
        if visible != self.visible_now {
            self.visible_now = visible;
            just_shown = visible;
            unsafe { ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE }); }
        }
        if !visible { return false; }
        self.sync_topmost_flag(always_on_top, force_topmost || just_shown);
        if want_ghost != self.ghost_now {
            self.ghost_now = want_ghost;
            unsafe {
                let mut ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32;
                if want_ghost { ex |= WS_EX_TRANSPARENT; } else { ex &= !WS_EX_TRANSPARENT; }
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, ex as i32);
            }
        }
        true
    }

    fn drain_input(&mut self, interactions: &mut Vec<CompanionInteraction>) {
        if self.input.has_moved_pos {
            (self.phys.x, self.phys.y) = (self.input.win_x as f32, self.input.win_y as f32);
            self.input.has_moved_pos = false;
        }
        if let Some((was_drag, rx, ry, vx, vy)) = self.input.pending_release.take() {
            if was_drag {
                (self.phys.x, self.phys.y, self.phys.vx, self.phys.vy, self.phys.airborne) = (rx as f32, ry as f32, vx, vy, true);
            } else {
                self.phys.oneshot_clip = Some("interact");
                self.phys.oneshot_timer = 1.6;
                let jitter = (self.phys.next_rand_f32() - 0.5) * 24.0;
                self.hearts.push(((self.win_w as f32) * 0.5 + jitter, 38.0, 1.1));
            }
        }
        if self.input.pending_clicks > 0 {
            let clicks = self.input.pending_clicks;
            self.input.pending_clicks = 0;
            interactions.push(CompanionInteraction { slot_key: self.slot_key.clone(), pet_id: self.pet_id.clone(), pet_increment: clicks });
        }
    }

    fn is_swarm_working(&self) -> bool {
        self.role == CompanionRole::Swarm
            && matches!(self.swarm_status.as_str(), "thinking" | "coding" | "running")
    }

    fn select_animation_clip(&self, static_idle: bool) -> &'static str {
        let (has_grab, has_fall) = (self.player.has_clip("grab"), self.player.has_clip("fall"));
        if self.input.dragging {
            return if has_grab { "grab" } else { "interact" };
        }
        if self.phys.airborne {
            return if has_fall { "fall" } else { "idle" };
        }
        if let Some(c) = self.phys.oneshot_clip {
            return c;
        }
        if self.is_swarm_working() {
            return if self.player.has_clip("work") { "work" } else { "interact" };
        }
        self.phys.active_clip(false, has_grab, has_fall, static_idle)
    }

    fn render_frame(&mut self, dt: f32, settings: &PetSettings, mask: &mut GdiTextMask, font_badge: HFONT, font_heart: HFONT) {
        for h in &mut self.hearts { h.1 -= 42.0 * dt; h.2 -= dt; }
        self.hearts.retain(|h| h.2 > 0.0);

        let clip = self.select_animation_clip(settings.static_idle);
        let sprite_side = self.pet_size as usize;
        self.player.step_and_render_rgba(clip, dt, self.phys.facing_left, sprite_side, sprite_side, &mut self.sprite_rgba);

        let (_, vbot) = compute_visible_vbounds(&self.sprite_rgba, sprite_side, sprite_side);
        let seat_drop = if self.player.is_seated(clip) && !self.phys.airborne { (self.pet_size as f32 * 0.06).round() as i32 } else { 0 };
        let foot_off = self.foot_offset();
        let sprite_y = (foot_off - vbot as i32 + seat_drop).max(18);
        let halo_rgb = (self.role == CompanionRole::Swarm).then(|| status_rgb(&self.swarm_status)).flatten();
        let ctx = SlotRenderCtx {
            win_size: (self.win_w, self.win_h),
            win_pos: (self.phys.x.round() as i32, self.phys.y.round() as i32),
            pet_size: self.pet_size, foot_off, sprite_y, altitude: self.phys.altitude,
            show_shadow: settings.show_shadow, halo_rgb,
            badge_label: &self.badge_label, swarm_status: &self.swarm_status,
            hearts: &self.hearts, font_badge, font_heart,
        };
        render_companion_frame(self.hwnd, &mut self.surface, &mut self.canvas_rgba, &self.sprite_rgba, mask, &ctx);
    }

    fn destroy_window(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }
}

impl Drop for CompanionSlot {
    fn drop(&mut self) {
        self.destroy_window();
    }
}

fn load_fallback_spine(rig_cache: &Path, poses: &CustomPoseStore) -> PetPlayer {
    if let Ok(sp) = SpinePlayer::load(rig_cache, "2013_cerber", poses) {
        return PetPlayer::Spine(Box::new(sp));
    }
    let Ok(rd) = std::fs::read_dir(rig_cache) else {
        return PetPlayer::None;
    };
    for ent in rd.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Ok(sp) = SpinePlayer::load(rig_cache, name, poses) {
            return PetPlayer::Spine(Box::new(sp));
        }
    }
    PetPlayer::None
}

pub struct CompanionStepCtx<'a> {
    pub dt: f32,
    pub visible: bool,
    pub allow_topmost_assert: bool,
    pub settings: &'a PetSettings,
    pub barriers: &'a [WindowBarrier],
    pub screen: &'a ScreenMetrics,
    pub poses: &'a CustomPoseStore,
}

pub struct CompanionManager {
    hinstance: HINSTANCE,
    rig_cache: PathBuf,
    slots: Vec<CompanionSlot>,
    scratch: GdiTextMask,
    font_badge: HFONT,
    font_heart: HFONT,
    spawn_seq: usize,
    anchor_scr: ScreenMetrics,
    topmost_tick: u32,
}

struct SlotStepEnv<'a> {
    ctx: &'a CompanionStepCtx<'a>,
    dt: f32,
    want_ghost: bool,
    force_topmost: bool,
    rig_cache: &'a Path,
    font_badge: HFONT,
    font_heart: HFONT,
}

impl CompanionManager {
    pub fn new(hinstance: HINSTANCE, _owner: HWND, rig_cache: PathBuf) -> Self {
        Self {
            hinstance, rig_cache, slots: Vec::new(),
            scratch: GdiTextMask::new(220, 32), font_badge: make_font(11, true),
            font_heart: make_font(16, true), spawn_seq: 0,
            anchor_scr: query_screen_metrics(1200, 600, true),
            topmost_tick: 0,
        }
    }

    pub fn sync_topmost(&mut self, always_on_top: bool) {
        for slot in &mut self.slots {
            if !slot.hwnd.is_null() && slot.visible_now {
                slot.sync_topmost_flag(always_on_top, true);
            }
        }
    }

    pub fn sync_desired(
        &mut self,
        settings: &PetSettings,
        snap: &SnapshotMetrics,
        catalog: &[CatalogEntry],
        _lang: &str,
    ) {
        let available_models = collect_available_ark_models(catalog, &self.rig_cache);
        let desired = compute_desired_slots(settings, snap, &available_models);
        let desired_keys: HashSet<&str> = desired.iter().map(|d| d.slot_key.as_str()).collect();

        // Remove stale companion windows cleanly.
        self.slots.retain_mut(|slot| {
            let keep = desired_keys.contains(slot.slot_key.as_str());
            if !keep {
                slot.destroy_window();
            }
            keep
        });

        for d in desired {
            self.upsert_desired_slot(d, settings);
        }
    }

    fn upsert_desired_slot(&mut self, d: DesiredSlot, settings: &PetSettings) {
        if let Some(existing) = self.slots.iter_mut().find(|s| s.slot_key == d.slot_key) {
            if existing.pet_id != d.pet_id {
                existing.pet_id = d.pet_id.clone();
                existing.needs_load = true;
            }
            existing.role = d.role;
            existing.badge_label = d.badge_label;
            existing.swarm_status = d.swarm_status;
            return;
        }
        let slot = self.create_companion_slot(d, settings);
        self.slots.push(slot);
    }

    fn create_companion_slot(&mut self, d: DesiredSlot, settings: &PetSettings) -> CompanionSlot {
        let (ps, ph, ww, wh) = CompanionSlot::compute_dims(settings.desktop_size);
        let offset_x = ((self.spawn_seq % 4) as i32) * 86 + 120;
        self.spawn_seq = self.spawn_seq.wrapping_add(1);
        let scr = self.anchor_scr;
        let max_x = (scr.work_right - ww).max(scr.work_left);
        let init_x = (scr.work_left + offset_x).clamp(scr.work_left, max_x) as f32;
        let init_y = (scr.work_bottom - wh - 120).max(scr.work_top) as f32;

        let mut input = Box::new(CompanionInputState::new(init_x as i32, init_y as i32));
        let input_ptr: *mut CompanionInputState = &mut *input;
        let cls_name = ensure_companion_window_class(self.hinstance);
        let title = wide_null("Rust Pet Companion");
        let ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
            | if settings.always_on_top { WS_EX_TOPMOST } else { 0 };
        let hwnd = unsafe {
            let h = CreateWindowExW(
                ex_style, cls_name.as_ptr(), title.as_ptr(), WS_POPUP,
                init_x as i32, init_y as i32, ww, wh, std::ptr::null_mut(), std::ptr::null_mut(), self.hinstance, std::ptr::null(),
            );
            if !h.is_null() { SetWindowLongPtrW(h, GWLP_USERDATA, input_ptr as isize); }
            h
        };

        let mut phys = PetPhysics::new(init_x, init_y);
        phys.rng_state = 0x517C_C1B7_2722_0A95 ^ (self.spawn_seq as u64).wrapping_mul(0x9E37_79B9);
        CompanionSlot {
            slot_key: d.slot_key, pet_id: d.pet_id, role: d.role,
            badge_label: d.badge_label, swarm_status: d.swarm_status,
            needs_load: true,
            hwnd, input, player: PetPlayer::None, phys,
            surface: DibSurface::new(ww, wh), canvas_rgba: vec![0u8; (ww as usize) * (wh as usize) * 4],
            sprite_rgba: Vec::new(), pet_size: ps, pet_h: ph, win_w: ww, win_h: wh,
            hearts: Vec::new(), visible_now: false, topmost_now: false, ghost_now: false,
        }
    }

    fn step_single_slot(
        slot: &mut CompanionSlot,
        env: &SlotStepEnv<'_>,
        scratch: &mut GdiTextMask,
        interactions: &mut Vec<CompanionInteraction>,
    ) {
        let ctx = env.ctx;
        if slot.hwnd.is_null() { return; }
        slot.ensure_player_loaded(env.rig_cache, ctx.poses);
        let cx = slot.phys.x.round() as i32 + slot.win_w / 2;
        let cy = slot.phys.y.round() as i32 + slot.win_h / 2;
        let slot_scr = query_screen_metrics(cx, cy, ctx.settings.multi_monitor);
        slot.resize_if_needed(ctx.settings.desktop_size, slot_scr.work_top);
        if !slot.sync_window_flags(ctx.visible, ctx.settings.always_on_top, env.want_ghost, env.force_topmost) { return; }
        slot.drain_input(interactions);

        let is_grabbed = slot.input.dragging;
        let foot_off = slot.foot_offset();
        let is_swarm_working = slot.is_swarm_working();
        let phase = if is_swarm_working { "editing" } else { "idle" };
        slot.phys.step(&StepCtx {
            dt: env.dt,
            win_w: slot.win_w,
            pet_w: slot.pet_size,
            foot_offset: foot_off,
            floor_win_y: slot_scr.work_bottom - foot_off,
            scr: &slot_scr,
            barriers: ctx.barriers,
            free_roam: ctx.settings.free_roam && !is_swarm_working,
            window_physics: ctx.settings.window_physics,
            is_grabbed,
            phase,
        });
        if !is_grabbed {
            slot.phys.clamp_to_screen(&slot_scr, slot.win_w, foot_off);
        }
        slot.render_frame(env.dt, ctx.settings, scratch, env.font_badge, env.font_heart);
    }

    pub fn step_and_draw(&mut self, ctx: &CompanionStepCtx<'_>) -> Vec<CompanionInteraction> {
        self.anchor_scr = *ctx.screen;
        self.topmost_tick = self.topmost_tick.wrapping_add(1);
        let force_topmost = ctx.allow_topmost_assert
            && ctx.settings.always_on_top
            && self.topmost_tick.is_multiple_of(90);
        let mut interactions = Vec::new();
        let dt = ctx.dt.clamp(0.001, 0.08);
        let alt_down = unsafe { (GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0 };
        let want_ghost = ctx.settings.ghost_mode && !alt_down;
        let env = SlotStepEnv {
            ctx,
            dt,
            want_ghost,
            force_topmost,
            rig_cache: &self.rig_cache,
            font_badge: self.font_badge,
            font_heart: self.font_heart,
        };

        for slot in &mut self.slots {
            Self::step_single_slot(slot, &env, &mut self.scratch, &mut interactions);
        }
        interactions
    }

    pub fn destroy_all(&mut self) {
        for slot in &mut self.slots { slot.destroy_window(); }
        self.slots.clear();
    }
}

impl Drop for CompanionManager {
    fn drop(&mut self) {
        self.destroy_all();
        unsafe {
            for f in [self.font_badge, self.font_heart] {
                if !f.is_null() { DeleteObject(f as _); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::ActiveAgentInfo;

    fn mk_agent(id: &str, title: &str, is_subagent: bool, status: &str) -> ActiveAgentInfo {
        ActiveAgentInfo { id: id.into(), title: title.into(), is_subagent, status: status.into(), age_sec: 1.0, used: 100 }
    }

    #[test]
    fn test_compute_desired_slots_pinned_and_swarm_limits() {
        let settings = PetSettings {
            pet_id: "ark:2013_cerber".into(),
            companion_pets: vec![
                "ark:1001_amiya".into(),
                "ark:1002_exusiai".into(),
                "ark:1003_silverash".into(),
                "ark:1004_ignored".into(),
            ],
            swarm_companions: true,
            swarm_pet_models: vec!["ark:3001_skadi".into()],
            ..Default::default()
        };

        let snap = SnapshotMetrics {
            active_agents: vec![
                mk_agent("ag-main", "Coordinator", false, "thinking"),
                mk_agent("ag-1", "Reviewer", true, "thinking"),
                mk_agent("ag-2", "", true, "coding"),
                mk_agent("ag-idle", "DoneWorker", true, "done"),
                mk_agent("ag-3", "Tester", true, "waiting"),
                mk_agent("ag-4", "ExtraWorker", true, "running"),
            ],
            ..Default::default()
        };

        let catalog_models = vec!["ark:2013_cerber".into(), "ark:4001_kaltsit".into(), "ark:4002_mudrock".into()];
        let slots = compute_desired_slots(&settings, &snap, &catalog_models);
        assert_eq!(slots.len(), 6);
        assert_eq!((slots[0].slot_key.as_str(), slots[0].pet_id.as_str(), slots[0].role), ("pinned:0", "ark:1001_amiya", CompanionRole::Pinned));
        assert_eq!((slots[2].slot_key.as_str(), slots[2].pet_id.as_str()), ("pinned:2", "ark:1003_silverash"));
        assert_eq!((slots[3].slot_key.as_str(), slots[3].pet_id.as_str(), slots[3].badge_label.as_str(), slots[3].swarm_status.as_str()), ("swarm:ag-1", "ark:3001_skadi", "Reviewer", "thinking"));
        assert_eq!((slots[4].slot_key.as_str(), slots[4].pet_id.as_str(), slots[4].badge_label.as_str()), ("swarm:ag-2", "ark:4002_mudrock", "ag-2"));
        assert_eq!((slots[5].slot_key.as_str(), slots[5].pet_id.as_str(), slots[5].swarm_status.as_str()), ("swarm:ag-3", "ark:4001_kaltsit", "waiting"));
    }

    #[test]
    fn test_compute_desired_slots_swarm_disabled() {
        let settings = PetSettings {
            swarm_companions: false,
            ..Default::default()
        };
        let mut snap = SnapshotMetrics::default();
        snap.active_agents.push(mk_agent("ag-1", "Worker", true, "running"));
        let slots = compute_desired_slots(&settings, &snap, &["ark:2013_cerber".into()]);
        assert!(slots.is_empty());
    }
}
