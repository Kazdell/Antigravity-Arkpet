#![windows_subsystem = "windows"]

mod app;
mod bridges;
mod core;
mod engine;
mod platform;
mod ui;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Instant;

use serde_json::json;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, KillTimer, LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SendMessageW, SetTimer, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, CS_DBLCLKS, GWLP_USERDATA, ICON_BIG, ICON_SMALL, IDC_ARROW,
    IDI_APPLICATION, MSG, SW_SHOWNOACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETICON, WM_TIMER,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use app::tray_bridge::{add_tray_icon, load_app_icon};
use app::{
    list_all_cached_models, AppState, McpApprovalPrompter, OverlayAdapter, TIMER_FRAME, TIMER_SYNC,
    WM_AGY_EVENT,
};
use core::desktop_control::{ControlConfig, DesktopController, Win32Backend};
use platform::desktop_ctl::capture::set_exclude_from_capture;
use ui::overlay::AnnotationOverlayHandle;
use bridges::agy_stream::AgyStreamEvent;
use bridges::ipc::{start_ipc_server, try_send_existing_instance};
use bridges::mcp_server::McpServerHandle;
use bridges::pet_chat::PetChatEvent;
use core::affinity::AffinityStore;
use core::assistant::AssistantStore;
use core::constants::{
    APP_TITLE, DEFAULT_FOCUS_MINS, DEFAULT_PET_KEY, DEFAULT_RIG_DATA_DIR,
    DRAG_THROW_MAX_VEL_PX_SEC, FRAME_TIMER_ACTIVE_MS, LOCAL_BUBBLE_SECS, SYNC_TIMER_ONLINE_MS,
};
use core::i18n::{find_app_root, I18nStore};
use core::persona::{ParticleKind, PersonaStore};
use core::settings::{load_settings, runtime_dir, PetSettings};
use core::social_director::SocialDirector;
use engine::catalog::load_catalog;
use engine::physics::{
    enumerate_window_barriers, query_screen_metrics, PetPhysics, ScreenMetrics,
    CLICK_STREAK_ESCALATE_THRESHOLD, CLICK_STREAK_WINDOW_SECS,
};
use engine::poses::CustomPoseStore;
use engine::spine::SpinePlayer;
use engine::PetPlayer;
use platform::gfx::{wide_null, DibSurface};
use platform::sys::{
    enable_per_monitor_dpi, is_antigravity_running, sync_windows_startup_on_launch,
    SingleInstanceGuard,
};
use ui::approval::ApprovalCardWindow;
use ui::companions::CompanionManager;
use ui::hover_dock::HoverDockOverlay;
use ui::hud::HudRenderer;
use ui::quick_chat::QuickChatWindow;
use ui::studio::StudioWindow;
use ui::tray_menu::TrayMenuWindow;

const WM_TRAYICON: u32 = WM_APP + 1;
const WM_IPC_EVENT: u32 = WM_APP + 3;
const WM_MCP_CMD: u32 = WM_APP + 4;
const WM_TRAY_ACTION: u32 = WM_APP + 6;
const WM_STUDIO_UI_ACT: u32 = WM_APP + 7;
const WM_TELEMETRY_READY: u32 = WM_APP + 8;

static BOOT_GUARD: OnceLock<Mutex<(crate::core::diagnostics::BootGuard, Instant)>> = OnceLock::new();

fn mark_boot_guard_clean_exit() {
    if let Some(lock) = BOOT_GUARD.get() {
        if let Ok(mut g) = lock.lock() {
            g.0.mark_clean_exit();
        }
    }
}

fn find_rig_data_root() -> PathBuf {
    let default_d = PathBuf::from(DEFAULT_RIG_DATA_DIR);
    if default_d.is_dir() {
        return default_d;
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors().take(5) {
            let cand = anc.join("rig-data");
            if cand.is_dir() {
                return cand;
            }
        }
    }
    default_d
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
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
        WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => {
            handle_mouse_drag(hwnd, ptr, msg);
            0
        }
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
            let main_center = (app.phys.x + (app.win_w as f32) * 0.5, app.phys.y + (app.win_h as f32) * 0.5);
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
                    app.phys.try_snap_drop_to_window(&app.barriers, app.win_w, app.pet_size, foot_off);
                }
                if let Some(target_id) = app.companions.take_main_pair_drop_target() {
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

unsafe fn create_pet_window(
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
    let ex_style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE
        | if settings.always_on_top { WS_EX_TOPMOST } else { 0 };
    CreateWindowExW(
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
    )
}

fn relay_channel<T: Send + 'static>(hwnd_raw: isize, msg_id: u32) -> (mpsc::Sender<T>, mpsc::Receiver<T>) {
    let (out_tx, out_rx) = mpsc::channel::<T>();
    let (in_tx, in_rx) = mpsc::channel::<T>();
    std::thread::spawn(move || {
        for item in in_rx {
            let _ = out_tx.send(item);
            unsafe { PostMessageW(hwnd_raw as HWND, msg_id, 0, 0) };
        }
    });
    (in_tx, out_rx)
}

fn load_initial_player(
    cache_root: &Path,
    all_models: &[String],
    settings: &PetSettings,
    args: &[String],
    poses: &CustomPoseStore,
) -> PetPlayer {
    let mut initial_key = settings
        .pet_id
        .strip_prefix("ark:")
        .unwrap_or(DEFAULT_PET_KEY)
        .to_string();
    for pair in args.windows(2) {
        if pair[0] == "--model" {
            initial_key = pair[1].clone();
        }
    }
    SpinePlayer::load(cache_root, &initial_key, poses)
        .or_else(|_| SpinePlayer::load(cache_root, DEFAULT_PET_KEY, poses))
        .or_else(|_| {
            all_models
                .first()
                .ok_or_else(|| "No cached Spine models found".to_string())
                .and_then(|k| SpinePlayer::load(cache_root, k, poses))
        })
        .map(|sp| PetPlayer::Spine(Box::new(sp)))
        .unwrap_or(PetPlayer::None)
}

fn handle_cli_early_exit(args: &[String], rt_dir: &Path) -> bool {
    if args.iter().any(|a| a == "--quit") {
        let _ = try_send_existing_instance(rt_dir, "quit");
        return true;
    }
    let init_cmd = if args.iter().any(|a| a == "--quick-chat") {
        "quick_chat"
    } else {
        "show"
    };
    !args.iter().any(|a| a == "--allow-multi") && try_send_existing_instance(rt_dir, init_cmd)
}

fn compute_initial_window_pos(
    settings: &PetSettings,
    pet_h: i32,
    win_w: i32,
    win_h: i32,
    scr: &ScreenMetrics,
) -> (f32, f32) {
    let init_foot_off = if settings.desktop_hud_style == "rings" { 56 + pet_h } else { 98 + pet_h };
    let init_margin = if settings.desktop_hud_style == "rings" { 10 } else { win_h - init_foot_off };
    let init_x = (scr.work_right - win_w - 40).max(scr.work_left) as f32;
    let init_y = (scr.work_bottom - win_h + init_margin) as f32;
    (init_x, init_y)
}

static PANIC_TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe fn cleanup_app_state(hwnd: HWND, state: &mut AppState) {
    PANIC_TRAY_HWND.store(0, Ordering::SeqCst);
    app::hotkeys::unregister_all_hotkeys(hwnd);
    if let Some(c) = state.agy_cancel.take() {
        c.store(true, Ordering::Relaxed);
    }
    state.companions.destroy_all();
    state.mcp.stop();
    if let Some(ipc) = state.ipc.take() {
        ipc.stop();
    }
    Shell_NotifyIconW(NIM_DELETE, &state.tray_nid);
    if !state.tray_hicon.is_null() {
        DestroyIcon(state.tray_hicon);
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
}

fn main() {
    enable_per_monitor_dpi();
    let rig_data = find_rig_data_root();
    let app_root = find_app_root(&rig_data);
    let rt_dir = runtime_dir(&rig_data);
    crate::core::init_diagnostic_log(&rt_dir.join("diagnostics.log"));
    let panic_log = rt_dir.join("rust-pet-panic.log");
    std::panic::set_hook(Box::new(move |info| {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        crate::core::append_rotating_log(&panic_log, &format!("[{secs}] PANIC: {info}"), 64 * 1024);
        let th = PANIC_TRAY_HWND.swap(0, Ordering::SeqCst);
        if th != 0 {
            let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = th as HWND;
            nid.uID = 1;
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
        }
    }));
    crate::core::diagnostics::install_crash_hook(rt_dir.clone());
    let cache_root = rig_data.join("ark-models").join("cache");
    let poses_path = rig_data.join("spine").join("custom_poses.json");

    let args: Vec<String> = std::env::args().collect();
    if handle_cli_early_exit(&args, &rt_dir) {
        return;
    }

    let _instance_guard = if args.iter().any(|a| a == "--allow-multi") {
        None
    } else {
        match SingleInstanceGuard::acquire("Local\\AntigravityDesktopPetInstance") {
            Ok(guard) => Some(guard),
            Err(true) => {
                let init_cmd = if args.iter().any(|a| a == "--quick-chat") {
                    "quick_chat"
                } else {
                    "show"
                };
                for attempt in 0..15 {
                    if try_send_existing_instance(&rt_dir, init_cmd) {
                        break;
                    }
                    if attempt < 14 {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
                return;
            }
            Err(false) => {
                crate::core::record_diagnostic("startup", "SingleInstanceGuard::acquire failed");
                None
            }
        }
    };

    let boot_guard = crate::core::diagnostics::BootGuard::record_startup(&rt_dir);
    let safe_mode = boot_guard.is_safe_mode();
    if safe_mode {
        crate::core::record_diagnostic("boot_guard", "Safe-Mode activated after rapid crashes");
    }
    let _ = BOOT_GUARD.set(Mutex::new((boot_guard, Instant::now())));
    let mut settings = load_settings(&rt_dir);
    if safe_mode {
        settings.companion_pets.clear();
    }
    sync_windows_startup_on_launch(settings.windows_startup);
    let poses = Arc::new(CustomPoseStore::load(&poses_path));
    let personas = Arc::new(PersonaStore::load(&rig_data));
    let affinity = Arc::new(AffinityStore::load(&rig_data));
    let i18n = I18nStore::load(&app_root);
    let hud = HudRenderer::new();
    let assistant = Arc::new(AssistantStore::load(&rt_dir));
    let catalog = Arc::new(load_catalog(&rig_data, &app_root, &settings.language));
    let all_models = list_all_cached_models(&cache_root);
    let active_player = load_initial_player(&cache_root, &all_models, &settings, &args, &poses);

    let (pet_size, pet_h, win_w, win_h) =
        AppState::compute_layout(settings.desktop_size, &settings.desktop_hud_style);
    let scr = query_screen_metrics(1200, 600, settings.multi_monitor);
    let (init_x, init_y) = compute_initial_window_pos(&settings, pet_h, win_w, win_h, &scr);

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(std::ptr::null());
        let hwnd = create_pet_window(hinst, &settings, init_x as i32, init_y as i32, win_w, win_h);
        if hwnd.is_null() {
            crate::core::record_diagnostic("startup", "create_pet_window returned null");
            return;
        }
        let hwnd_raw = hwnd as isize;

        let (mcp_wake_tx, mcp_rx) = relay_channel(hwnd_raw, WM_MCP_CMD);
        let approval_tx = mcp_wake_tx.clone();
        let mcp_enabled = !safe_mode
            && assistant
                .get_mcp_config()
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        let mcp = Arc::new(McpServerHandle::start_with_enabled(
            Arc::clone(&assistant),
            rt_dir.clone(),
            mcp_wake_tx,
            json!({ "petId": settings.pet_id }),
            mcp_enabled,
        ));
        let prts_overlay = Arc::new(AnnotationOverlayHandle::spawn());
        let desktop_ctl = Arc::new(DesktopController::new(
            Box::new(Win32Backend::default()),
            Arc::new(OverlayAdapter(Arc::clone(&prts_overlay))),
            Arc::new(McpApprovalPrompter::new(approval_tx)),
            ControlConfig { remote_enabled: settings.desktop_control_enabled, ..Default::default() },
        ));
        mcp.set_desktop_controller(Arc::clone(&desktop_ctl));
        set_exclude_from_capture(hwnd, settings.capture_exclude_pet);
        let (ipc, ipc_rx) = match start_ipc_server(rt_dir.clone(), hwnd, WM_IPC_EVENT) {
            Ok((h, rx)) => (Some(h), rx),
            Err(e) => {
                crate::core::record_diagnostic("ipc", &format!("start_ipc_server failed: {e}"));
                (None, mpsc::channel().1)
            }
        };
        let init_online = is_antigravity_running();
        let (agy_tx, agy_rx) = mpsc::channel::<AgyStreamEvent>();
        let (pet_chat_tx, pet_chat_rx) = mpsc::channel::<PetChatEvent>();
        let (tray_wake_tx, tray_rx) = relay_channel(hwnd_raw, WM_TRAY_ACTION);
        let (st_wake_tx, studio_ui_rx) = relay_channel(hwnd_raw, WM_STUDIO_UI_ACT);
        let (telem_tx, telemetry_rx) = relay_channel(hwnd_raw, WM_TELEMETRY_READY);
        let (init_metrics, _) = crate::core::telemetry::collect_initial_metrics(&app_root, &rt_dir, &settings);
        let telemetry = crate::core::telemetry::TelemetryHandle::spawn(
            app_root.clone(),
            rt_dir.clone(),
            crate::core::telemetry::TelemetryPrefs::from_settings(&settings),
            telem_tx,
        );

        let tb_msg = RegisterWindowMessageW(wide_null("TaskbarCreated").as_ptr());
        let reg_hk = settings.global_hotkey.clone();
        let hotkey_ok = app::hotkeys::register_all_hotkeys(hwnd, &settings);

        let init_hicon = load_app_icon(hinst, 32);
        if !init_hicon.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, init_hicon as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, init_hicon as isize);
        }
        let nid = add_tray_icon(hwnd, init_hicon, APP_TITLE, WM_TRAYICON);
        PANIC_TRAY_HWND.store(hwnd as isize, Ordering::SeqCst);

        let now = Instant::now();
        let mut state = Box::new(AppState {
            hwnd,
            rig_data: rig_data.clone(),
            app_root: app_root.clone(),
            rt_dir: rt_dir.clone(),
            cache_root: cache_root.clone(),
            poses: Arc::clone(&poses),
            personas: Arc::clone(&personas),
            affinity: Arc::clone(&affinity),
            social: SocialDirector::new(),
            social_main_dir: None,
            social_main_bubble: None,
            i18n,
            hud,
            assistant: Arc::clone(&assistant),
            mcp: Arc::clone(&mcp),
            mcp_rx,
            desktop_ctl: Arc::clone(&desktop_ctl),
            prts_overlay,
            ipc,
            ipc_rx,
            quick_chat: QuickChatWindow::new(hinst, hwnd),
            agy_tx,
            agy_rx,
            agy_cancel: None,
            pet_chat_tx,
            pet_chat_rx,
            approval_card: ApprovalCardWindow::new(hinst, rt_dir.clone()),
            companions: CompanionManager::new(hinst, hwnd, cache_root),
            hover_dock: HoverDockOverlay::new(hinst, settings.capture_exclude_pet),
            hover_dwell_start: None,
            hover_leave_start: None,
            tray_menu: TrayMenuWindow::new(hinst, tray_wake_tx),
            tray_rx,
            studio_win: {
                let mut win = StudioWindow::new(
                    hinst,
                    rig_data,
                    assistant,
                    mcp,
                    st_wake_tx,
                    poses,
                    Arc::clone(&catalog),
                    Arc::clone(&affinity),
                    Arc::clone(&personas),
                );
                win.set_desktop_controller(Arc::clone(&desktop_ctl));
                win
            },
            studio_ui_rx,
            tray_nid: nid,
            tray_hicon: init_hicon,
            msg_taskbar_created: tb_msg,
            last_tray_tip: String::new(),
            last_mcp_status_fp: 0,
            catalog,
            all_models,
            pinned_action: None,
            settings,
            metrics: init_metrics,
            telemetry,
            telemetry_rx,
            antigravity_open: init_online,
            user_visible: true,
            hidden_by_fullscreen: false,
            ghost_clickthrough: false,
            player: active_player,
            phys: PetPhysics::new(init_x, init_y),
            scr,
            barriers: enumerate_window_barriers(hwnd),
            surface: DibSurface::new(win_w, win_h),
            canvas_rgba: vec![0u8; (win_w as usize) * (win_h as usize) * 4],
            sprite_rgba: Vec::new(),
            sprite_w: 0,
            sprite_h: 0,
            pet_size,
            pet_h,
            win_w,
            win_h,
            local_bubble: None,
            particles: Vec::new(),
            next_ambient_at: now + std::time::Duration::from_secs(24),
            dragging: false,
            drag_moved: false,
            drag_off_x: 0,
            drag_off_y: 0,
            press_cursor: POINT { x: 0, y: 0 },
            last_cursor: POINT { x: 0, y: 0 },
            last_cursor_t: now,
            last_frame_t: now,
            grab_quote_shown: false,
            fall_quote_shown: false,
            click_streak: 0,
            last_click_at: None,
            last_hook_phase: String::new(),
            last_sync_check: now - std::time::Duration::from_secs(5),
            last_card_check: now,
            focus_until: None,
            focus_mins: DEFAULT_FOCUS_MINS,
            meeting_dnd_until: None,
            registered_hotkey: reg_hk,
            hotkey_ok,
            pet_count_dirty: false,
            smooth_vis_bot: 0.0,
            in_menu: false,
            topmost_tick: 0,
            frame_timer_ms: FRAME_TIMER_ACTIVE_MS,
            sync_timer_ms: SYNC_TIMER_ONLINE_MS,
            static_render_sig: None,
            static_vis_bounds: (0, 0),
            wave_rt: crate::app::render_loop::wave_runtime::WaveRuntime::new(&rt_dir),
        });

        state.poll_antigravity_sync();
        state.refresh_tray_badge(true);
        state.companions.sync_desired(
            &state.settings,
            &state.metrics,
            &state.catalog,
            &state.settings.language,
        );
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut *state as *mut AppState as isize);
        if let Some(idx) = args.iter().position(|a| a == "--dump-studio-tabs") {
            let dir_str = args.get(idx + 1).map(|s| s.as_str()).unwrap_or("scratch/ui_dump");
            let out_dir = PathBuf::from(dir_str);
            for tab in ["catalog", "companions", "quota", "assistant", "mcp", "workspaces", "settings"] {
                if let Err(e) = state.studio_win.dump_tab_png(
                    tab,
                    &state.settings,
                    &state.metrics,
                    state.antigravity_open,
                    state.user_visible,
                    &out_dir.join(format!("studio_{tab}.png")),
                ) {
                    crate::core::record_diagnostic("dump_ui", &format!("studio_{tab}: {e}"));
                }
            }
            let snap = state.build_tray_snapshot();
            if let Err(e) = state.tray_menu.dump_snapshot_png(snap, &out_dir.join("tray_menu.png")) {
                crate::core::record_diagnostic("dump_ui", &format!("tray_menu: {e}"));
            }
            if let Err(e) = state.approval_card.dump_sample_png(&out_dir.join("approval_card.png"), &state.settings.language) {
                crate::core::record_diagnostic("dump_ui", &format!("approval_card: {e}"));
            }
            mark_boot_guard_clean_exit();
            cleanup_app_state(hwnd, &mut state);
            return;
        }
        state.render_and_present();
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        state.apply_topmost();
        if let Some(idx) = args.iter().position(|a| a == "--studio-tab") {
            let tab_name = args.get(idx + 1).map(|s| s.as_str()).unwrap_or("catalog");
            state.open_native_studio();
            state.studio_win.set_tab_by_name(tab_name);
        }
        SetTimer(hwnd, TIMER_FRAME, FRAME_TIMER_ACTIVE_MS, None);
        SetTimer(hwnd, TIMER_SYNC, SYNC_TIMER_ONLINE_MS, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        mark_boot_guard_clean_exit();
        cleanup_app_state(hwnd, &mut state);
    }
}
