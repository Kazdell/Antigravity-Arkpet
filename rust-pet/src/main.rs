#![cfg_attr(not(feature = "perf_probe"), windows_subsystem = "windows")]

mod app;
mod app_runtime;
mod bridges;
mod core;
mod engine;
mod platform;
mod ui;

#[cfg(feature = "perf_probe")]
#[path = "../perf_harness/perf_probe.rs"]
mod perf_probe;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use serde_json::json;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DispatchMessageW, GetMessageW, PostMessageW, RegisterWindowMessageW,
    SendMessageW, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage, GWLP_USERDATA,
    ICON_BIG, ICON_SMALL, MSG, SW_SHOWNOACTIVATE, WM_SETICON,
};

use app::tray_bridge::{add_tray_icon, load_app_icon};
use app::{
    list_all_cached_models, spawn_cached_models_scan, AppState, McpApprovalPrompter, OverlayAdapter, TIMER_FRAME, TIMER_SYNC,
};
use app_runtime::{
    create_pet_window, mark_boot_guard_clean_exit, set_boot_guard, WM_IPC_EVENT, WM_MCP_CMD,
    WM_STUDIO_UI_ACT, WM_TELEMETRY_READY, WM_TRAYICON, WM_TRAY_ACTION,
};
use bridges::agy_stream::AgyStreamEvent;
use bridges::ipc::{start_ipc_server, try_send_existing_instance};
use bridges::mcp_server::McpServerHandle;
use bridges::pet_chat::PetChatEvent;
use core::affinity::AffinityStore;
use core::assistant::AssistantStore;
use core::constants::{
    APP_TITLE, DEFAULT_FOCUS_MINS, DEFAULT_PET_KEY, DEFAULT_RIG_DATA_DIR, FRAME_TIMER_ACTIVE_MS,
    SYNC_TIMER_ONLINE_MS,
};
use core::desktop_control::{ControlConfig, DesktopController, Win32Backend};
use core::i18n::{find_app_root, I18nStore};
use core::persona::PersonaStore;
use core::settings::{load_settings, runtime_dir, PetSettings};
use engine::catalog::load_catalog;
use engine::physics::{
    enumerate_window_barriers, query_screen_metrics, PetPhysics, ScreenMetrics,
};
use engine::poses::CustomPoseStore;
use engine::social_director::SocialDirector;
use engine::spine::SpinePlayer;
use engine::PetPlayer;
use platform::desktop_ctl::capture::set_exclude_from_capture;
use platform::gfx::{wide_null, DibSurface};
use platform::sys::{
    enable_per_monitor_dpi, is_antigravity_running, sync_windows_startup_on_launch,
    SingleInstanceGuard,
};
use ui::approval::ApprovalCardWindow;
use ui::companions::CompanionManager;
use ui::hover_dock::HoverDockOverlay;
use ui::hud::HudRenderer;
use ui::overlay::AnnotationOverlayHandle;
use ui::quick_chat::QuickChatWindow;
use ui::studio::StudioWindow;
use ui::tray_menu::TrayMenuWindow;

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
    settings: &PetSettings,
    args: &[String],
    poses: &CustomPoseStore,
) -> (PetPlayer, Vec<String>, Option<mpsc::Receiver<Vec<String>>>) {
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
    if let Ok(sp) = SpinePlayer::load(cache_root, &initial_key, poses) {
        let rx = spawn_cached_models_scan(cache_root.to_path_buf());
        return (PetPlayer::Spine(Box::new(sp)), vec![initial_key], Some(rx));
    }
    if let Ok(sp) = SpinePlayer::load(cache_root, DEFAULT_PET_KEY, poses) {
        let rx = spawn_cached_models_scan(cache_root.to_path_buf());
        return (PetPlayer::Spine(Box::new(sp)), vec![DEFAULT_PET_KEY.to_string()], Some(rx));
    }
    let all_models = list_all_cached_models(cache_root);
    let player = all_models
        .first()
        .ok_or_else(|| "No cached Spine models found".to_string())
        .and_then(|k| SpinePlayer::load(cache_root, k, poses))
        .map(|sp| PetPlayer::Spine(Box::new(sp)))
        .unwrap_or(PetPlayer::None);
    (player, all_models, None)
}

fn handle_cli_early_exit(args: &[String], rt_dir: &Path, app_root: &Path) -> bool {
    if args.get(1).map(String::as_str) == Some("mcp") {
        crate::core::assistant::mcp_setup::run_mcp_cli(args, rt_dir, app_root);
        return true;
    }
    #[cfg(feature = "perf_probe")]
    if args.iter().any(|a| a == "--perf-probe") {
        perf_probe::run(args);
        return true;
    }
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
    let early_args: Vec<String> = std::env::args().collect();
    if let Some(code) = platform::sys::memory::try_run_elevated_flush_cli(&early_args) {
        std::process::exit(code);
    }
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
    if handle_cli_early_exit(&args, &rt_dir, &app_root) {
        return;
    }

    let handoff = platform::sys::elevation::parse_handoff_args(&args);
    if let Some(old_pid) = handoff.wait_pid {
        if !platform::sys::elevation::wait_for_pid_exit(old_pid, 5_000) {
            crate::core::record_diagnostic("elevation", &format!("wait_for_pid_exit timed out after 5000ms for pid={old_pid}"));
        }
    }
    let instance_guard = if args.iter().any(|a| a == "--allow-multi" || a == "--dump-studio-tabs") {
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
                // P5-01: Progressive backoff (10 -> 20 -> 40 -> 80ms, total deadline >= 1.5s).
                const BACKOFF_MS: [u64; 22] = [
                    10, 20, 40, 80, 80, 80, 80, 80, 80, 80, 80,
                    80, 80, 80, 80, 80, 80, 80, 80, 80, 80, 80,
                ];
                for &delay_ms in &BACKOFF_MS {
                    if try_send_existing_instance(&rt_dir, init_cmd) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                return;
            }
            Err(false) => {
                crate::core::record_diagnostic("startup", "SingleInstanceGuard::acquire failed");
                None
            }
        }
    };

    let boot_guard = if handoff.mode != platform::sys::elevation::HandoffMode::None {
        crate::core::diagnostics::BootGuard::record_handoff_startup(&rt_dir)
    } else {
        crate::core::diagnostics::BootGuard::record_startup(&rt_dir)
    };
    let safe_mode = boot_guard.is_safe_mode();
    if safe_mode {
        crate::core::record_diagnostic("boot_guard", "Safe-Mode activated after rapid crashes");
    }
    set_boot_guard(boot_guard);
    let mut settings = load_settings(&rt_dir);
    if settings.dev_admin_enabled
        && !platform::sys::elevation::is_elevated()
        && handoff.mode == platform::sys::elevation::HandoffMode::None
        && !safe_mode
    {
        match platform::sys::elevation::relaunch_elevated(&[]) {
            Ok(()) => {
                mark_boot_guard_clean_exit();
                drop(instance_guard);
                return;
            }
            Err(e) => {
                crate::core::record_diagnostic("elevation", &format!("auto-elevate on launch skipped: {e}"));
            }
        }
    }
    if safe_mode {
        settings.companion_pets.clear();
    }
    if let Err(e) = sync_windows_startup_on_launch(settings.windows_startup, settings.dev_admin_enabled, &rt_dir) {
        crate::core::record_diagnostic("elevation", &e);
    }
    let assistant = Arc::new(AssistantStore::load(&rt_dir));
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

        // Load heavy disk/Spine assets while MCP listener & Tailscale warmup run in parallel.
        let poses = Arc::new(CustomPoseStore::load(&poses_path));
        let personas = Arc::new(PersonaStore::load(&rig_data));
        let affinity = Arc::new(AffinityStore::load(&rig_data));
        let i18n = I18nStore::load(&app_root);
        let hud = HudRenderer::new();
        let catalog = Arc::new(load_catalog(&rig_data, &app_root, &settings.language));
        let (active_player, all_models, cached_models_rx) =
            load_initial_player(&cache_root, &settings, &args, &poses);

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
        let ram_history = Arc::new(std::sync::Mutex::new(crate::core::sys_health::RamHistoryRing::new()));
        let ram_worker = Arc::new(crate::platform::sys::ram_worker::RamSnapshotWorker::start(
            crate::platform::sys::ram_worker::DEFAULT_RAM_INTERVAL_MS,
        ));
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
            instance_guard,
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
            studio_win: StudioWindow::new(
                hinst,
                rig_data,
                assistant,
                mcp,
                st_wake_tx,
                poses,
                Arc::clone(&catalog),
                Arc::clone(&affinity),
                Arc::clone(&personas),
                Arc::clone(&desktop_ctl),
                Arc::clone(&ram_worker),
                Arc::clone(&ram_history),
            ),
            studio_ui_rx,
            tray_nid: nid,
            tray_hicon: init_hicon,
            msg_taskbar_created: tb_msg,
            last_tray_tip: String::new(),
            last_mcp_status_fp: 0,
            catalog,
            all_models,
            cached_models_rx,
            pinned_action: None,
            settings,
            metrics: init_metrics,
            telemetry,
            telemetry_rx,
            antigravity_open: init_online,
            user_visible: true,
            hidden_by_fullscreen: false,
            display_off: false,
            session_locked: false,
            system_suspended: false,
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
            last_topology_key: String::new(),
            sys_ram: ram_worker.latest().ram.clone(),
            ram_worker,
            ram_history,
            last_sys_seq: 0,
            last_ram_interval_ms: crate::platform::sys::ram_worker::DEFAULT_RAM_INTERVAL_MS,
            cached_power_info: crate::platform::sys::ram_worker::read_system_power_status(),
            sys_top_procs: Vec::new(),
            sys_health_mon: crate::core::sys_health::SysHealthMonitor::new(),
            app_boot_t: now,
            ram_flush_rx: None,
            ram_flush_busy: false,
            was_studio_visible: false,
            ws_trim_gate: crate::platform::sys::memory::WorkingSetTrimGate::new(0),
        });

        state.sync_ui_theme_surfaces();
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
            use crate::core::settings::CatppuccinFlavor;
            let dir_str = args.get(idx + 1).map(|s| s.as_str()).unwrap_or("scratch/ui_dump");
            let base_dir = PathBuf::from(dir_str);
            for (tag, flavor) in [("mocha", CatppuccinFlavor::Mocha), ("latte", CatppuccinFlavor::Latte)] {
                let out_dir = base_dir.join(tag);
                let mut st_full = state.settings.clone();
                st_full.ui_theme = flavor;
                st_full.dev_mode = Some(true);
                st_full.sidebar_collapsed = false;
                for tab in ["catalog", "companions", "quota", "assistant", "mcp", "workspaces", "system", "settings"] {
                    if let Err(e) = state.studio_win.dump_tab_png_sized(
                        tab,
                        &st_full,
                        &state.metrics,
                        state.antigravity_open,
                        state.user_visible,
                        (1200, 760),
                        &out_dir.join(format!("studio_{tab}.png")),
                    ) {
                        crate::core::record_diagnostic("dump_ui", &format!("{tag}/studio_{tab}: {e}"));
                    }
                }
                let mut st_compact = st_full.clone();
                st_compact.sidebar_collapsed = true;
                for tab in ["catalog", "system", "settings"] {
                    if let Err(e) = state.studio_win.dump_tab_png_sized(
                        tab,
                        &st_compact,
                        &state.metrics,
                        state.antigravity_open,
                        state.user_visible,
                        (960, 620),
                        &out_dir.join(format!("studio_{tab}_960x620.png")),
                    ) {
                        crate::core::record_diagnostic("dump_ui", &format!("{tag}/studio_{tab}_960x620: {e}"));
                    }
                }
                let mut st_comp = st_full.clone();
                st_comp.dev_mode = Some(false);
                if let Err(e) = state.studio_win.dump_tab_png_sized(
                    "catalog",
                    &st_comp,
                    &state.metrics,
                    state.antigravity_open,
                    state.user_visible,
                    (1200, 760),
                    &out_dir.join("studio_catalog_companion_only.png"),
                ) {
                    crate::core::record_diagnostic("dump_ui", &format!("{tag}/studio_catalog_companion_only: {e}"));
                }
                let mut snap = state.build_tray_snapshot();
                snap.ui_theme = flavor;
                snap.dev_mode = false;
                if let Err(e) = state.tray_menu.dump_snapshot_png(snap.clone(), &out_dir.join("tray_menu.png")) {
                    crate::core::record_diagnostic("dump_ui", &format!("{tag}/tray_menu: {e}"));
                }
                snap.dev_mode = true;
                if let Err(e) = state.tray_menu.dump_snapshot_png(snap, &out_dir.join("tray_menu_dev.png")) {
                    crate::core::record_diagnostic("dump_ui", &format!("{tag}/tray_menu_dev: {e}"));
                }
                if let Err(e) = state.approval_card.dump_sample_png(
                    &out_dir.join("approval_card.png"),
                    &state.settings.language,
                    flavor,
                    state.settings.ui_accent,
                ) {
                    crate::core::record_diagnostic("dump_ui", &format!("{tag}/approval_card: {e}"));
                }
                if let Err(e) = state.hover_dock.dump_sample_png(
                    &out_dir.join("hover_dock.png"),
                    flavor,
                    state.settings.ui_accent,
                    &state.settings.language,
                ) {
                    crate::core::record_diagnostic("dump_ui", &format!("{tag}/hover_dock: {e}"));
                }
                if let Err(e) = state.quick_chat.dump_sample_png(
                    &out_dir.join("quick_chat.png"),
                    flavor,
                    state.settings.ui_accent,
                    &state.settings.language,
                ) {
                    crate::core::record_diagnostic("dump_ui", &format!("{tag}/quick_chat: {e}"));
                }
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