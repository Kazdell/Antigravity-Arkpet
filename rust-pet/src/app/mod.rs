pub mod actions;
pub mod hotkeys;
pub mod layout_memory;
pub mod render_loop;
pub mod tray_bridge;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use serde_json::json;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Shell::NOTIFYICONDATAW;
use windows_sys::Win32::UI::WindowsAndMessaging::{HICON, WM_APP};

pub(crate) const WM_IPC_EVENT: u32 = WM_APP + 3;
pub(crate) const WM_AGY_EVENT: u32 = WM_APP + 5;
pub(crate) const HOTKEY_ID_QUICK_CHAT: i32 = 1;
pub(crate) const TIMER_FRAME: usize = 1;
pub(crate) const TIMER_SYNC: usize = 2;

pub(crate) fn spawn_cached_models_scan(cache_root: PathBuf) -> mpsc::Receiver<Vec<String>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("pet-cache-scan".into())
        .spawn(move || {
            let _ = tx.send(list_all_cached_models(&cache_root));
        });
    rx
}

pub(crate) fn list_all_cached_models(cache_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(cache_root) {
        for ent in rd.flatten() {
            let p = ent.path();
            if let Some(name) = p.is_dir().then(|| p.file_name().and_then(|s| s.to_str())).flatten() {
                if crate::engine::spine::find_rig_files(cache_root, name).is_some() {
                    out.push(name.to_string());
                }
            }
        }
    }
    out.sort();
    out
}

use crate::bridges::agy_stream::AgyStreamEvent;
use crate::bridges::ipc::{IpcEvent, LocalIpcHandle};
use crate::bridges::mcp_server::{McpPetCommand, McpServerHandle};
use crate::bridges::pet_chat::PetChatEvent;
use crate::core::affinity::AffinityStore;
use crate::core::assistant::{new_id, now_epoch_f64, AssistantStore};
use crate::core::desktop_control::{
    ApprovalPrompter, DesktopController, OverlayShape, OverlaySink,
};
use crate::platform::desktop_ctl::CaptureRect;
use crate::ui::overlay::{AnnotationOverlayHandle, OverlayGraphic};
use crate::core::i18n::I18nStore;
use crate::core::persona::{ParticleKind, PersonaSpec, PersonaStore, ReactionParticle};
use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::engine::social_director::{ActorDirective, SocialDirector};
use crate::engine::catalog::PublicCatalog;
use crate::engine::physics::{PetPhysics, ScreenMetrics, WindowBarrier};
use crate::engine::poses::CustomPoseStore;
use crate::engine::PetPlayer;
use crate::platform::gfx::DibSurface;
use crate::ui::approval::ApprovalCardWindow;
use crate::ui::companions::CompanionManager;
use crate::ui::hover_dock::HoverDockOverlay;
use crate::ui::hud::HudRenderer;
use crate::ui::quick_chat::QuickChatWindow;
use crate::ui::studio::{StudioAction, StudioWindow};
use crate::ui::tray_menu::{TrayAction, TrayMenuWindow};

pub(crate) struct AppState {
    pub(crate) hwnd: HWND,
    pub(crate) rig_data: PathBuf,
    pub(crate) app_root: PathBuf,
    pub(crate) rt_dir: PathBuf,
    pub(crate) cache_root: PathBuf,
    pub(crate) poses: Arc<CustomPoseStore>,
    pub(crate) personas: Arc<PersonaStore>,
    pub(crate) affinity: Arc<AffinityStore>,
    pub(crate) social: SocialDirector,
    pub(crate) social_main_dir: Option<ActorDirective>,
    pub(crate) social_main_bubble: Option<String>,
    pub(crate) i18n: I18nStore,
    pub(crate) hud: HudRenderer,
    pub(crate) assistant: Arc<AssistantStore>,
    pub(crate) mcp: Arc<McpServerHandle>,
    pub(crate) mcp_rx: mpsc::Receiver<McpPetCommand>,
    pub(crate) desktop_ctl: Arc<DesktopController>,
    #[allow(dead_code)] // keeps the overlay window thread alive
    pub(crate) prts_overlay: Arc<AnnotationOverlayHandle>,
    pub(crate) instance_guard: Option<crate::platform::sys::SingleInstanceGuard>,
    pub(crate) ipc: Option<LocalIpcHandle>,
    pub(crate) ipc_rx: mpsc::Receiver<IpcEvent>,
    pub(crate) quick_chat: QuickChatWindow,
    pub(crate) agy_tx: mpsc::Sender<AgyStreamEvent>,
    pub(crate) agy_rx: mpsc::Receiver<AgyStreamEvent>,
    pub(crate) agy_cancel: Option<Arc<AtomicBool>>,
    pub(crate) pet_chat_tx: mpsc::Sender<PetChatEvent>,
    pub(crate) pet_chat_rx: mpsc::Receiver<PetChatEvent>,
    pub(crate) approval_card: ApprovalCardWindow,
    pub(crate) companions: CompanionManager,
    pub(crate) hover_dock: HoverDockOverlay,
    pub(crate) hover_dwell_start: Option<Instant>,
    pub(crate) hover_leave_start: Option<Instant>,
    pub(crate) tray_menu: TrayMenuWindow,
    pub(crate) tray_rx: mpsc::Receiver<TrayAction>,
    pub(crate) studio_win: Box<StudioWindow>,
    pub(crate) studio_ui_rx: mpsc::Receiver<StudioAction>,
    pub(crate) tray_nid: NOTIFYICONDATAW,
    pub(crate) tray_hicon: HICON,
    pub(crate) msg_taskbar_created: u32,
    pub(crate) last_tray_tip: String,
    pub(crate) last_mcp_status_fp: u64,
    pub(crate) catalog: Arc<PublicCatalog>,
    pub(crate) all_models: Vec<String>,
    pub(crate) cached_models_rx: Option<mpsc::Receiver<Vec<String>>>,
    pub(crate) pinned_action: Option<String>,
    pub(crate) settings: PetSettings,
    pub(crate) metrics: SnapshotMetrics,
    pub(crate) telemetry: crate::core::telemetry::TelemetryHandle,
    pub(crate) telemetry_rx: mpsc::Receiver<(SnapshotMetrics, bool)>,
    pub(crate) antigravity_open: bool,
    pub(crate) user_visible: bool,
    pub(crate) hidden_by_fullscreen: bool,
    pub(crate) display_off: bool,
    pub(crate) session_locked: bool,
    pub(crate) system_suspended: bool,
    pub(crate) ghost_clickthrough: bool,
    pub(crate) player: PetPlayer,
    pub(crate) phys: PetPhysics,
    pub(crate) scr: ScreenMetrics,
    pub(crate) barriers: Vec<WindowBarrier>,
    pub(crate) surface: DibSurface,
    pub(crate) canvas_rgba: Vec<u8>,
    pub(crate) sprite_rgba: Vec<u8>,
    pub(crate) sprite_w: usize,
    pub(crate) sprite_h: usize,
    pub(crate) pet_size: i32,
    pub(crate) pet_h: i32,
    pub(crate) win_w: i32,
    pub(crate) win_h: i32,
    pub(crate) local_bubble: Option<(String, Instant)>,
    pub(crate) particles: Vec<ReactionParticle>,
    pub(crate) next_ambient_at: Instant,
    pub(crate) dragging: bool,
    pub(crate) drag_moved: bool,
    pub(crate) drag_off_x: i32,
    pub(crate) drag_off_y: i32,
    pub(crate) press_cursor: POINT,
    pub(crate) last_cursor: POINT,
    pub(crate) last_cursor_t: Instant,
    pub(crate) last_frame_t: Instant,
    pub(crate) grab_quote_shown: bool,
    pub(crate) fall_quote_shown: bool,
    pub(crate) click_streak: u32,
    pub(crate) last_click_at: Option<Instant>,
    pub(crate) last_hook_phase: String,
    pub(crate) last_sync_check: Instant,
    pub(crate) last_card_check: Instant,
    pub(crate) focus_until: Option<Instant>,
    pub(crate) focus_mins: u64,
    pub(crate) meeting_dnd_until: Option<Option<Instant>>,
    pub(crate) registered_hotkey: String,
    pub(crate) hotkey_ok: bool,
    pub(crate) pet_count_dirty: bool,
    pub(crate) smooth_vis_bot: f32,
    pub(crate) in_menu: bool,
    pub(crate) topmost_tick: u32,
    pub(crate) frame_timer_ms: u32,
    pub(crate) sync_timer_ms: u32,
    pub(crate) static_render_sig: Option<u64>,
    pub(crate) static_vis_bounds: (usize, usize),
    pub(crate) wave_rt: crate::app::render_loop::wave_runtime::WaveRuntime,
    pub(crate) last_topology_key: String,
    pub(crate) ram_worker: Arc<crate::platform::sys::ram_worker::RamSnapshotWorker>,
    pub(crate) ram_history: Arc<std::sync::Mutex<crate::core::sys_health::RamHistoryRing>>,
    pub(crate) last_sys_seq: u64,
    pub(crate) last_ram_interval_ms: u64,
    pub(crate) cached_power_info: crate::platform::sys::ram_worker::SystemPowerInfo,
    pub(crate) sys_ram: crate::platform::sys::memory::RamSnapshot,
    pub(crate) sys_top_procs: Vec<crate::platform::sys::cleanup::TopProcessGroup>,
    pub(crate) sys_health_mon: crate::core::sys_health::SysHealthMonitor,
    pub(crate) app_boot_t: Instant,
    pub(crate) ram_flush_rx: Option<mpsc::Receiver<crate::platform::sys::memory::FlushReport>>,
    pub(crate) ram_flush_busy: bool,
    pub(crate) was_studio_visible: bool,
    pub(crate) ws_trim_gate: crate::platform::sys::memory::WorkingSetTrimGate,
}

impl AppState {
    pub(crate) fn patch_setting(&self, key: &str, value: serde_json::Value) {
        let mut m = serde_json::Map::new();
        m.insert(key.into(), value);
        crate::core::settings::patch_settings_atomic(&self.rt_dir, m);
    }

    pub(crate) fn current_persona(&self) -> PersonaSpec {
        let (name, series, rarity) = if let Some(entry) = self.find_catalog_entry(&self.settings.pet_id) {
            (entry.name.as_str(), entry.series.as_str(), entry.rarity)
        } else {
            ("", "", 4)
        };
        self.personas.resolve(&self.settings.pet_id, name, series, rarity)
    }

    pub(crate) fn resolve_pet_display_name(&self) -> String {
        if let Some(entry) = self.find_catalog_entry(&self.settings.pet_id) {
            if !entry.name.trim().is_empty() {
                return entry.name.clone();
            }
        }
        if !self.metrics.pet_display_name.trim().is_empty() {
            return self.metrics.pet_display_name.clone();
        }
        let lbl = self.player.id_label();
        if !lbl.is_empty() {
            return lbl.to_string();
        }
        self.settings
            .pet_id
            .strip_prefix("ark:")
            .unwrap_or(&self.settings.pet_id)
            .to_string()
    }

    pub(crate) fn pick_pet_quote(
        &mut self,
        event_key: &str,
        combo: u32,
        target: Option<&str>,
    ) -> String {
        let spec = self.current_persona();
        let name = self.resolve_pet_display_name();
        let lang = self.settings.language.as_str();
        let hero = self.personas.hero_quotes(&self.settings.pet_id, event_key, lang);
        self.i18n
            .pick_persona_quote(lang, &spec, event_key, &name, combo, target, hero, &self.settings.user_title)
    }

    pub(crate) fn push_pet_particle(&mut self, x: f32, y: f32, kind: ParticleKind) {
        self.particles.push(ReactionParticle::new(x, y, 1.0, kind));
    }

    pub(crate) fn is_meeting_dnd(&self) -> bool {
        match self.meeting_dnd_until {
            None => false,
            Some(None) => true,
            Some(Some(deadline)) => Instant::now() < deadline,
        }
    }

    pub(crate) fn is_power_paused(&self) -> bool {
        self.display_off || self.session_locked || self.system_suspended
    }

    pub(crate) fn current_monitor_work_rects(&self) -> Vec<layout_memory::WorkRect> {
        let rects: Vec<layout_memory::WorkRect> = crate::platform::sys::enumerate_monitor_work_rects()
            .into_iter()
            .map(|m| (m.left, m.top, m.right, m.bottom))
            .collect();
        if !rects.is_empty() {
            rects
        } else {
            vec![(self.scr.work_left, self.scr.work_top, self.scr.work_right, self.scr.work_bottom)]
        }
    }

    /// Returns `Some(new_key)` when monitor topology changes since `last_key`, updating `last_key`.
    pub(crate) fn check_topology_change(&self, last_key: &mut String) -> Option<String> {
        let key = layout_memory::compute_topology_key(&self.current_monitor_work_rects());
        if key != *last_key {
            *last_key = key.clone();
            Some(key)
        } else {
            None
        }
    }

    /// Called on `WM_DISPLAYCHANGE` to persist/restore pet placement across monitor topologies.
    pub(crate) fn on_display_change(&mut self) {
        let rects = self.current_monitor_work_rects();
        let mut prev_key = self.last_topology_key.clone();
        if self.check_topology_change(&mut prev_key).is_some() {
            let mut store = layout_memory::LayoutMemoryStore::load(&self.rt_dir);
            if let Some((rx, ry)) = store.restore_position(&rects, self.win_w, self.win_h) {
                self.phys.x = rx as f32;
                self.phys.y = ry as f32;
            } else {
                let _ = store.record_position(
                    &rects,
                    self.phys.x.round() as i32,
                    self.phys.y.round() as i32,
                    self.win_w,
                    self.win_h,
                );
                let _ = store.save(&self.rt_dir);
            }
            self.last_topology_key = prev_key;
        }
    }

    pub(crate) fn broadcast_state_sync(&mut self) {
        self.companions.sync_desired(
            &self.settings,
            &self.metrics,
            &self.catalog,
            &self.settings.language,
        );
        self.quick_chat
            .sync_snapshot(&self.metrics, &self.settings, &self.settings.language);
        self.sync_studio_shared();
    }
}

/// Maps desktop-control overlay shapes onto the PRTS annotation overlay window.
pub(crate) struct OverlayAdapter(pub(crate) Arc<AnnotationOverlayHandle>);

fn to_graphic(shape: &OverlayShape) -> OverlayGraphic {
    let lbl = |s: &str| (!s.is_empty()).then(|| s.to_string());
    match shape {
        OverlayShape::Box { x, y, w, h, label } => {
            OverlayGraphic::Box { x: *x as f32, y: *y as f32, w: *w as f32, h: *h as f32, label: lbl(label) }
        }
        OverlayShape::Circle { x, y, radius_px, label } => OverlayGraphic::Circle {
            x: *x as f32,
            y: *y as f32,
            radius_px: *radius_px as f32,
            label: lbl(label),
        },
        OverlayShape::Arrow { from_x, from_y, to_x, to_y } => OverlayGraphic::Arrow {
            from_x: *from_x as f32,
            from_y: *from_y as f32,
            to_x: *to_x as f32,
            to_y: *to_y as f32,
        },
        OverlayShape::Label { x, y, text } => {
            OverlayGraphic::Label { x: *x as f32, y: *y as f32, text: text.clone() }
        }
    }
}

impl OverlaySink for OverlayAdapter {
    fn show(&self, bounds: CaptureRect, shapes: &[OverlayShape], ttl_ms: u64) {
        self.0.show(bounds, shapes.iter().map(to_graphic).collect(), ttl_ms);
    }
    fn clear(&self) {
        self.0.clear();
    }
    fn set_hidden_for_capture(&self, hidden: bool) {
        self.0.set_hidden_for_capture(hidden);
    }
}

/// Routes desktop-control approvals through the pet approval card (respects `off` mode; remembers `allow_always` grants per session).
pub(crate) struct McpApprovalPrompter {
    pub(crate) tx: mpsc::Sender<McpPetCommand>,
    session_allowed: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl McpApprovalPrompter {
    pub(crate) fn new(tx: mpsc::Sender<McpPetCommand>) -> Self {
        Self {
            tx,
            session_allowed: std::sync::Mutex::new(std::collections::HashSet::new()),
        }
    }
}

impl ApprovalPrompter for McpApprovalPrompter {
    fn request_approval(
        &self,
        summary: &str,
        detail: &str,
        target: &str,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        const MAX_SESSION_GRANTS: usize = 64;
        let grant_key = if matches!(target, "browser" | "keyboard") {
            format!("{summary}|{target}|{detail}")
        } else {
            format!("{summary}|{target}")
        };
        if target != "session" {
            let guard = self.session_allowed.lock().unwrap_or_else(|e| e.into_inner());
            if guard.contains(&grant_key) {
                return Ok(());
            }
        }
        let (reply_tx, reply_rx) = mpsc::channel::<String>();
        let now = now_epoch_f64();
        let payload = json!({
            "id": new_id("dive_appr"),
            "tool": "desktop_control",
            "target": target,
            "detail": detail,
            "summary": summary,
            "kind": "risky",
            "source": "mcp",
            "forcePrompt": true,
            "createdAt": now * 1000.0,
            "expiresAt": (now + 25.0) * 1000.0,
        });
        self.tx
            .send(McpPetCommand::RequestApproval { payload, reply_tx })
            .map_err(|_| "Approval channel unavailable".to_string())?;
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut wait_ms: u64 = 5;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("ACCESS_DENIED: cancelled".to_string());
            }
            let res = match reply_rx.try_recv() {
                Ok(dec) => Ok(dec),
                Err(mpsc::TryRecvError::Disconnected) => Err(mpsc::RecvTimeoutError::Disconnected),
                Err(mpsc::TryRecvError::Empty) => {
                    let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                        return Err("APPROVAL_PENDING: waiting for local approval on Desktop Pet (click Allow or Resume in Tray/Studio)".to_string());
                    };
                    let step = Duration::from_millis(wait_ms).min(rem);
                    wait_ms = (wait_ms * 2).min(40);
                    reply_rx.recv_timeout(step)
                }
            };
            match res {
                Ok(dec) if matches!(dec.as_str(), "allow" | "allow_always" | "allow_folder") => {
                    if dec == "allow_always" && target != "session" {
                        let mut guard = self.session_allowed.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.len() < MAX_SESSION_GRANTS {
                            guard.insert(grant_key);
                        }
                    }
                    return Ok(());
                }
                Ok(_) => return Err("ACCESS_DENIED: user denied the request".to_string()),
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err("APPROVAL_PENDING: waiting for local approval on Desktop Pet (click Allow or Resume in Tray/Studio)".to_string())
                }
                Err(_) => return Err("ACCESS_DENIED: approval timed out".to_string()),
            }
        }
    }
}

#[cfg(test)]
mod approval_prompter_tests {
    use super::*;

    #[test]
    fn allow_always_caches_non_session_grants_only() {
        let (tx, rx) = mpsc::channel();
        let prompter = McpApprovalPrompter::new(tx);
        let cancel = AtomicBool::new(false);

        let responder = std::thread::spawn(move || {
            for _ in 0..3 {
                if let Ok(McpPetCommand::RequestApproval { reply_tx, .. }) = rx.recv() {
                    let _ = reply_tx.send("allow_always".to_string());
                }
            }
        });

        assert!(prompter.request_approval("Paste into active window", "hi", "active window", &cancel).is_ok());
        // Cached: must NOT send another RequestApproval
        assert!(prompter.request_approval("Paste into active window", "bye", "active window", &cancel).is_ok());
        // Session resumes must NEVER be cached
        assert!(prompter.request_approval("Resume desktop control", "resume", "session", &cancel).is_ok());
        assert!(prompter.request_approval("Resume desktop control", "resume", "session", &cancel).is_ok());
        drop(prompter);
        responder.join().unwrap();
    }

    #[test]
    fn browser_grants_are_scoped_by_detail() {
        let (tx, rx) = mpsc::channel();
        let prompter = McpApprovalPrompter::new(tx);
        let cancel = AtomicBool::new(false);
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let asked_c = asked.clone();

        let responder = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok(McpPetCommand::RequestApproval { reply_tx, .. }) = rx.recv() {
                    asked_c.fetch_add(1, Ordering::SeqCst);
                    let _ = reply_tx.send("allow_always".to_string());
                }
            }
        });

        assert!(prompter.request_approval("Open URL", "http://127.0.0.1:3000", "browser", &cancel).is_ok());
        // Same URL is cached.
        assert!(prompter.request_approval("Open URL", "http://127.0.0.1:3000", "browser", &cancel).is_ok());
        // Different URL must prompt again.
        assert!(prompter.request_approval("Open URL", "http://192.168.1.10", "browser", &cancel).is_ok());
        drop(prompter);
        responder.join().unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }
}