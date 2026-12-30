use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIM_ADD};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, KillTimer,
    LoadCursorW, LoadIconW, PostQuitMessage, RegisterClassW, CS_DBLCLKS, GWLP_USERDATA, IDC_ARROW,
    IDI_APPLICATION, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETICON, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::app::{self, AppState, TIMER_FRAME, TIMER_SYNC, WM_AGY_EVENT};
use crate::core::constants::{DRAG_THROW_MAX_VEL_PX_SEC, LOCAL_BUBBLE_SECS};
use crate::core::persona::ParticleKind;
use crate::core::settings::PetSettings;
use crate::engine::physics::{
    query_screen_metrics, CLICK_STREAK_ESCALATE_THRESHOLD, CLICK_STREAK_WINDOW_SECS,
};
use crate::platform::gfx::wide_null;

pub(crate) const WM_TRAYICON: u32 = WM_APP + 1;
pub(crate) use crate::app::WM_IPC_EVENT;
pub(crate) const WM_MCP_CMD: u32 = WM_APP + 4;
pub(crate) const WM_TRAY_ACTION: u32 = WM_APP + 6;
pub(crate) const WM_STUDIO_UI_ACT: u32 = WM_APP + 7;
pub(crate) const WM_TELEMETRY_READY: u32 = WM_APP + 8;

const WM_POWERBROADCAST: u32 = 0x0218;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const PBT_APMSUSPEND: usize = 0x0004;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const PBT_POWERSETTINGCHANGE: usize = 0x8013;
const WTS_SESSION_LOCK: usize = 0x7;
const WTS_SESSION_UNLOCK: usize = 0x8;
const DEVICE_NOTIFY_WINDOW_HANDLE: u32 = 0;
const NOTIFY_FOR_THIS_SESSION: u32 = 0;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct PowerGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// `GUID_CONSOLE_DISPLAY_STATE` (`{6FE69556-704A-47A0-8F24-C28D936FDA47}`).
const GUID_CONSOLE_DISPLAY_STATE: PowerGuid = PowerGuid {
    data1: 0x6FE6_9556,
    data2: 0x704A,
    data3: 0x47A0,
    data4: [0x8F, 0x24, 0xC2, 0x8D, 0x93, 0x6F, 0xDA, 0x47],
};

#[repr(C)]
struct PowerBroadcastSetting {
    power_setting: PowerGuid,
    data_length: u32,
    data: [u8; 1],
}

#[link(name = "user32")]
extern "system" {
    fn RegisterPowerSettingNotification(
        hrecipient: HWND,
        powersettingguid: *const PowerGuid,
        flags: u32,
    ) -> isize;
    fn UnregisterPowerSettingNotification(handle: isize) -> i32;
}

#[link(name = "wtsapi32")]
extern "system" {
    fn WTSRegisterSessionNotification(hwnd: HWND, dwflags: u32) -> i32;
    fn WTSUnRegisterSessionNotification(hwnd: HWND) -> i32;
}

static POWER_NOTIFY_HANDLE: AtomicIsize = AtomicIsize::new(0);

static BOOT_GUARD: OnceLock<Mutex<(crate::core::diagnostics::BootGuard, Instant)>> =
    OnceLock::new();

thread_local! {
    static APP_WND_BORROWED: Cell<bool> = const { Cell::new(false) };
}

struct AppBorrowGuard;

impl Drop for AppBorrowGuard {
    fn drop(&mut self) {
        APP_WND_BORROWED.with(|b| b.set(false));
    }
}

pub(crate) fn set_boot_guard(boot_guard: crate::core::diagnostics::BootGuard) {
    let _ = BOOT_GUARD.set(Mutex::new((boot_guard, Instant::now())));
}

pub(crate) fn mark_boot_guard_clean_exit() {
    if let Some(lock) = BOOT_GUARD.get() {
        if let Ok(mut g) = lock.lock() {
            g.0.mark_clean_exit();
        }
    }
}

pub(crate) unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            let h = POWER_NOTIFY_HANDLE.swap(0, Ordering::AcqRel);
            if h != 0 {
                UnregisterPowerSettingNotification(h);
            }
            let _ = WTSUnRegisterSessionNotification(hwnd);
            KillTimer(hwnd, TIMER_FRAME);
            KillTimer(hwnd, TIMER_SYNC);
            PostQuitMessage(0);
            return 0;
        }
        WM_SETICON => return DefWindowProcW(hwnd, msg, wparam, lparam),
        _ => {}
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    if matches!(msg, WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP) {
        if APP_WND_BORROWED.with(Cell::get) {
            return 0;
        }
        handle_mouse_drag(hwnd, ptr, msg);
        return 0;
    }
    if APP_WND_BORROWED.with(|b| b.replace(true)) {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let _borrow_guard = AppBorrowGuard;
    let app = &mut *ptr;
    match msg {
        WM_TIMER => {
            if wparam == TIMER_FRAME {
                let has_comp = !app.settings.companion_pets.is_empty()
                    || (app.settings.swarm_companions && !app.metrics.active_swarms.is_empty());
                app.hover_dock.set_has_companions(has_comp);
                app.render_and_present();
                app.drain_hover_dock_cmds();
                if app.hover_dock.take_encounter_requested() {
                    app.trigger_squad_encounter();
                }
                app::hotkeys::flush_debounced_size_save(app);
                if let Some(lock) = BOOT_GUARD.get() {
                    if let Ok(mut g) = lock.try_lock() {
                        let up = g.1.elapsed().as_secs_f32();
                        g.0.maybe_mark_stable(up);
                    }
                }
                if !app.is_meeting_dnd() {
                    app.poll_approval_and_chat();
                }
            } else if wparam == TIMER_SYNC {
                app.poll_antigravity_sync();
            }
            0
        }
        WM_IPC_EVENT => {
            app.drain_ipc_events();
            0
        }
        WM_MCP_CMD => {
            app.drain_mcp_commands();
            0
        }
        WM_AGY_EVENT => {
            app.drain_quick_chat_and_agy();
            0
        }
        WM_TRAY_ACTION => {
            app.drain_tray_actions();
            0
        }
        WM_STUDIO_UI_ACT => {
            app.drain_studio_ui_actions();
            0
        }
        WM_TELEMETRY_READY => {
            app.drain_telemetry_events();
            0
        }
        WM_HOTKEY => {
            app::hotkeys::handle_hotkey(app, wparam as i32);
            0
        }
        WM_MBUTTONUP => {
            app.open_quick_chat(None);
            0
        }
        WM_MOUSEWHEEL => {
            app::hotkeys::handle_mouse_wheel(app, wparam);
            0
        }
        WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => 0,
        WM_CAPTURECHANGED => {
            app.dragging = false;
            app.drag_moved = false;
            app.companions.clear_pair_drop_target();
            0
        }
        WM_DISPLAYCHANGE => {
            app.on_display_change();
            0
        }
        WM_POWERBROADCAST => {
            let was_paused = app.is_power_paused();
            match wparam {
                PBT_APMSUSPEND => {
                    app.system_suspended = true;
                }
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => {
                    app.system_suspended = false;
                    app.display_off = false;
                    app.mcp.on_system_resume();
                }
                PBT_POWERSETTINGCHANGE if lparam != 0 => {
                    let pbs = &*(lparam as *const PowerBroadcastSetting);
                    if pbs.power_setting == GUID_CONSOLE_DISPLAY_STATE && pbs.data_length >= 4 {
                        let state = std::ptr::read_unaligned(pbs.data.as_ptr() as *const u32);
                        let was_off = app.display_off;
                        app.display_off = state == 0;
                        if was_off && !app.display_off {
                            app.mcp.on_display_wake();
                        }
                    }
                }
                _ => {}
            }
            let now_paused = app.is_power_paused();
            if was_paused != now_paused {
                app.sync_timer_cadence();
                if !now_paused {
                    app.last_frame_t = Instant::now();
                    app.render_and_present();
                }
            }
            1
        }
        WM_WTSSESSION_CHANGE => {
            let was_paused = app.is_power_paused();
            match wparam {
                WTS_SESSION_LOCK => app.session_locked = true,
                WTS_SESSION_UNLOCK => app.session_locked = false,
                _ => {}
            }
            let now_paused = app.is_power_paused();
            if was_paused != now_paused {
                app.sync_timer_cadence();
                if !now_paused {
                    app.last_frame_t = Instant::now();
                    app.render_and_present();
                }
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            app.open_native_studio();
            0
        }
        WM_RBUTTONUP => {
            app.show_context_menu();
            0
        }
        WM_TRAYICON => {
            let ev = lparam as u32;
            if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                app.show_context_menu();
            } else if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                app.bring_to_front();
            }
            0
        }
        other if app.msg_taskbar_created != 0 && other == app.msg_taskbar_created => {
            Shell_NotifyIconW(NIM_ADD, &app.tray_nid);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn handle_mouse_drag(hwnd: HWND, app_ptr: *mut AppState, msg: u32) {
    match msg {
        WM_LBUTTONDOWN => {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            {
                let app = &mut *app_ptr;
                app.dragging = true;
                app.drag_moved = false;
                app.press_cursor = pt;
                app.last_cursor = pt;
                app.last_cursor_t = Instant::now();
                app.drag_off_x = pt.x - app.phys.x.round() as i32;
                app.drag_off_y = pt.y - app.phys.y.round() as i32;
            }
            SetCapture(hwnd);
        }
        WM_MOUSEMOVE if (*app_ptr).dragging => {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let app = &mut *app_ptr;
            if (pt.x - app.press_cursor.x).abs() > 4 || (pt.y - app.press_cursor.y).abs() > 4 {
                app.drag_moved = true;
            }
            let now = Instant::now();
            let dt = (now - app.last_cursor_t).as_secs_f32().max(0.005);
            let vx = ((pt.x - app.last_cursor.x) as f32 / dt)
                .clamp(-DRAG_THROW_MAX_VEL_PX_SEC, DRAG_THROW_MAX_VEL_PX_SEC);
            let vy = ((pt.y - app.last_cursor.y) as f32 / dt)
                .clamp(-DRAG_THROW_MAX_VEL_PX_SEC, DRAG_THROW_MAX_VEL_PX_SEC);
            app.phys.vx = app.phys.vx * 0.5 + vx * 0.5;
            app.phys.vy = app.phys.vy * 0.5 + vy * 0.5;
            app.last_cursor = pt;
            app.last_cursor_t = now;
            app.phys.x = (pt.x - app.drag_off_x) as f32;
            app.phys.y = (pt.y - app.drag_off_y) as f32;
            let main_center = (
                app.phys.x + (app.win_w as f32) * 0.5,
                app.phys.y + (app.win_h as f32) * 0.5,
            );
            app.companions.update_main_drag_pair_target(main_center);
        }
        WM_LBUTTONUP if (*app_ptr).dragging => {
            let was_drag = {
                let app = &mut *app_ptr;
                let moved = app.drag_moved;
                app.dragging = false;
                app.drag_moved = false;
                moved
            };
            ReleaseCapture();
            let app = &mut *app_ptr;
            if was_drag {
                let cx = app.phys.x.round() as i32 + app.win_w / 2;
                let cy = app.phys.y.round() as i32 + app.win_h / 2;
                app.scr = query_screen_metrics(cx, cy, app.settings.multi_monitor);
                if app.settings.window_physics {
                    app.barriers = crate::engine::physics::enumerate_window_barriers(app.hwnd);
                } else {
                    app.barriers.clear();
                }
                let foot_off = app.foot_offset();
                app.phys.airborne = true;
                app.phys.standing_hwnd = 0;
                app.phys.standing_bar = None;
                if app.settings.window_physics {
                    app.phys
                        .try_snap_drop_to_window(&app.barriers, app.win_w, app.pet_size, foot_off);
                }
                if let Some(target_id) = app.companions.finish_main_pair_drop() {
                    app.trigger_pair_drop("main", &target_id);
                }
                return;
            }
            app.settings.pet_count += 1;
            app.pet_count_dirty = true;
            let now = Instant::now();
            if app
                .last_click_at
                .is_some_and(|t| now.duration_since(t).as_secs_f32() <= CLICK_STREAK_WINDOW_SECS)
            {
                app.click_streak = app.click_streak.saturating_add(1);
            } else {
                app.click_streak = 1;
            }
            app.last_click_at = Some(now);
            let spec = app.current_persona();
            let hx = (app.win_w as f32) * 0.5 + (app.phys.next_rand_f32() - 0.5) * 32.0;
            let (q, kind, clip) = if app.click_streak >= CLICK_STREAK_ESCALATE_THRESHOLD {
                let q = app.pick_pet_quote("clickCombo", app.click_streak, None);
                let clip = app.player.pick_touch_clip(true, app.phys.next_rand_f32());
                (q, ParticleKind::escalated_for(spec.archetype), clip)
            } else {
                let q = app.pick_pet_quote("clickIdle", app.click_streak, None);
                let clip = app.player.pick_touch_clip(false, app.phys.next_rand_f32());
                (q, spec.particle, clip)
            };
            app.phys
                .set_oneshot_sequence(app.player.resolve_transition_chain(&clip));
            app.push_pet_particle(hx, 76.0, kind);
            if !q.is_empty() {
                app.local_bubble =
                    Some((q, now + std::time::Duration::from_secs_f32(LOCAL_BUBBLE_SECS)));
            }
        }
        _ => {}
    }
}

pub(crate) unsafe fn create_pet_window(
    hinst: HINSTANCE,
    settings: &PetSettings,
    init_x: i32,
    init_y: i32,
    win_w: i32,
    win_h: i32,
) -> HWND {
    let cls_name = wide_null("RustDesktopPetSpine38");
    let wc = WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
        hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: cls_name.as_ptr(),
    };
    RegisterClassW(&wc);
    let title = wide_null("Antigravity Rust Pet");
    let ex_style = WS_EX_LAYERED
        | WS_EX_TOOLWINDOW
        | WS_EX_NOACTIVATE
        | if settings.always_on_top { WS_EX_TOPMOST } else { 0 };
    let hwnd = CreateWindowExW(
        ex_style,
        cls_name.as_ptr(),
        title.as_ptr(),
        WS_POPUP,
        init_x,
        init_y,
        win_w,
        win_h,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinst,
        std::ptr::null(),
    );
    if !hwnd.is_null() {
        let h = RegisterPowerSettingNotification(
            hwnd,
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        if h != 0 {
            POWER_NOTIFY_HANDLE.store(h, Ordering::Release);
        }
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
    }
    hwnd
}
