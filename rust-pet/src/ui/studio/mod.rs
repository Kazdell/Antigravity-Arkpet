mod anim;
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
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};

use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect,
    MonitorFromPoint, SetBkColor, SetTextColor, UpdateWindow, HBRUSH, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetSystemMetrics,
    GetWindowLongPtrW, IsIconic, IsZoomed, KillTimer, LoadCursorW, LoadIconW, LoadImageW,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, ICON_BIG, ICON_SMALL,
    IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, NCCALCSIZE_PARAMS, SIZE_MINIMIZED,
    SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME, SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE,
    SW_SHOW, WM_APP, WM_CLOSE, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCALCSIZE, WM_NCCREATE, WM_PAINT, WM_RBUTTONUP, WM_SETFONT, WM_SETICON, WM_SETTINGCHANGE,
    WM_SIZE, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use crate::bridges::mcp_server::McpServerHandle;
use crate::bridges::pet_chat::PetChatProvider;
use crate::core::affinity::AffinityStore;
use crate::core::assistant::AssistantStore;
use crate::core::desktop_control::{DesktopController, SessionState};
use crate::core::persona::{PersonaArchetype, PersonaStore, ReactionParticle};
use crate::core::settings::{PetSettings, SnapshotMetrics};
use crate::engine::catalog::{CatalogGroup, PublicCatalog};
use crate::engine::poses::CustomPoseStore;
use crate::engine::PetPlayer;
use crate::platform::gfx::backdrop::{apply_studio_backdrop, BackdropKind};
use crate::platform::gfx::{
    make_role_font, wide_null, window_dpi_scale, DibSurface, FontRole, GdiTextMask, RectI,
};
use crate::ui::theme::DpiScale;

const DEFAULT_STUDIO_W: i32 = 1220;
const DEFAULT_STUDIO_H: i32 = 760;
const SIDEBAR_W: i32 = 224;
const HEADER_H: i32 = 46;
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
    ToggleVisible, OpenQuickChat,
    ApplySettingsPatch(Map<String, Value>), SetSize(i32), SetLanguage(String),
    SetWindowsStartup(bool), CatalogReloaded, StopDesktopControl, SetPinnedConversation(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTab { Catalog, Assistant, Mcp, Workspaces, Companions, Quota, Settings }

pub(in crate::ui::studio) use anim::{StudioAnimState, TIMER_STUDIO_ANIM};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum CatFilter { Arknights, Bosses, Favorites, Ready }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum CatalogViewMode { Cards, Gallery, Showcase }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum CatalogArtMode { Model, Portrait }

#[derive(Debug, Clone)]
pub(in crate::ui::studio) enum HitCmd {
    Close, Minimize, ToggleMaximize, Tab(StudioTab), ToggleVisible, QuickChat, Lang(String), FocusEdit(u8),
    CatFilter(CatFilter), Rarity(i32), CatViewMode(CatalogViewMode), CatArtMode(CatalogArtMode),
    TogglePreviewFlip, TogglePreviewZoom, SelectGroup(usize), ToggleFav(String),
    SelectVariant(String), PreviewClip(&'static str), ApplyAsMain(String, String),
    AddAsCompanion(String), ImportSpine, PauseDesktopControl, ResumeDesktopControl, StopDesktopControl, GeminiHandoff, OpenGemini, AddNote, AddReminder,
    PinNote(String), DelNote(String), DoneRem(String), DelRem(String),
    CopyBridgeTask(String), CloseBridgeTask(String), ClearDoneBridgeTasks, ToggleMcp,
    CopyMcpToken, CopyMcpUrl, CopyMcpConfig, RotateMcpToken, RevokeMcpOauth,
    SelectTunnelProvider(&'static str), ToggleTunnel, OpenExternalUrl(String),
    CreateWorkspace, SelectWorkspace(String), ActivateWorkspace(String), DisableWorkspace,
    DeleteWorkspace(String), AddWorkspaceRoot(String), RemoveWorkspaceRoot(String, String),
    OpenWorkspaceFolder(String), ToggleWorkspaceWrite(String, bool), ToggleWorkspaceShell(String, bool),
    RemoveSavedAllowRule(String, String), ClearSavedAllowRules(String), ToggleUrlKey, CopyGeminiMcpUrl,
    RotateUrlToken, CopyWorkspaceStarterPrompt,
    AddRandCompanion, ClearCompanions, GatherCompanions, ShuffleSwarmModels, SetSwarmMax(i32),
    SetSocialFrequency(&'static str),
    RemoveCompanion(String), ToggleSwarmCompanions, ToggleSetting(&'static str),
    SetHudStyle(&'static str), SetSize(i32), SetApprovalMode(&'static str), ToggleStartup,
    SetPetChatProvider(PetChatProvider), CheckPetChatModels, PastePetChatKey,
    ClearPetChatKey, TogglePetChatNotes,
    ClearSearch,
    PersonaFilter(Option<PersonaArchetype>),
    PickCompanionForSlot(usize),
    AssignCompanionSlot(usize, String),
    TestInspectorReaction,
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
    SetMouseMode(&'static str),
    SetPetOpacity(u8),
    ToggleSwarmFocus,
}

pub struct StudioWindow {
    hwnd: HWND,
    hinst: HINSTANCE,
    rig_data: PathBuf,
    cache_root: PathBuf,
    pub(super) assistant: Arc<AssistantStore>,
    pub(super) mcp: Arc<McpServerHandle>,
    pub(super) affinity: Arc<AffinityStore>,
    pub(super) personas: Arc<PersonaStore>,
    action_tx: Sender<StudioAction>,
    desktop_ctl: Option<Arc<DesktopController>>,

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
    pub(super) last_preview_t: Instant,
    poses: Arc<CustomPoseStore>,

    pub(super) thumb_cache: HashMap<String, Option<Arc<[u8]>>>,
    pub(super) pending_chibi: HashSet<String>,
    pub(super) chibi_tx: Option<Sender<(String, String)>>,
    pub(super) grid_scroll: i32,
    pub(super) grid_max_scroll: i32,
    pub(super) skin_scroll: i32,
    pub(super) skin_max_scroll: i32,
    pub(super) assist_scroll: i32,
    pub(super) assist_max_scroll: i32,
    pub(super) bridge_scroll: i32,
    pub(super) bridge_max_scroll: i32,
    pub(super) mcp_log_scroll: i32,
    pub(super) mcp_log_max_scroll: i32,
    pub(super) ws_scroll: i32,
    pub(super) ws_max_scroll: i32,
    pub(super) ws_list_scroll: i32,
    pub(super) ws_list_max_scroll: i32,
    pub(super) selected_ws_id: String,
    pub(super) checking_pet_chat_models: bool,
    pet_chat_models_rx: Option<ModelsCheckRx>,
    pub(super) quota_scroll: i32,
    pub(super) quota_max_scroll: i32,
    pub(super) set_scroll: i32,
    pub(super) set_max_scroll: i32,
    pub(super) chem_scroll: i32,
    pub(super) chem_max_scroll: i32,
    assist_tick: u32,
    last_assist_fp: u64,

    pub(super) settings: PetSettings,
    pub(super) metrics: SnapshotMetrics,
    pub(super) antigravity_open: bool,
    pub(super) pet_visible: bool,
    pub(super) banner_msg: Option<(String, bool, Instant)>,

    pub(super) focused_edit: Option<u8>,
    pub(super) keyboard_card_focus: bool,
    pub(super) persona_filter: Option<PersonaArchetype>,
    pub(super) picking_companion_slot: Option<usize>,
    pub(super) ctx_menu: Option<(i32, i32, String, usize)>,
    pub(super) model_popover_open: bool,
    pub(super) conv_popover_open: bool,
    pub(super) conv_popover_rect: RectI,
    pub(super) model_popover_rect: RectI,
    pub(super) hotkey_capture_active: bool,
    pub(super) flash_card_until: Option<(usize, Instant)>,
    pub(super) inspector_reaction_msg: Option<(String, Instant)>,
    pub(super) inspector_particles: Vec<ReactionParticle>,
    pub(super) diag_expanded: bool,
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
    pub(super) backdrop: BackdropKind,
    pub(in crate::ui::studio) anim: StudioAnimState,

    pub(super) dpi_scale: DpiScale,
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
    ) -> Box<Self> {
        let cache_root = rig_data.join("ark-models").join("cache");
        let edit_brush = unsafe { CreateSolidBrush(crate::ui::theme::EDIT_BG_COLORREF) };
        let dpi_scale = DpiScale::DEFAULT;

        Box::new(Self {
            hwnd: std::ptr::null_mut(), hinst, rig_data, cache_root, assistant, mcp, affinity, personas, action_tx, desktop_ctl: Some(desktop_ctl),
            edit_search: std::ptr::null_mut(), edit_gemini: std::ptr::null_mut(), edit_note: std::ptr::null_mut(), edit_ws_name: std::ptr::null_mut(), edit_user_title: std::ptr::null_mut(), edit_brush,
            tab: StudioTab::Catalog, cat_filter: CatFilter::Arknights, rarity_filter: 0,
            cat_view_mode: CatalogViewMode::Gallery, cat_art_mode: CatalogArtMode::Portrait, search_query: String::new(),
            catalog: Some(catalog), filtered_groups: Vec::new(), selected_group_idx: 0, selected_variant_id: String::new(),
            preview_clip: "idle", preview_flip: false, preview_zoom: false, preview_key: String::new(),
            preview_player: None, preview_rgba: Vec::new(), preview_zoom_buf: Vec::new(), last_preview_t: Instant::now(), poses,
            thumb_cache: HashMap::new(), pending_chibi: HashSet::new(), chibi_tx: None, grid_scroll: 0, grid_max_scroll: 0, skin_scroll: 0, skin_max_scroll: 0, assist_scroll: 0, assist_max_scroll: 0, bridge_scroll: 0, bridge_max_scroll: 0, mcp_log_scroll: 0, mcp_log_max_scroll: 0, ws_scroll: 0, ws_max_scroll: 0, ws_list_scroll: 0, ws_list_max_scroll: 0, selected_ws_id: String::new(), checking_pet_chat_models: false, pet_chat_models_rx: None, quota_scroll: 0, quota_max_scroll: 0, set_scroll: 0, set_max_scroll: 0, settings_filter: SettingsFilter::default(), chem_scroll: 0, chem_max_scroll: 0, assist_tick: 0, last_assist_fp: 0,
            settings: PetSettings::default(), metrics: SnapshotMetrics::default(), antigravity_open: false, pet_visible: true, banner_msg: None,
            focused_edit: None, keyboard_card_focus: false, persona_filter: None, picking_companion_slot: None, ctx_menu: None,
            model_popover_open: false, conv_popover_open: false, conv_popover_rect: RectI::default(), model_popover_rect: RectI::default(), hotkey_capture_active: false, flash_card_until: None,
            inspector_reaction_msg: None, inspector_particles: Vec::new(), diag_expanded: false,
            win_w: DEFAULT_STUDIO_W, win_h: DEFAULT_STUDIO_H, maximized: false,
            restore_rc: RECT { left: 160, top: 100, right: 160 + DEFAULT_STUDIO_W, bottom: 100 + DEFAULT_STUDIO_H },
            dragging: false, drag_off: POINT { x: 0, y: 0 }, scroll_drag: None, scrollbar_tracks: Vec::new(), layout_cache: layout::StudioLayoutCache::default(), hover_pt: (-1, -1), last_click_x: 0, last_hit_rect: RectI::default(), last_hover_sig: None, last_live_fp: 0, full_dirty: true, preview_dirty: false, has_full_frame: false, zones: Vec::new(),
            canvas: Vec::new(),
            surf: DibSurface::empty(), tmask: GdiTextMask::new(1120, 44),
            backdrop: BackdropKind::OpaqueObsidian, anim: StudioAnimState::new(),
            dpi_scale,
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

    pub(super) fn invalidate(&mut self) {
        self.full_dirty = true;
        if !self.hwnd.is_null() { unsafe { InvalidateRect(self.hwnd, std::ptr::null(), 0) }; }
    }

    pub(super) fn tr(&self, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        crate::core::i18n::tr(&self.settings.language, vi, en, zh)
    }

    pub(super) fn lang_code(&self) -> &'static str {
        crate::core::i18n::I18nStore::normalize_lang(&self.settings.language)
    }

    pub(super) fn layouts(&mut self) -> layout::StudioLayoutCache {
        let showcase = self.cat_view_mode == CatalogViewMode::Showcase;
        let comp_max = self.settings.swarm_max_companions.clamp(1, 5) as usize;
        self.layout_cache
            .resolve(self.win_w, self.win_h, showcase, self.dpi_scale, comp_max)
    }

    fn rebuild_fonts(&mut self) {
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

    fn ensure_window(&mut self) {
        if !self.hwnd.is_null() { return; }
        unsafe {
            let cls = wide_null("AntigravityPureStudioClass");
            let app_icon_res = std::ptr::without_provenance::<u16>(1);
            let mut hicon_big = LoadImageW(self.hinst, app_icon_res, IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR);
            if hicon_big.is_null() {
                hicon_big = LoadIconW(self.hinst, app_icon_res) as _;
            }
            if hicon_big.is_null() {
                hicon_big = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION) as _;
            }
            let mut hicon_small = LoadImageW(self.hinst, app_icon_res, IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR);
            if hicon_small.is_null() {
                hicon_small = hicon_big;
            }
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS, lpfnWndProc: Some(Self::wnd_proc), cbClsExtra: 0, cbWndExtra: 0,
                hInstance: self.hinst, hIcon: hicon_big as _, hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(), lpszMenuName: std::ptr::null(), lpszClassName: cls.as_ptr(),
            };
            RegisterClassW(&wc);

            let mut cur = POINT { x: 960, y: 540 };
            GetCursorPos(&mut cur);
            let hmon = MonitorFromPoint(cur, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            let has_mon = !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0;
            if has_mon {
                let w = mi.rcWork;
                self.win_w = self.win_w.min((w.right - w.left - 24).max(760));
                self.win_h = self.win_h.min((w.bottom - w.top - 24).max(520));
            }
            let (mut sx, mut sy) = if has_mon {
                let w = mi.rcWork;
                (w.left + ((w.right - w.left - self.win_w) / 2).max(12), w.top + ((w.bottom - w.top - self.win_h) / 2).max(12))
            } else {
                (200, 120)
            };

            let title = wide_null("Antigravity Pet Studio");
            self.hwnd = CreateWindowExW(
                WS_EX_APPWINDOW, cls.as_ptr(), title.as_ptr(),
                WS_POPUP | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_SYSMENU | WS_CLIPCHILDREN,
                sx, sy, self.win_w, self.win_h, std::ptr::null_mut(), std::ptr::null_mut(), self.hinst, self as *mut Self as *mut _,
            );
            if !hicon_big.is_null() {
                SendMessageW(self.hwnd, WM_SETICON, ICON_BIG as usize, hicon_big as isize);
            }
            if !hicon_small.is_null() {
                SendMessageW(self.hwnd, WM_SETICON, ICON_SMALL as usize, hicon_small as isize);
            }
            let init_scale = window_dpi_scale(self.hwnd);
            if init_scale != self.dpi_scale {
                self.dpi_scale = init_scale;
                self.rebuild_fonts();
                let mut nw = init_scale.dp(DEFAULT_STUDIO_W);
                let mut nh = init_scale.dp(DEFAULT_STUDIO_H);
                if has_mon {
                    let w = mi.rcWork;
                    nw = nw.min((w.right - w.left - 24).max(760));
                    nh = nh.min((w.bottom - w.top - 24).max(520));
                    sx = w.left + ((w.right - w.left - nw) / 2).max(12);
                    sy = w.top + ((w.bottom - w.top - nh) / 2).max(12);
                }
                self.win_w = nw;
                self.win_h = nh;
                SetWindowPos(self.hwnd, std::ptr::null_mut(), sx, sy, self.win_w, self.win_h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            self.restore_rc = RECT { left: sx, top: sy, right: sx + self.win_w, bottom: sy + self.win_h };
            self.backdrop = apply_studio_backdrop(self.hwnd);

            let layouts = self.layouts();
            let cat_l = layouts.catalog;
            let ast_l = layouts.assistant;
            let ws_l = layouts.workspaces;
            self.edit_search = self.spawn_edit(cat_l.search_edit, 0);
            self.edit_gemini = self.spawn_edit(ast_l.gemini_edit, 1);
            self.edit_note = self.spawn_edit(ast_l.note_edit, 2);
            self.edit_ws_name = self.spawn_edit(ws_l.name_edit, 3);
            self.edit_user_title = self.spawn_edit(RectI::new(0, 0, 10, 10), 4);
            self.sync_user_title_edit();
            self.sync_child_edits();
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
            "settings" => StudioTab::Settings,
            _ => StudioTab::Catalog,
        };
        self.sync_child_edits();
        self.invalidate();
    }

    pub fn dump_tab_png(
        &mut self,
        tab_name: &str,
        settings: &PetSettings,
        metrics: &SnapshotMetrics,
        online: bool,
        visible: bool,
        out_path: &std::path::Path,
    ) -> Result<(), String> {
        self.ensure_window();
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.antigravity_open = online;
        self.pet_visible = visible;
        self.rebuild_filtered_groups();
        self.inspect_current_pet();
        self.set_tab_by_name(tab_name);
        self.ensure_surface_buffers();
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

    pub fn open(&mut self, settings: &PetSettings, metrics: &SnapshotMetrics, online: bool, visible: bool) {
        self.ensure_window();
        self.settings = settings.clone();
        self.metrics = metrics.clone();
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
            SetTimer(self.hwnd, TIMER_PREVIEW, 30, None);
        }
    }

    pub fn sync_live(&mut self, settings: &PetSettings, metrics: &SnapshotMetrics, online: bool, visible: bool) {
        let fp = Self::compute_live_fingerprint(settings, metrics, online, visible);
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.antigravity_open = online;
        self.pet_visible = visible;
        self.sync_user_title_edit();
        if self.visible && fp != self.last_live_fp {
            self.last_live_fp = fp;
            if self.cat_filter == CatFilter::Favorites {
                self.rebuild_filtered_groups();
            }
            self.invalidate();
        }
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool { self.visible }

    pub(super) fn set_banner(&mut self, msg: impl Into<String>, ok: bool) {
        self.banner_msg = Some((msg.into(), ok, Instant::now() + std::time::Duration::from_secs(4)));
        self.invalidate();
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = &*(lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return 1;
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self;
        if ptr.is_null() { return DefWindowProcW(hwnd, msg, wparam, lparam); }
        let this = &mut *ptr;

        match msg {
            WM_NCCALCSIZE => {
                if wparam != 0 {
                    if IsZoomed(hwnd) != 0 {
                        let p = &mut *(lparam as *mut NCCALCSIZE_PARAMS);
                        let pad = GetSystemMetrics(SM_CXPADDEDBORDER);
                        let fx = GetSystemMetrics(SM_CXSIZEFRAME) + pad;
                        let fy = GetSystemMetrics(SM_CYSIZEFRAME) + pad;
                        p.rgrc[0].left += fx;
                        p.rgrc[0].top += fy;
                        p.rgrc[0].right -= fx;
                        p.rgrc[0].bottom -= fy;
                    }
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SETTINGCHANGE => {
                this.backdrop = apply_studio_backdrop(hwnd);
                this.anim.refresh_reduced_motion();
                if !this.anim.is_active() { this.stop_anim_timer(); }
                this.invalidate();
                0
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                if !this.visible {
                    let mut ps: PAINTSTRUCT = std::mem::zeroed();
                    BeginPaint(hwnd, &mut ps);
                    EndPaint(hwnd, &ps);
                    return 0;
                }
                this.ensure_surface_buffers();
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let only_preview = this.has_full_frame
                    && !this.full_dirty
                    && this.preview_dirty
                    && this.tab == StudioTab::Catalog;
                if only_preview {
                    let box_r = this.render_preview_only();
                    this.preview_dirty = false;
                    let prc = ps.rcPaint;
                    let inside_box = prc.left >= box_r.x
                        && prc.top >= box_r.y
                        && prc.right <= box_r.x + box_r.w
                        && prc.bottom <= box_r.y + box_r.h;
                    if inside_box {
                        BitBlt(hdc, box_r.x, box_r.y, box_r.w, box_r.h, this.surf.hdc, box_r.x, box_r.y, SRCCOPY);
                    } else {
                        BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                    }
                } else if !this.full_dirty && !this.preview_dirty && this.has_full_frame {
                    BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                } else {
                    this.render_canvas();
                    this.full_dirty = false;
                    this.preview_dirty = false;
                    this.has_full_frame = true;
                    BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_SIZE => {
                if wparam == SIZE_MINIMIZED as usize {
                    this.stop_anim_timer();
                    this.anim.snap_all();
                    return 0;
                }
                let (nw, nh) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
                if nw > 0 && nh > 0 { this.resize_buffers(nw, nh); }
                0
            }
            WM_DPICHANGED => {
                let new_scale = window_dpi_scale(hwnd);
                if new_scale != this.dpi_scale {
                    this.dpi_scale = new_scale;
                    this.rebuild_fonts();
                    this.tmask.clear_cache();
                    this.anim.snap_all();
                    let sug = &*(lparam as *const RECT);
                    let nw = (sug.right - sug.left).max(640);
                    let nh = (sug.bottom - sug.top).max(480);
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        sug.left,
                        sug.top,
                        nw,
                        nh,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    this.resize_buffers(nw, nh);
                    this.invalidate();
                }
                0
            }
            WM_LBUTTONDBLCLK => { this.handle_double_click((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32); 0 }
            WM_KEYDOWN => if this.handle_shortcut_key(wparam) { 0 } else { DefWindowProcW(hwnd, msg, wparam, lparam) },
            WM_CTLCOLOREDIT => {
                SetTextColor(wparam as HDC, crate::ui::theme::EDIT_FG_COLORREF);
                SetBkColor(wparam as HDC, crate::ui::theme::EDIT_BG_COLORREF);
                this.edit_brush as LRESULT
            }
            WM_TIMER => { if wparam == TIMER_STUDIO_ANIM { this.handle_anim_timer(); } else { this.handle_preview_timer(wparam); } 0 }
            WM_MOUSEMOVE => { this.handle_mouse_move(hwnd, lparam); 0 }
            WM_LBUTTONDOWN => { this.handle_click((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32); 0 }
            WM_LBUTTONUP => {
                if this.dragging || this.scroll_drag.is_some() {
                    this.dragging = false;
                    this.scroll_drag = None;
                    ReleaseCapture();
                    this.invalidate();
                }
                0
            }
            WM_MOUSEWHEEL => { this.handle_mouse_wheel(hwnd, wparam); 0 }
            WM_RBUTTONUP => { this.handle_right_click((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32); 0 }
            WM_APP_SEARCH_CHG => { if wparam == 1 { this.sync_child_edits(); this.invalidate(); } else { this.handle_search_changed(); } 0 }
            WM_APP_EDIT_ENTER => { this.handle_edit_enter(wparam); 0 }
            WM_APP_EDIT_ESC => { let _ = this.handle_shortcut_key(0x1B); 0 }
            WM_APP_EDIT_FOCUS => {
                let kind = lparam as u8;
                if wparam != 0 { this.focused_edit = Some(kind); } else if this.focused_edit == Some(kind) { this.focused_edit = None; }
                this.sync_child_edits(); this.invalidate(); 0
            }
            WM_APP_THUMB_READY => { this.thumb_cache.retain(|_, v| v.is_some()); this.invalidate(); 0 }
            WM_APP_MODELS_READY => { this.handle_models_ready(); 0 }
            WM_CLOSE => { this.dispatch_cmd(HitCmd::Close); 0 }
            WM_DESTROY => { KillTimer(hwnd, TIMER_PREVIEW); this.anim.reset_on_close(hwnd); this.tmask.clear_cache(); this.hwnd = std::ptr::null_mut(); this.visible = false; 0 }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}


#[derive(Debug, Clone)]
pub(in crate::ui::studio) struct HitZone {
    pub rect: RectI,
    pub cmd: HitCmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum ScrollTarget {
    CatalogGrid,
    CatalogSkins,
    Assistant,
    BridgeRelay,
    McpLogs,
    WorkspaceList,
    WorkspaceRight,
    Quota,
    Settings,
    SquadChem,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct ScrollbarHit {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb: RectI,
    pub max_scroll: i32,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::ui::studio) struct ScrollDrag {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb_h: i32,
    pub grab_off_y: i32,
    pub max_scroll: i32,
}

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
