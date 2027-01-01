mod input;
mod layout;
mod live;
mod preview;
mod tab_assistant;
mod tab_catalog;
mod tab_companions;
mod tab_mcp;
mod tab_panels;
mod tab_quota;
mod tab_settings;
mod tab_system;
mod tab_workspaces;
pub(in crate::ui::studio) use layout::SettingsFilter;
pub(in crate::ui::studio) use tab_settings::SettingsPreset;
mod widgets;
pub(crate) use widgets::decode_scaled_png_rgba_fit;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, InvalidateRect, UpdateWindow, HBRUSH, HFONT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, IsIconic, KillTimer, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, ShowWindow, GWLP_USERDATA, SW_RESTORE, SW_SHOW, WM_APP, WM_SETFONT,
};

use crate::bridges::mcp_server::McpServerHandle;
use crate::bridges::pet_chat::PetChatProvider;
use crate::core::affinity::AffinityStore;
use crate::core::assistant::AssistantStore;
use crate::core::desktop_control::{DesktopController, SessionState};
use crate::core::persona::{PersonaArchetype, PersonaStore, ReactionParticle};
use crate::core::settings::{CatppuccinFlavor, PetSettings, SnapshotMetrics, ThemeMode, UiAccent};
use crate::engine::catalog::{CatalogGroup, PublicCatalog};
use crate::engine::poses::CustomPoseStore;
use crate::engine::PetPlayer;
use crate::platform::gfx::backdrop::BackdropKind;
use crate::platform::gfx::{make_role_font, DibSurface, FontRole, GdiTextMask, RectI};
use crate::ui::theme::DpiScale;

const DEFAULT_STUDIO_W: i32 = 1220;
const DEFAULT_STUDIO_H: i32 = 760;
pub(in crate::ui::studio) const SIDEBAR_W_EXPANDED: i32 = layout::SIDEBAR_WIDE_DP;
pub(in crate::ui::studio) const SIDEBAR_W_RAIL: i32 = layout::SIDEBAR_COMPACT_DP;
pub(in crate::ui::studio) const STATUSBAR_H: i32 = layout::FOOTER_H_DP;
const HEADER_H: i32 = layout::TOPBAR_H_DP;
const TIMER_PREVIEW: usize = 91;

const WM_APP_SEARCH_CHG: u32 = WM_APP + 61;
const WM_APP_EDIT_ENTER: u32 = WM_APP + 62;
const WM_APP_EDIT_ESC: u32 = WM_APP + 63;
pub(super) const WM_APP_THUMB_READY: u32 = WM_APP + 64;
pub(super) const WM_APP_MODELS_READY: u32 = WM_APP + 65;
pub(super) const WM_APP_EDIT_FOCUS: u32 = WM_APP + 66;

type ModelsCheckRx = Receiver<Result<(PetChatProvider, Vec<String>), String>>;

#[derive(Debug, Clone)]
pub enum StudioAction {
    SelectPet(String, String), ToggleFavorite(String), AddCompanion(Option<String>),
    RemoveCompanion(String), ClearCompanions, GatherCompanions, ShuffleSwarmModels,
    TestChemPair(String, String), TestChemCircle([String; 3]),
    ToggleVisible,
    #[allow(dead_code)]
    OpenQuickChat,
    ApplySettingsPatch(Map<String, Value>), SetSize(i32), SetLanguage(String),
    SetWindowsStartup(bool), ToggleDevAdmin(bool), CatalogReloaded, StopDesktopControl, SetPinnedConversation(String), ForceReconnectMcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTab { Catalog, Assistant, Mcp, Workspaces, Companions, Quota, System, Settings }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum ShellCmd { TogglePresetPopover, ApplyWorkspacePreset(u8), RescuePet, QuickToggleMochaLatte }

pub(in crate::ui::studio) use widgets::TIMER_STUDIO_ANIM;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum CatFilter { Arknights, Bosses, Favorites, Ready }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(in crate::ui::studio) enum CatalogViewMode { Cards, Gallery, Showcase }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(in crate::ui::studio) enum CatalogArtMode { Model, Portrait }

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(in crate::ui::studio) enum HitCmd {
    Close, Minimize, ToggleMaximize, Tab(StudioTab), ToggleVisible, Lang(String), FocusEdit(u8),
    CatFilter(CatFilter), Rarity(i32), CatViewMode(CatalogViewMode),
    SelectGroup(usize), ToggleFav(String),
    PreviewClip(&'static str), ApplyAsMain(String, String),
    AddAsCompanion(String), ImportSpine, PauseDesktopControl, ResumeDesktopControl, StopDesktopControl, GeminiHandoff, OpenGemini, AddNote, AddReminder,
    PinNote(String), DelNote(String), DoneRem(String), DelRem(String),
    CopyBridgeTask(String), CloseBridgeTask(String), ClearDoneBridgeTasks, ToggleMcp,
    CopyMcpToken, CopyMcpUrl, CopyMcpConfig, RotateMcpToken, RevokeMcpOauth,
    SelectTunnelProvider(&'static str), ToggleTunnel, ToggleWarmAlwaysOn, ForceReconnectMcp, CopyMcpDiagnostics, TestMcp, PasteRelayUrl, ResetRelayUrl, OpenExternalUrl(String),
    CreateWorkspace, SelectWorkspace(String), ActivateWorkspace(String), DisableWorkspace,
    DeleteWorkspace(String), AddWorkspaceRoot(String), RemoveWorkspaceRoot(String, String),
    OpenWorkspaceFolder(String), ToggleWorkspaceWrite(String, bool), ToggleWorkspaceShell(String, bool),
    RemoveSavedAllowRule(String, String), ClearSavedAllowRules(String),
    CopyWorkspaceStarterPrompt,
    AddRandCompanion, ClearCompanions, GatherCompanions, ShuffleSwarmModels, SetSwarmMax(i32),
    SetSocialFrequency(&'static str),
    RemoveCompanion(String), ToggleSwarmCompanions, ToggleSetting(&'static str),
    SetHudStyle(&'static str), SetSize(i32), SetApprovalMode(&'static str), ToggleStartup,
    SetPetChatProvider(PetChatProvider), CheckPetChatModels, PastePetChatKey,
    ClearPetChatKey, TogglePetChatNotes,
    ClearSearch,
    PickCompanionForSlot(usize),
    AssignCompanionSlot(usize, String),
    ToggleModelPopover,
    ToggleConvPopover,
    SelectPinnedConv(String),
    SelectPetChatModel(String),
    StartHotkeyCapture,
    AdjustSizeDelta(i32),
    PlayChemEncounter,
    PlayChemPair(String, String),
    PlayChemCircle([String; 3]),
    SaveUserTitle,
    ResetUserTitle,
    TestPrtsOverlay,
    ToggleDiagExpand,
    SetGlobalHotkey(&'static str),
    CopyDiag(String),
    QuickReminder(&'static str),
    ApplySettingsPreset(SettingsPreset),
    SetSettingsFilter(SettingsFilter),
    SetFpsMode(&'static str),
    AdjustPetOpacity(i32),
    AdjustTaskbarYOffset(i32),
    AdjustCompanionScale(i32),
    CancelMcpJob(String),
    SetMcpLogSubTab(bool),
    RefreshMcpSessions,
    PruneDeadMcpSessions,
    RevokeMcpSession(u64),
    ClearRevokedMcpSessions,
    ReconnectAndRecoverMcp,
    SetMouseMode(&'static str),
    SetPetOpacity(u8),
    ToggleSwarmFocus,
    ToggleSidebar,
    ToggleDevMode,
    ToggleThemeDropdown,
    SetThemeMode(ThemeMode),
    SetThemeFlavor(CatppuccinFlavor),
    SetThemeAccent(UiAccent),
    StartRenameWorkspace(String),
    CommitRenameWorkspace,
    CancelRenameWorkspace,
    AddQuickWorkspaceRule(String, &'static str),
    ToggleCmdPalette,
    ExecCmdPalette(usize),
    JumpToSystemTab,
    EquipOutfit(String),
    SetWsSubtab(u8), SetAssistNoteFilter(u8), SetAssistBridgeFilter(u8), SetQuotaSubtab(u8), ToggleMcpGuide, McpSetup(tab_mcp::McpSetupCmd), Shell(ShellCmd), SetSysSubtab(u8), SysU4(u8, u8),
    DismissOverlay,
    DismissToast(usize),
    RequestDeleteWorkspace(String),
    Noop,
    Squad(tab_companions::SquadCmd),
    System(tab_system::SysCmd),
}

pub struct StudioWindow {
    pub(in crate::ui::studio) hwnd: HWND,
    hinst: HINSTANCE,
    rig_data: PathBuf,
    cache_root: PathBuf,
    pub(in crate::ui::studio) assistant: Arc<AssistantStore>,
    pub(in crate::ui::studio) mcp: Arc<McpServerHandle>,
    pub(in crate::ui::studio) affinity: Arc<AffinityStore>,
    pub(in crate::ui::studio) personas: Arc<PersonaStore>,
    pub(in crate::ui::studio) action_tx: Sender<StudioAction>,
    pub(in crate::ui::studio) desktop_ctl: Option<Arc<DesktopController>>,

    edit_search: HWND,
    edit_gemini: HWND,
    edit_note: HWND,
    edit_ws_name: HWND,
    edit_user_title: HWND,
    edit_brush: HBRUSH,

    pub(super) tab: StudioTab,
    pub(in crate::ui::studio) cat_filter: CatFilter,
    pub(super) rarity_filter: i32,
    pub(in crate::ui::studio) cat_view_mode: CatalogViewMode,
    pub(in crate::ui::studio) cat_art_mode: CatalogArtMode,
    pub(super) search_query: String,
    pub(super) catalog: Option<Arc<PublicCatalog>>,
    pub(super) filtered_groups: Vec<CatalogGroup>,
    pub(super) selected_group_idx: usize,
    pub(super) selected_variant_id: String,
    pub(super) preview_clip: &'static str,
    pub(super) preview_flip: bool,
    pub(super) preview_zoom: bool,
    preview_key: String,
    pub(super) preview_player: Option<PetPlayer>,
    pub(super) preview_rgba: Vec<u8>,
    pub(super) preview_zoom_buf: Vec<u8>,
    pub(in crate::ui::studio) preview_center_cache: Option<(String, &'static str, usize, usize, bool, bool, i32)>,
    pub(super) last_preview_t: Instant,
    poses: Arc<CustomPoseStore>,

    pub(super) thumb_cache: HashMap<String, Option<Arc<[u8]>>>,
    pub(in crate::ui::studio) thumb_cache_order: std::collections::VecDeque<String>,
    pub(in crate::ui::studio) thumb_cache_bytes: usize,
    pub(super) pending_chibi: HashSet<String>,
    pub(super) chibi_tx: Option<Sender<(String, String)>>,
    pub(super) grid_scroll: i32,
    pub(super) grid_max_scroll: i32,
    pub(super) assist_scroll: i32,
    pub(super) assist_max_scroll: i32,
    pub(super) bridge_scroll: i32,
    pub(super) bridge_max_scroll: i32,
    pub(super) mcp_log_scroll: i32,
    pub(super) mcp_log_max_scroll: i32,
    pub(in crate::ui::studio) mcp_sessions_ui: tab_mcp::sessions::McpSessionsUiState,
    pub(super) ws_scroll: i32,
    pub(super) ws_max_scroll: i32,
    pub(super) ws_list_scroll: i32,
    pub(super) ws_list_max_scroll: i32,
    pub(super) selected_ws_id: String,
    pub(in crate::ui::studio) ws_renaming_id: Option<String>,
    pub(in crate::ui::studio) ws_rename_buf: String,
    pub(super) ws_subtab: u8,
    pub(super) assist_note_filter: u8,
    pub(super) assist_bridge_filter: u8,
    pub(super) quota_subtab: u8,
    pub(super) checking_pet_chat_models: bool,
    pet_chat_models_rx: Option<ModelsCheckRx>,
    pub(super) quota_scroll: i32,
    pub(super) metrics_rev: u64,
    pub(self) quota_vm: widgets::view_model::RevisionedViewModel<std::rc::Rc<tab_quota::vm::QuotaViewModel>>,
    pub(self) pet_chat_cfg_vm: widgets::view_model::RevisionedViewModel<std::rc::Rc<crate::bridges::pet_chat::PetChatConfig>>,
    pub(super) quota_max_scroll: i32,
    pub(super) set_scroll: i32,
    pub(super) set_max_scroll: i32,
    pub(super) chem_scroll: i32,
    pub(super) chem_max_scroll: i32,
    assist_tick: u32,
    last_assist_fp: u64,

    pub(in crate::ui::studio) settings: PetSettings,
    pub(in crate::ui::studio) metrics: SnapshotMetrics,
    pub(super) antigravity_open: bool,
    pub(in crate::ui::studio) pet_visible: bool,
    pub(in crate::ui::studio) overlay: widgets::overlay_state::OverlayUiState,
    pub(super) focused_edit: Option<u8>,
    pub(super) keyboard_card_focus: bool,
    pub(super) persona_filter: Option<PersonaArchetype>,
    pub(in crate::ui::studio) picking_companion_slot: Option<usize>,
    pub(super) hotkey_capture_active: bool,
    pub(super) flash_card_until: Option<(usize, Instant)>,
    pub(super) inspector_reaction_msg: Option<(String, Instant)>,
    pub(super) inspector_particles: Vec<ReactionParticle>,
    pub(super) diag_expanded: bool,
    pub(in crate::ui::studio) hover_outfit_idx: Option<usize>,
    pub(in crate::ui::studio) suppress_flank_hover: bool,
    pub(in crate::ui::studio) sidebar_auto_collapsed: bool,
    settings_filter: SettingsFilter,

    pub(super) win_w: i32,
    pub(super) win_h: i32,
    pub(super) maximized: bool,
    restore_rc: RECT,
    dragging: bool,
    drag_off: POINT,
    pub(in crate::ui::studio) scroll_drag: Option<ScrollDrag>,
    pub(in crate::ui::studio) scrollbar_tracks: Vec<ScrollbarHit>,
    layout_cache: layout::StudioLayoutCache,
    pub(super) hover_pt: (i32, i32),
    pub(super) last_click_x: i32,
    pub(super) last_hit_rect: RectI,
    last_hover_sig: Option<(i32, i32, i32, i32)>,
    last_live_fp: u64,
    full_dirty: bool,
    preview_dirty: bool,
    pub(super) has_full_frame: bool,
    pub(in crate::ui::studio) zones: Vec<HitZone>,
    pub(super) canvas: Vec<u8>,
    pub(super) surf: DibSurface,
    pub(super) tmask: GdiTextMask,
    pub(in crate::ui::studio) text_cache: std::cell::RefCell<TextCache>,
    pub(in crate::ui::studio) preserve_zones_on_partial: bool,
    pub(in crate::ui::studio) sys_tab: tab_system::SystemTabState,
    pub(super) backdrop: BackdropKind,
    pub(in crate::ui::studio) anim: StudioAnimState,

    pub(super) dpi_scale: DpiScale,
    pub(super) os_dpi_scale: DpiScale,
    pub(super) os_dark_mode: bool,
    pub(super) font_h1: HFONT,
    pub(super) font_h2: HFONT,
    pub(super) font_body: HFONT,
    pub(super) font_small: HFONT,
    pub(super) font_badge: HFONT,
    pub(super) font_mono: HFONT,
    visible: bool,
}

impl Drop for StudioWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() { SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0); DestroyWindow(self.hwnd); }
            for f in [self.font_h1, self.font_h2, self.font_body, self.font_small, self.font_badge, self.font_mono] {
                if !f.is_null() { DeleteObject(f as _); }
            }
            if !self.edit_brush.is_null() { DeleteObject(self.edit_brush as _); }
        }
    }
}

impl StudioWindow {
    /// True while an AI desktop-control session is `Running` or `Paused`.
    pub(super) fn desktop_session_active(&self) -> bool {
        self.desktop_ctl
            .as_ref()
            .is_some_and(|c| matches!(c.status().state, SessionState::Running | SessionState::Reviewing | SessionState::Paused))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        hinst: HINSTANCE,
        rig_data: PathBuf,
        assistant: Arc<AssistantStore>,
        mcp: Arc<McpServerHandle>,
        action_tx: Sender<StudioAction>,
        poses: Arc<CustomPoseStore>,
        catalog: Arc<PublicCatalog>,
        affinity: Arc<AffinityStore>,
        personas: Arc<PersonaStore>,
        desktop_ctl: Arc<DesktopController>,
        ram_worker: Arc<crate::platform::sys::ram_worker::RamSnapshotWorker>,
        ram_history: Arc<std::sync::Mutex<crate::core::sys_health::RamHistoryRing>>,
    ) -> Box<Self> {
        let cache_root = rig_data.join("ark-models").join("cache");
        let edit_brush = unsafe {
            CreateSolidBrush(
                crate::ui::theme::ThemePalette::for_theme(
                    crate::ui::theme::CatppuccinFlavor::Mocha,
                    crate::ui::theme::UiAccent::Mauve,
                )
                .edit_bg_colorref(),
            )
        };
        let dpi_scale = DpiScale::DEFAULT;

        Box::new(Self {
            hwnd: std::ptr::null_mut(), hinst, rig_data, cache_root, assistant, mcp, affinity, personas, action_tx, desktop_ctl: Some(desktop_ctl),
            edit_search: std::ptr::null_mut(), edit_gemini: std::ptr::null_mut(), edit_note: std::ptr::null_mut(), edit_ws_name: std::ptr::null_mut(), edit_user_title: std::ptr::null_mut(), edit_brush,
            tab: StudioTab::Catalog, cat_filter: CatFilter::Arknights, rarity_filter: 0,
            cat_view_mode: CatalogViewMode::Gallery, cat_art_mode: CatalogArtMode::Portrait, search_query: String::new(),
            catalog: Some(catalog), filtered_groups: Vec::new(), selected_group_idx: 0, selected_variant_id: String::new(),
            preview_clip: "idle", preview_flip: false, preview_zoom: false, preview_key: String::new(),
            preview_player: None, preview_rgba: Vec::new(), preview_zoom_buf: Vec::new(), preview_center_cache: None, last_preview_t: Instant::now(), poses,
            thumb_cache: HashMap::new(), thumb_cache_order: std::collections::VecDeque::new(), thumb_cache_bytes: 0, pending_chibi: HashSet::new(), chibi_tx: None, grid_scroll: 0, grid_max_scroll: 0, assist_scroll: 0, assist_max_scroll: 0, bridge_scroll: 0, bridge_max_scroll: 0, mcp_log_scroll: 0, mcp_log_max_scroll: 0, mcp_sessions_ui: tab_mcp::sessions::McpSessionsUiState::default(), ws_scroll: 0, ws_max_scroll: 0, ws_list_scroll: 0, ws_list_max_scroll: 0, selected_ws_id: String::new(), ws_renaming_id: None, ws_rename_buf: String::new(), ws_subtab: 0, assist_note_filter: 0, assist_bridge_filter: 0, quota_subtab: 0, checking_pet_chat_models: false, pet_chat_models_rx: None, quota_scroll: 0, metrics_rev: 1, quota_vm: widgets::view_model::RevisionedViewModel::default(), pet_chat_cfg_vm: widgets::view_model::RevisionedViewModel::default(), quota_max_scroll: 0, set_scroll: 0, set_max_scroll: 0, settings_filter: SettingsFilter::default(), chem_scroll: 0, chem_max_scroll: 0, assist_tick: 0, last_assist_fp: 0,
            settings: PetSettings::default(), metrics: SnapshotMetrics::default(), antigravity_open: false, pet_visible: true,
            overlay: widgets::overlay_state::OverlayUiState::default(),
            focused_edit: None, keyboard_card_focus: false, persona_filter: None, picking_companion_slot: None,
            hotkey_capture_active: false, flash_card_until: None,
            inspector_reaction_msg: None, inspector_particles: Vec::new(), diag_expanded: false,
            hover_outfit_idx: None, suppress_flank_hover: false, sidebar_auto_collapsed: false,
            win_w: DEFAULT_STUDIO_W, win_h: DEFAULT_STUDIO_H, maximized: false,
            restore_rc: RECT { left: 160, top: 100, right: 160 + DEFAULT_STUDIO_W, bottom: 100 + DEFAULT_STUDIO_H },
            dragging: false, drag_off: POINT { x: 0, y: 0 }, scroll_drag: None, scrollbar_tracks: Vec::new(), layout_cache: layout::StudioLayoutCache::default(), hover_pt: (-1, -1), last_click_x: 0, last_hit_rect: RectI::default(), last_hover_sig: None, last_live_fp: 0, full_dirty: true, preview_dirty: false, has_full_frame: false, zones: Vec::new(),
            canvas: Vec::new(),
            surf: DibSurface::empty(), tmask: GdiTextMask::new(1120, 44),
            text_cache: std::cell::RefCell::new(TextCache::new()),
            preserve_zones_on_partial: false,
            sys_tab: tab_system::SystemTabState::new(ram_worker, ram_history),
            backdrop: BackdropKind::OpaqueObsidian, anim: Self::anim_new(),
            dpi_scale,
            os_dpi_scale: dpi_scale,
            os_dark_mode: crate::platform::gfx::backdrop::BackdropKind::is_windows_dark_mode(),
            font_h1: make_role_font(FontRole::Display, dpi_scale.dp(16), true),
            font_h2: make_role_font(FontRole::Text, dpi_scale.dp(13), true),
            font_body: make_role_font(FontRole::Text, dpi_scale.dp(13), false),
            font_small: make_role_font(FontRole::Text, dpi_scale.dp(12), false),
            font_badge: make_role_font(FontRole::Text, dpi_scale.dp(11), true),
            font_mono: make_role_font(FontRole::Mono, dpi_scale.dp(12), true),
            visible: false,
        })
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn is_system_tab_open(&self) -> bool {
        self.visible && self.tab == StudioTab::System
    }

    pub(super) fn invalidate(&mut self) {
        self.full_dirty = true; self.layout_cache.clear_dirty_rect();
        if !self.hwnd.is_null() { unsafe { InvalidateRect(self.hwnd, std::ptr::null(), 0) }; }
    }

    pub(super) fn invalidate_rect(&mut self, r: RectI) {
        self.invalidate_rect_tracked(r);
    }

    pub(super) fn tr(&self, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        crate::core::i18n::tr(&self.settings.language, vi, en, zh)
    }

    pub(super) fn lang_code(&self) -> &'static str {
        crate::core::i18n::I18nStore::normalize_lang(&self.settings.language)
    }

    pub(in crate::ui::studio) fn is_sidebar_collapsed(&self) -> bool {
        self.settings.sidebar_collapsed || self.sidebar_auto_collapsed
    }

    pub(in crate::ui::studio) fn effective_theme(&self) -> CatppuccinFlavor {
        self.settings.resolved_theme(self.os_dark_mode)
    }

    pub(in crate::ui::studio) fn sync_effective_scale(&mut self) {
        let next = crate::ui::theme::effective_ui_scale(self.os_dpi_scale, self.win_w, self.win_h);
        if (next.0 - self.dpi_scale.0).abs() > 0.005 {
            self.dpi_scale = next;
            self.rebuild_fonts();
            self.tmask.clear_cache();
            self.preview_center_cache = None;
            self.sync_child_edits();
        }
    }

    pub(in crate::ui::studio) fn animated_sidebar_w(&self) -> i32 {
        let rail = self.dpi_scale.dp(SIDEBAR_W_RAIL);
        let exp = self.dpi_scale.dp(SIDEBAR_W_EXPANDED);
        let t = self.anim_sidebar_expand_factor(!self.is_sidebar_collapsed());
        (rail as f32 + (exp - rail) as f32 * t).round() as i32
    }

    pub(in crate::ui::studio) fn has_active_overlay_popover(&self) -> bool {
        Self::overlay_is_blocking(&self.overlay.active)
    }

    pub(in crate::ui::studio) fn dismiss_all_overlays(&mut self) {
        self.overlay.active = widgets::overlay_state::ActiveOverlay::None;
        self.overlay.last_overlay_rect = None;
        self.overlay.cmd_palette_query.clear();
        self.overlay.cmd_palette_sel = 0;
        self.overlay.pending_delete_ws = None;
        self.overlay.pending_delete_preset = None;
        self.overlay.picker_query.clear();
        self.overlay.picker_sel = 0;
        self.picking_companion_slot = None;
        self.sys_tab.u4.cleanup_drawer_open = false;
        self.sys_tab.u4.inspected_spike = None;
        self.sync_child_edits();
    }

    pub(in crate::ui::studio) fn visible_tabs_for(dev_mode: bool) -> Vec<StudioTab> {
        if dev_mode {
            vec![
                StudioTab::Catalog,
                StudioTab::Companions,
                StudioTab::Assistant,
                StudioTab::System,
                StudioTab::Mcp,
                StudioTab::Workspaces,
                StudioTab::Quota,
                StudioTab::Settings,
            ]
        } else {
            vec![
                StudioTab::Catalog,
                StudioTab::Companions,
                StudioTab::Assistant,
                StudioTab::System,
                StudioTab::Settings,
            ]
        }
    }

    pub(in crate::ui::studio) fn visible_tabs(&self) -> Vec<StudioTab> {
        Self::visible_tabs_for(self.settings.is_dev_mode())
    }

    pub(in crate::ui::studio) fn cached_pet_chat_config(&mut self) -> std::rc::Rc<crate::bridges::pet_chat::PetChatConfig> {
        let rev = crate::bridges::pet_chat::pet_chat_config_rev();
        let rt_dir = self.assistant.rt_dir();
        let key = widgets::view_model::ViewCacheKey::new(rev, 0);
        self.pet_chat_cfg_vm
            .get_or_rebuild(key, |dst| {
                *dst = std::rc::Rc::new(crate::bridges::pet_chat::load_pet_chat_config(&rt_dir));
            })
            .clone()
    }

    pub(in crate::ui::studio) fn refresh_theme_resources(&mut self) {
        self.text_cache.borrow_mut().clear();
        let pal = self.palette();
        unsafe {
            if !self.edit_brush.is_null() {
                DeleteObject(self.edit_brush as _);
            }
            self.edit_brush = CreateSolidBrush(pal.edit_bg_colorref());
            if !self.hwnd.is_null() {
                self.backdrop = crate::platform::gfx::backdrop::apply_studio_backdrop(self.hwnd, pal.is_dark());
                InvalidateRect(self.hwnd, std::ptr::null(), 0);
            }
            for eh in [self.edit_search, self.edit_gemini, self.edit_note, self.edit_ws_name, self.edit_user_title] {
                if !eh.is_null() {
                    InvalidateRect(eh, std::ptr::null(), 1);
                }
            }
        }
    }

    pub(super) fn layouts(&mut self) -> layout::StudioLayoutCache {
        let sw = self.animated_sidebar_w();
        let comp_max = self.settings.swarm_max_companions.clamp(1, 5) as usize;
        self.layout_cache
            .resolve(self.win_w, self.win_h, sw, self.dpi_scale, comp_max)
    }

    fn rebuild_fonts(&mut self) {
        self.text_cache.borrow_mut().clear();
        let s = self.dpi_scale;
        unsafe {
            for f in [self.font_h1, self.font_h2, self.font_body, self.font_small, self.font_badge, self.font_mono] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
        self.font_h1 = make_role_font(FontRole::Display, s.dp(16), true);
        self.font_h2 = make_role_font(FontRole::Text, s.dp(13), true);
        self.font_body = make_role_font(FontRole::Text, s.dp(13), false);
        self.font_small = make_role_font(FontRole::Text, s.dp(12), false);
        self.font_badge = make_role_font(FontRole::Text, s.dp(11), true);
        self.font_mono = make_role_font(FontRole::Mono, s.dp(12), true);
        unsafe {
            for eh in [self.edit_search, self.edit_gemini, self.edit_note, self.edit_ws_name, self.edit_user_title] {
                if !eh.is_null() {
                    SendMessageW(eh, WM_SETFONT, self.font_small as usize, 1);
                }
            }
        }
    }


    pub fn set_catalog(&mut self, catalog: Arc<PublicCatalog>) {
        let changed = self.catalog.as_ref().is_none_or(|cur| !Arc::ptr_eq(cur, &catalog));
        if changed {
            self.catalog = Some(catalog);
            self.rebuild_filtered_groups();
            if self.visible { self.invalidate(); }
        }
    }

    pub fn set_tab_by_name(&mut self, name: &str) {
        self.tab = match name.trim().to_ascii_lowercase().as_str() {
            "assistant" | "notes" => StudioTab::Assistant,
            "mcp" | "control" | "desktop" => StudioTab::Mcp,
            "workspaces" | "workspace" | "projects" => StudioTab::Workspaces,
            "companions" | "swarm" => StudioTab::Companions,
            "quota" | "stats" => StudioTab::Quota,
            "system" | "ram" | "memory" => StudioTab::System,
            "settings" => StudioTab::Settings,
            _ => StudioTab::Catalog,
        };
        if self.tab != StudioTab::Catalog {
            self.pending_chibi.clear();
        }
        self.sync_child_edits();
        self.sync_preview_timer();
        self.invalidate();
    }

    pub fn open(&mut self, settings: &PetSettings, metrics: &SnapshotMetrics, online: bool, visible: bool) {
        self.ensure_window();
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.metrics_rev = self.metrics_rev.wrapping_add(1);
        self.antigravity_open = online;
        self.pet_visible = visible;
        self.rebuild_filtered_groups();
        self.inspect_current_pet();
        self.sync_user_title_edit();
        self.sync_child_edits();
        self.ensure_surface_buffers();
        self.visible = true;
        self.render_canvas();
        self.full_dirty = false;
        self.preview_dirty = false;
        self.has_full_frame = true;
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_RESTORE);
            } else {
                ShowWindow(self.hwnd, SW_SHOW);
            }
            SetForegroundWindow(self.hwnd);
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
            UpdateWindow(self.hwnd);
        }
        self.sync_preview_timer();
    }

    /// P4-01 + SP-5: Run 33Hz TIMER_PREVIEW only while Studio is visible on the Catalog tab.
    pub(super) fn sync_preview_timer(&self) {
        let act = crate::platform::sys::activity::app_activity();
        act.set_studio_open(self.visible);
        act.set_active_tab(self.tab as u8);
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            if self.visible && self.tab == StudioTab::Catalog && IsIconic(self.hwnd) == 0 {
                SetTimer(self.hwnd, TIMER_PREVIEW, 30, None);
            } else {
                KillTimer(self.hwnd, TIMER_PREVIEW);
            }
        }
    }

    pub fn sync_live(&mut self, settings: &PetSettings, metrics: &SnapshotMetrics, online: bool, visible: bool) {
        let theme_changed = settings.ui_theme != self.settings.ui_theme
            || settings.ui_theme_mode != self.settings.ui_theme_mode
            || settings.ui_accent != self.settings.ui_accent;
        let fp = Self::compute_live_fingerprint(settings, metrics, online, visible);
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.metrics_rev = self.metrics_rev.wrapping_add(1);
        self.antigravity_open = online;
        self.pet_visible = visible;
        self.sync_user_title_edit();
        if theme_changed && !self.hwnd.is_null() {
            self.refresh_theme_resources();
        }
        if self.visible && fp != self.last_live_fp {
            self.last_live_fp = fp;
            if self.cat_filter == CatFilter::Favorites {
                self.rebuild_filtered_groups();
            }
            if theme_changed {
                self.invalidate();
            } else {
                let content = self.layouts().shell.content;
                self.invalidate_rect(content);
            }
        }
    }

    pub(in crate::ui::studio) fn patch_setting(&self, key: &str, val: serde_json::Value) {
        let mut m = serde_json::Map::new();
        m.insert(key.to_string(), val);
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dump_tab_png_sized(
        &mut self,
        tab_name: &str,
        settings: &crate::core::settings::PetSettings,
        metrics: &crate::core::settings::SnapshotMetrics,
        online: bool,
        visible: bool,
        size: (i32, i32),
        out_path: &std::path::Path,
    ) -> Result<(), String> {
        self.ensure_window();
        self.win_w = self.dpi_scale.dp(size.0).max(self.dpi_scale.dp(960));
        self.win_h = self.dpi_scale.dp(size.1).max(self.dpi_scale.dp(620));
        self.sidebar_auto_collapsed = self.win_w < self.dpi_scale.dp(layout::SIDEBAR_AUTO_COMPACT_W_DP);
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.metrics_rev = self.metrics_rev.wrapping_add(1);
        self.antigravity_open = online;
        self.pet_visible = visible;
        self.rebuild_filtered_groups();
        self.inspect_current_pet();
        self.set_tab_by_name(tab_name);
        if self.tab == StudioTab::System {
            self.sys_tab.refresh_sync_for_dump();
        }
        self.ensure_exact_surface_buffers();
        self.render_canvas();
        let png = crate::platform::desktop_ctl::capture::encode_rgba_png(
            &self.canvas,
            self.win_w as u32,
            self.win_h as u32,
        )
        .map_err(|e| e.to_string())?;
        if let Some(p) = out_path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        std::fs::write(out_path, png).map_err(|e| e.to_string())
    }

    pub(in crate::ui::studio) fn set_banner(&mut self, msg: impl Into<String>, ok: bool) {
        let tone = if ok { widgets::BadgeTone::Ok } else { widgets::BadgeTone::Danger };
        Self::push_toast(&mut self.overlay.toasts, tone, msg.into());
        self.invalidate();
    }
}



#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextMeasureKey { font_id: u8, len: u32, hash: u64 }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextTruncateKey { font_id: u8, max_w: i32, len: u32, hash: u64 }
#[inline]
fn hash_text_key(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}
#[derive(Debug, Default)]
pub(in crate::ui::studio) struct TextCache {
    measure: std::collections::HashMap<TextMeasureKey, (i32, i32)>,
    truncate: std::collections::HashMap<TextTruncateKey, String>,
}
impl TextCache {
    pub(in crate::ui::studio) fn new() -> Self {
        Self { measure: std::collections::HashMap::with_capacity(128), truncate: std::collections::HashMap::with_capacity(64) }
    }
    pub(in crate::ui::studio) fn clear(&mut self) { self.measure.clear(); self.truncate.clear(); }
    pub(in crate::ui::studio) fn measure_or_insert(&mut self, font_id: u8, text: &str, compute: impl FnOnce() -> (i32, i32)) -> (i32, i32) {
        if font_id == u8::MAX || text.len() > 512 { return compute(); }
        let key = TextMeasureKey { font_id, len: text.len() as u32, hash: hash_text_key(text) };
        if let Some(&dims) = self.measure.get(&key) { return dims; }
        let dims = compute();
        if self.measure.len() >= 512 { self.measure.clear(); }
        self.measure.insert(key, dims);
        dims
    }
    pub(in crate::ui::studio) fn truncate_or_insert(&mut self, font_id: u8, max_w: i32, text: &str, compute: impl FnOnce() -> String) -> String {
        if font_id == u8::MAX || text.len() > 512 { return compute(); }
        let key = TextTruncateKey { font_id, max_w, len: text.len() as u32, hash: hash_text_key(text) };
        if let Some(hit) = self.truncate.get(&key) { return hit.clone(); }
        let out = compute();
        if self.truncate.len() >= 256 { self.truncate.clear(); }
        self.truncate.insert(key, out.clone());
        out
    }
}

pub(in crate::ui::studio) use widgets::anim::StudioAnimState;
pub(in crate::ui::studio) use widgets::overlay_state::{HitZone, ScrollDrag, ScrollTarget, ScrollbarHit};

impl StudioWindow {
    pub(in crate::ui::studio) fn resolve_pet_display_and_persona(
        &self,
        pet_id: &str,
    ) -> (String, String, i32) {
        if let Some(v) = self.catalog.as_ref().and_then(|c| c.by_id.get(pet_id)) {
            return (v.name.clone(), v.series.clone(), v.rarity);
        }
        let canon = self.affinity.canonical_key(pet_id);
        let fallback = if canon.is_empty() {
            pet_id.to_string()
        } else {
            canon
        };
        (fallback, String::new(), 0)
    }
}