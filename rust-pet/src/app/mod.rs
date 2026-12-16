pub mod actions;
pub mod render_loop;
pub mod tray_bridge;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Instant, SystemTime};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Shell::NOTIFYICONDATAW;
use windows_sys::Win32::UI::WindowsAndMessaging::{HICON, WM_APP};

pub(crate) const WM_AGY_EVENT: u32 = WM_APP + 5;
pub(crate) const HOTKEY_ID_QUICK_CHAT: i32 = 1;
pub(crate) const TIMER_FRAME: usize = 1;
pub(crate) const TIMER_SYNC: usize = 2;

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
use crate::core::assistant::AssistantStore;
use crate::core::i18n::I18nStore;
use crate::core::persona::{ParticleKind, PersonaSpec, PersonaStore, ReactionParticle};
use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::core::social_director::{ActorDirective, SocialDirector};
use crate::engine::catalog::{CatalogVariant, PublicCatalog};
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
    pub(crate) affinity: AffinityStore,
    pub(crate) social: SocialDirector,
    pub(crate) social_main_dir: Option<ActorDirective>,
    pub(crate) social_main_bubble: Option<String>,
    pub(crate) i18n: I18nStore,
    pub(crate) hud: HudRenderer,
    pub(crate) assistant: Arc<AssistantStore>,
    pub(crate) mcp: Arc<McpServerHandle>,
    pub(crate) mcp_rx: mpsc::Receiver<McpPetCommand>,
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
    pub(crate) catalog_entries: Vec<CatalogVariant>,
    pub(crate) profile_list: Vec<(String, String)>,
    pub(crate) all_models: Vec<String>,
    pub(crate) settings: PetSettings,
    pub(crate) metrics: SnapshotMetrics,
    pub(crate) last_snap_mtime: Option<SystemTime>,
    pub(crate) antigravity_open: bool,
    pub(crate) user_visible: bool,
    pub(crate) hidden_by_fullscreen: bool,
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
    pub(crate) pet_count_dirty: bool,
    pub(crate) smooth_vis_bot: f32,
    pub(crate) in_menu: bool,
    pub(crate) topmost_tick: u32,
    pub(crate) frame_timer_ms: u32,
    pub(crate) sync_timer_ms: u32,
}

impl AppState {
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
            .pick_persona_quote(lang, &spec, event_key, &name, combo, target, hero)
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

    pub(crate) fn broadcast_state_sync(&mut self) {
        self.companions.sync_desired(
            &self.settings,
            &self.metrics,
            &self.catalog_entries,
            &self.settings.language,
        );
        self.quick_chat
            .sync_snapshot(&self.metrics, &self.settings, &self.settings.language);
        self.sync_studio_shared();
    }
}
