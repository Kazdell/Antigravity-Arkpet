mod layout;
mod tab_assistant;
mod tab_catalog;
mod tab_companions;
mod tab_panels;
mod tab_quota;
mod tab_settings;
mod tab_workspaces;
mod widgets;

use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{Map, Value};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect,
    MonitorFromPoint, MonitorFromWindow, SetBkColor, SetTextColor, HBRUSH, HDC, HFONT,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows_sys::Win32::UI::Controls::WC_EDITW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic, KillTimer,
    LoadCursorW, LoadIconW, LoadImageW, PostMessageW, RegisterClassW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, GWLP_USERDATA, GWLP_WNDPROC, ICON_BIG,
    ICON_SMALL, IDC_ARROW, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_APP, WM_CHAR,
    WM_CLOSE, WM_CTLCOLOREDIT, WM_DESTROY, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_SETICON,
    WM_SIZE, WM_TIMER, WNDCLASSW, WNDPROC, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};

use crate::core::assistant::{now_epoch_f64, AssistantStore};
use crate::core::i18n::I18nStore;
use crate::core::settings::{is_windows_startup_pointing_here, PetSettings, SnapshotMetrics};
use crate::core::spine_import::import_custom_spine_folder;
use crate::engine::catalog::{load_catalog, CatalogGroup, PublicCatalog};
use crate::engine::poses::CustomPoseStore;
use crate::engine::PetPlayer;
use crate::bridges::mcp_server::McpServerHandle;
use crate::bridges::pet_chat::{
    clear_gemini_api_key, load_pet_chat_config, refresh_available_models, resolve_gemini_api_key,
    save_pet_chat_config, set_gemini_api_key, PetChatProvider,
};
use crate::platform::gfx::{make_font, wide_null, DibSurface, GdiTextMask, RectI};
use crate::platform::sys::{
    handoff_prompt_to_gemini, open_external_url, open_folder_in_explorer,
    open_or_focus_gemini_app, pick_folder_dialog, read_clipboard_text, write_clipboard_text,
};

const DEFAULT_STUDIO_W: i32 = 1032;
const DEFAULT_STUDIO_H: i32 = 668;
const SIDEBAR_W: i32 = 212;
const HEADER_H: i32 = 46;
const TIMER_PREVIEW: usize = 91;

const WM_APP_SEARCH_CHG: u32 = WM_APP + 61;
const WM_APP_EDIT_ENTER: u32 = WM_APP + 62;
const WM_APP_EDIT_ESC: u32 = WM_APP + 63;
pub(super) const WM_APP_THUMB_READY: u32 = WM_APP + 64;
pub(super) const WM_APP_MODELS_READY: u32 = WM_APP + 65;

type ModelsCheckRx = Receiver<Result<(PetChatProvider, Vec<String>), String>>;

#[derive(Debug, Clone)]
pub enum StudioAction {
    SelectPet(String, String), ToggleFavorite(String), AddCompanion(Option<String>),
    RemoveCompanion(String), ClearCompanions, GatherCompanions, ShuffleSwarmModels,
    ToggleVisible, OpenQuickChat,
    ApplySettingsPatch(Map<String, Value>), SetSize(i32), SetLanguage(String),
    SetWindowsStartup(bool), CatalogReloaded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StudioTab { Catalog, Assistant, Workspaces, Companions, Quota, Settings }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CatFilter { Arknights, Bosses, Favorites, Ready }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CatalogViewMode { Cards, Gallery, Showcase }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CatalogArtMode { Model, Portrait }

#[derive(Debug, Clone)]
pub(super) enum HitCmd {
    Close, Minimize, ToggleMaximize, Tab(StudioTab), ToggleVisible, QuickChat, Lang(String), FocusEdit(u8),
    CatFilter(CatFilter), Rarity(i32), CatViewMode(CatalogViewMode), CatArtMode(CatalogArtMode),
    TogglePreviewFlip, TogglePreviewZoom, SelectGroup(usize), ToggleFav(String),
    SelectVariant(String), PreviewClip(&'static str), ApplyAsMain(String, String),
    AddAsCompanion(String), ImportSpine, GeminiHandoff, OpenGemini, AddNote, AddReminder,
    PinNote(String), DelNote(String), DoneRem(String), DelRem(String),
    CopyBridgeTask(String), CloseBridgeTask(String), ToggleMcp,
    CopyMcpToken, CopyMcpUrl, CopyMcpConfig, RotateMcpToken, RevokeMcpOauth,
    SelectTunnelProvider(&'static str), ToggleTunnel, OpenExternalUrl(String),
    CreateWorkspace, SelectWorkspace(String), ActivateWorkspace(String), DisableWorkspace,
    DeleteWorkspace(String), AddWorkspaceRoot(String), RemoveWorkspaceRoot(String, String),
    OpenWorkspaceFolder(String), ToggleWorkspaceWrite(String, bool), ToggleWorkspaceShell(String, bool),
    RemoveSavedAllowRule(String, String), ClearSavedAllowRules(String), ToggleUrlKey, CopyGeminiMcpUrl,
    RotateUrlToken, CopyWorkspaceStarterPrompt,
    AddRandCompanion, ClearCompanions, GatherCompanions, ShuffleSwarmModels, SetSwarmMax(i32),
    RemoveCompanion(String), ToggleSwarmCompanions, ToggleSetting(&'static str),
    SetHudStyle(&'static str), SetSize(i32), SetApprovalMode(&'static str), ToggleStartup,
    SetPetChatProvider(PetChatProvider), CyclePetChatModel, CheckPetChatModels, PastePetChatKey,
    ClearPetChatKey, TogglePetChatNotes,
}

#[derive(Debug, Clone)]
pub(super) struct HitZone {
    pub rect: RectI,
    pub cmd: HitCmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScrollTarget {
    CatalogGrid,
    CatalogSkins,
    Assistant,
    WorkspaceList,
    WorkspaceRight,
    Quota,
    Settings,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollbarHit {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb: RectI,
    pub max_scroll: i32,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollDrag {
    pub target: ScrollTarget,
    pub track: RectI,
    pub thumb_h: i32,
    pub grab_off_y: i32,
    pub max_scroll: i32,
}

struct EditHookState {
    orig_proc: WNDPROC,
    parent: HWND,
    kind: u8,
}

unsafe fn call_orig_wnd_proc(orig: WNDPROC, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if orig.is_some() { CallWindowProcW(orig, hwnd, msg, wparam, lparam) } else { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn handle_edit_destroy(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, ptr: *mut EditHookState, orig: WNDPROC) -> LRESULT {
    if let Some(prev) = orig {
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, prev as usize as isize);
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    drop(Box::from_raw(ptr));
    if orig.is_some() { CallWindowProcW(orig, hwnd, msg, wparam, lparam) } else { 0 }
}

unsafe fn handle_edit_key(st: &EditHookState, msg: u32, wparam: WPARAM) -> Option<LRESULT> {
    let is_enter_or_esc = wparam == 0x0D || wparam == 0x1B;
    if msg == WM_KEYDOWN && is_enter_or_esc {
        let (app_msg, wp) = if wparam == 0x0D { (WM_APP_EDIT_ENTER, st.kind as WPARAM) } else { (WM_APP_EDIT_ESC, 0) };
        PostMessageW(st.parent, app_msg, wp, 0);
        return Some(0);
    }
    if msg == WM_CHAR && is_enter_or_esc {
        return Some(0);
    }
    if msg == WM_KEYUP && st.kind == 0 {
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
    }
    None
}

unsafe extern "system" fn edit_sub_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut EditHookState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &*ptr;
    let orig = st.orig_proc;
    if msg == WM_DESTROY {
        return handle_edit_destroy(hwnd, msg, wparam, lparam, ptr, orig);
    }
    if let Some(handled) = handle_edit_key(st, msg, wparam) {
        return handled;
    }
    let res = call_orig_wnd_proc(orig, hwnd, msg, wparam, lparam);
    if st.kind == 0 && msg == WM_CHAR {
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 0, 0);
    } else if msg == WM_KILLFOCUS {
        PostMessageW(st.parent, WM_APP_SEARCH_CHG, 1, 0);
    }
    res
}

pub struct StudioWindow {
    hwnd: HWND,
    hinst: HINSTANCE,
    rig_data: PathBuf,
    app_root: PathBuf,
    cache_root: PathBuf,
    poses_path: PathBuf,
    pub(super) assistant: Arc<AssistantStore>,
    pub(super) mcp: Arc<McpServerHandle>,
    action_tx: Sender<StudioAction>,

    edit_search: HWND,
    edit_gemini: HWND,
    edit_note: HWND,
    edit_ws_name: HWND,
    edit_brush: HBRUSH,

    pub(super) tab: StudioTab,
    pub(super) cat_filter: CatFilter,
    pub(super) rarity_filter: i32,
    pub(super) cat_view_mode: CatalogViewMode,
    pub(super) cat_art_mode: CatalogArtMode,
    pub(super) search_query: String,
    pub(super) catalog: Option<PublicCatalog>,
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
    poses: CustomPoseStore,

    pub(super) thumb_cache: HashMap<String, Option<Arc<[u8]>>>,
    pub(super) pending_chibi: HashSet<String>,
    pub(super) chibi_tx: Option<Sender<(String, String)>>,
    pub(super) grid_scroll: i32,
    pub(super) grid_max_scroll: i32,
    pub(super) skin_scroll: i32,
    pub(super) skin_max_scroll: i32,
    pub(super) assist_scroll: i32,
    pub(super) assist_max_scroll: i32,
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
    assist_tick: u32,
    last_assist_fp: u64,

    pub(super) settings: PetSettings,
    pub(super) metrics: SnapshotMetrics,
    pub(super) antigravity_open: bool,
    pub(super) pet_visible: bool,
    pub(super) banner_msg: Option<(String, bool, Instant)>,

    pub(super) win_w: i32,
    pub(super) win_h: i32,
    pub(super) maximized: bool,
    restore_rc: RECT,
    dragging: bool,
    drag_off: POINT,
    pub(super) scroll_drag: Option<ScrollDrag>,
    pub(super) scrollbar_tracks: Vec<ScrollbarHit>,
    layout_cache: layout::StudioLayoutCache,
    pub(super) hover_pt: (i32, i32),
    last_hover_sig: Option<(i32, i32, i32, i32)>,
    last_live_fp: u64,
    full_dirty: bool,
    preview_dirty: bool,
    pub(super) zones: Vec<HitZone>,
    pub(super) canvas: Vec<u8>,
    pub(super) surf: DibSurface,
    pub(super) tmask: GdiTextMask,

    pub(super) font_h1: HFONT,
    pub(super) font_h2: HFONT,
    pub(super) font_body: HFONT,
    pub(super) font_small: HFONT,
    pub(super) font_badge: HFONT,
    visible: bool,
}

impl Drop for StudioWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() { SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0); DestroyWindow(self.hwnd); }
            for f in [self.font_h1, self.font_h2, self.font_body, self.font_small, self.font_badge] {
                if !f.is_null() { DeleteObject(f as _); }
            }
            if !self.edit_brush.is_null() { DeleteObject(self.edit_brush as _); }
        }
    }
}

impl StudioWindow {
    pub fn new(
        hinst: HINSTANCE,
        rig_data: PathBuf,
        app_root: PathBuf,
        assistant: Arc<AssistantStore>,
        mcp: Arc<McpServerHandle>,
        action_tx: Sender<StudioAction>,
    ) -> Box<Self> {
        let cache_root = rig_data.join("ark-models").join("cache");
        let poses_path = rig_data.join("spine").join("custom_poses.json");
        let edit_brush = unsafe { CreateSolidBrush(crate::ui::theme::EDIT_BG_COLORREF) };

        let poses = CustomPoseStore::load(&poses_path);

        Box::new(Self {
            hwnd: std::ptr::null_mut(), hinst, rig_data, app_root, cache_root, poses_path, assistant, mcp, action_tx,
            edit_search: std::ptr::null_mut(), edit_gemini: std::ptr::null_mut(), edit_note: std::ptr::null_mut(), edit_ws_name: std::ptr::null_mut(), edit_brush,
            tab: StudioTab::Catalog, cat_filter: CatFilter::Arknights, rarity_filter: 0,
            cat_view_mode: CatalogViewMode::Gallery, cat_art_mode: CatalogArtMode::Portrait, search_query: String::new(),
            catalog: None, filtered_groups: Vec::new(), selected_group_idx: 0, selected_variant_id: String::new(),
            preview_clip: "idle", preview_flip: false, preview_zoom: false, preview_key: String::new(),
            preview_player: None, preview_rgba: Vec::new(), preview_zoom_buf: Vec::new(), last_preview_t: Instant::now(), poses,
            thumb_cache: HashMap::new(), pending_chibi: HashSet::new(), chibi_tx: None, grid_scroll: 0, grid_max_scroll: 0, skin_scroll: 0, skin_max_scroll: 0, assist_scroll: 0, assist_max_scroll: 0, ws_scroll: 0, ws_max_scroll: 0, ws_list_scroll: 0, ws_list_max_scroll: 0, selected_ws_id: String::new(), checking_pet_chat_models: false, pet_chat_models_rx: None, quota_scroll: 0, quota_max_scroll: 0, set_scroll: 0, set_max_scroll: 0, assist_tick: 0, last_assist_fp: 0,
            settings: PetSettings::default(), metrics: SnapshotMetrics::default(), antigravity_open: false, pet_visible: true, banner_msg: None,
            win_w: DEFAULT_STUDIO_W, win_h: DEFAULT_STUDIO_H, maximized: false,
            restore_rc: RECT { left: 160, top: 100, right: 160 + DEFAULT_STUDIO_W, bottom: 100 + DEFAULT_STUDIO_H },
            dragging: false, drag_off: POINT { x: 0, y: 0 }, scroll_drag: None, scrollbar_tracks: Vec::new(), layout_cache: layout::StudioLayoutCache::default(), hover_pt: (-1, -1), last_hover_sig: None, last_live_fp: 0, full_dirty: true, preview_dirty: false, zones: Vec::new(),
            canvas: vec![0u8; (DEFAULT_STUDIO_W * DEFAULT_STUDIO_H * 4) as usize],
            surf: DibSurface::new(DEFAULT_STUDIO_W, DEFAULT_STUDIO_H), tmask: GdiTextMask::new(720, 38),
            font_h1: make_font(16, true), font_h2: make_font(13, true), font_body: make_font(13, false),
            font_small: make_font(11, false), font_badge: make_font(10, true), visible: false,
        })
    }

    fn invalidate(&mut self) {
        self.full_dirty = true;
        if !self.hwnd.is_null() { unsafe { InvalidateRect(self.hwnd, std::ptr::null(), 0) }; }
    }

    pub(super) fn tr(&self, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        crate::core::i18n::tr(&self.settings.language, vi, en, zh)
    }

    fn lang_code(&self) -> &'static str {
        crate::core::i18n::I18nStore::normalize_lang(&self.settings.language)
    }

    pub(super) fn layouts(&mut self) -> layout::StudioLayoutCache {
        let showcase = self.cat_view_mode == CatalogViewMode::Showcase;
        self.layout_cache.resolve(self.win_w, self.win_h, showcase)
    }

    fn invalidate_preview_only(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let l = self.layouts().catalog;
        let insp = l.inspector;
        let preview_box_h = ((insp.w - 24).min((insp.h as f32 * 0.43) as i32)).clamp(168, 400);
        let rc = RECT {
            left: insp.x + 12,
            top: insp.y + 12,
            right: insp.x + insp.w - 12,
            bottom: insp.y + 12 + preview_box_h,
        };
        self.preview_dirty = true;
        unsafe { InvalidateRect(self.hwnd, &rc, 0) };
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
            let (sx, sy) = if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                let w = mi.rcWork;
                (w.left + ((w.right - w.left - self.win_w) / 2).max(16), w.top + ((w.bottom - w.top - self.win_h) / 2).max(16))
            } else {
                (200, 120)
            };

            let title = wide_null("Antigravity Pet Studio");
            self.hwnd = CreateWindowExW(
                WS_EX_APPWINDOW, cls.as_ptr(), title.as_ptr(), WS_POPUP | WS_CLIPCHILDREN | WS_MINIMIZEBOX | WS_SYSMENU,
                sx, sy, self.win_w, self.win_h, std::ptr::null_mut(), std::ptr::null_mut(), self.hinst, self as *mut Self as *mut _,
            );
            if !hicon_big.is_null() {
                SendMessageW(self.hwnd, WM_SETICON, ICON_BIG as usize, hicon_big as isize);
            }
            if !hicon_small.is_null() {
                SendMessageW(self.hwnd, WM_SETICON, ICON_SMALL as usize, hicon_small as isize);
            }
            self.restore_rc = RECT { left: sx, top: sy, right: sx + self.win_w, bottom: sy + self.win_h };
            let dark_mode: u32 = 1;
            let _ = DwmSetWindowAttribute(self.hwnd, 20, &dark_mode as *const u32 as *const _, std::mem::size_of::<u32>() as u32);
            let round_pref: u32 = 2;
            let _ = DwmSetWindowAttribute(self.hwnd, 33, &round_pref as *const u32 as *const _, std::mem::size_of::<u32>() as u32);

            let layouts = self.layouts();
            let cat_l = layouts.catalog;
            let ast_l = layouts.assistant;
            let ws_l = layouts.workspaces;
            self.edit_search = self.spawn_edit(cat_l.search_edit, 0);
            self.edit_gemini = self.spawn_edit(ast_l.gemini_edit, 1);
            self.edit_note = self.spawn_edit(ast_l.note_edit, 2);
            self.edit_ws_name = self.spawn_edit(ws_l.name_edit, 3);
            self.sync_child_edits();
        }
    }

    unsafe fn spawn_edit(&self, r: RectI, kind: u8) -> HWND {
        let empty = wide_null("");
        let eh = CreateWindowExW(
            0, WC_EDITW, empty.as_ptr(), WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL as u32),
            r.x, r.y, r.w, r.h, self.hwnd, std::ptr::null_mut(), self.hinst, std::ptr::null(),
        );
        SendMessageW(eh, 0x0030, self.font_body as WPARAM, 1);
        let orig = GetWindowLongPtrW(eh, GWLP_WNDPROC);
        let orig_proc: WNDPROC = if orig != 0 { Some(std::mem::transmute::<isize, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>(orig)) } else { None };
        SetWindowLongPtrW(eh, GWLP_USERDATA, Box::into_raw(Box::new(EditHookState { orig_proc, parent: self.hwnd, kind })) as isize);
        SetWindowLongPtrW(eh, GWLP_WNDPROC, edit_sub_proc as *const () as usize as isize);
        eh
    }

    pub(super) fn sync_child_edits(&mut self) {
        if self.hwnd.is_null() { return; }
        let layouts = self.layouts();
        let cat_l = layouts.catalog;
        let ast_l = layouts.assistant;
        let ws_l = layouts.workspaces;
        unsafe {
            let focused = GetFocus();
            for (eh, r, on_tab) in [
                (self.edit_search, cat_l.search_edit, self.tab == StudioTab::Catalog),
                (self.edit_gemini, ast_l.gemini_edit, self.tab == StudioTab::Assistant),
                (self.edit_note, ast_l.note_edit, self.tab == StudioTab::Assistant),
                (self.edit_ws_name, ws_l.name_edit, self.tab == StudioTab::Workspaces),
            ] {
                if !eh.is_null() {
                    SetWindowPos(eh, std::ptr::null_mut(), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_NOZORDER);
                    let show = on_tab && (focused == eh || GetWindowTextLengthW(eh) > 0);
                    ShowWindow(eh, if show { SW_SHOW } else { SW_HIDE });
                }
            }
        }
    }

    pub(super) fn edit_has_text(&self, kind: u8) -> bool {
        let eh = match kind {
            1 => self.edit_gemini,
            2 => self.edit_note,
            3 => self.edit_ws_name,
            _ => self.edit_search,
        };
        !eh.is_null() && unsafe { GetFocus() == eh || GetWindowTextLengthW(eh) > 0 }
    }

    fn toggle_maximize(&mut self) {
        if self.hwnd.is_null() { return; }
        unsafe {
            if !self.maximized {
                GetWindowRect(self.hwnd, &mut self.restore_rc);
                let hmon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                    let w = mi.rcWork;
                    let nw = (w.right - w.left).max(860);
                    let nh = (w.bottom - w.top).max(580);
                    self.maximized = true;
                    SetWindowPos(self.hwnd, std::ptr::null_mut(), w.left, w.top, nw, nh, SWP_NOACTIVATE | SWP_NOZORDER);
                }
            } else {
                self.maximized = false;
                let r = self.restore_rc;
                let rw = (r.right - r.left).max(860);
                let rh = (r.bottom - r.top).max(580);
                SetWindowPos(self.hwnd, std::ptr::null_mut(), r.left, r.top, rw, rh, SWP_NOACTIVATE | SWP_NOZORDER);
            }
        }
    }

    fn resize_buffers(&mut self, w: i32, h: i32) {
        let nw = w.max(640);
        let nh = h.max(480);
        if nw == self.win_w && nh == self.win_h { return; }
        self.win_w = nw;
        self.win_h = nh;
        self.surf = DibSurface::new(nw, nh);
        self.canvas.resize((nw as usize) * (nh as usize) * 4, 0);
        self.sync_child_edits();
        self.invalidate();
    }

    pub fn set_tab_by_name(&mut self, name: &str) {
        self.tab = match name.trim().to_ascii_lowercase().as_str() {
            "assistant" | "mcp" => StudioTab::Assistant,
            "workspaces" | "workspace" | "projects" => StudioTab::Workspaces,
            "companions" | "swarm" => StudioTab::Companions,
            "quota" | "stats" => StudioTab::Quota,
            "settings" => StudioTab::Settings,
            _ => StudioTab::Catalog,
        };
        self.sync_child_edits();
        self.invalidate();
    }

    fn read_edit(&self, eh: HWND) -> String {
        if eh.is_null() { return String::new(); }
        unsafe {
            let n = GetWindowTextLengthW(eh);
            if n <= 0 { return String::new(); }
            let mut buf = vec![0u16; (n as usize) + 2];
            let got = GetWindowTextW(eh, buf.as_mut_ptr(), buf.len() as i32);
            if got <= 0 { String::new() } else { String::from_utf16_lossy(&buf[..got as usize]).trim().to_string() }
        }
    }

    fn clear_edit(&self, eh: HWND) {
        if !eh.is_null() { unsafe { SetWindowTextW(eh, wide_null("").as_ptr()) }; }
    }

    pub fn open(&mut self, settings: &PetSettings, metrics: &SnapshotMetrics, online: bool, visible: bool) {
        self.ensure_window();
        let lang_changed = self.catalog.as_ref().is_none_or(|c| c.lang != I18nStore::normalize_lang(&settings.language));
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.antigravity_open = online;
        self.pet_visible = visible;
        self.poses = CustomPoseStore::load(&self.poses_path);
        if lang_changed { self.reload_catalog(); } else { self.rebuild_filtered_groups(); }
        self.inspect_current_pet();
        self.sync_child_edits();
        self.visible = true;
        unsafe {
            if IsIconic(self.hwnd) != 0 {
                ShowWindow(self.hwnd, SW_RESTORE);
            } else {
                ShowWindow(self.hwnd, SW_SHOW);
            }
            SetForegroundWindow(self.hwnd);
            SetTimer(self.hwnd, TIMER_PREVIEW, 30, None);
        }
        self.invalidate();
    }

    fn compute_live_fingerprint(
        settings: &PetSettings,
        metrics: &SnapshotMetrics,
        online: bool,
        visible: bool,
    ) -> u64 {
        let mut h = DefaultHasher::new();
        online.hash(&mut h);
        visible.hash(&mut h);
        settings.pet_id.hash(&mut h);
        settings.language.hash(&mut h);
        settings.desktop_size.hash(&mut h);
        settings.desktop_hud_style.hash(&mut h);
        settings.pet_approval_mode.hash(&mut h);
        settings.favorite_pets.len().hash(&mut h);
        settings.companion_pets.hash(&mut h);
        settings.swarm_companions.hash(&mut h);
        settings.swarm_max_companions.hash(&mut h);
        settings.pet_count.hash(&mut h);
        [
            settings.show_desktop_quota_ring,
            settings.show_desktop_ctx_ring,
            settings.show_desktop_cache_ring,
            settings.hide_metrics_offline,
            settings.show_bubble,
            settings.show_shadow,
            settings.free_roam,
            settings.window_physics,
            settings.multi_monitor,
            settings.snap_to_taskbar,
            settings.always_on_top,
            settings.auto_hide_fullscreen,
            settings.ghost_mode,
            settings.static_idle,
            settings.wake_antigravity_on_chat,
            settings.sound_alert,
            settings.swarm_stand_still_when_working,
            settings.swarm_lock_interact_when_working,
            settings.swarm_show_badges,
            settings.swarm_sync_main_phase,
        ]
            .hash(&mut h);
        metrics.quota_pct.map(f32::to_bits).hash(&mut h);
        metrics.ctx_pct.map(f32::to_bits).hash(&mut h);
        metrics.cache_pct.map(f32::to_bits).hash(&mut h);
        metrics.cache_warmth_left_sec.hash(&mut h);
        metrics.context_used.hash(&mut h);
        metrics.context_limit.hash(&mut h);
        metrics.context_step_count.hash(&mut h);
        metrics.speed_tps.to_bits().hash(&mut h);
        metrics.usage_session.turns.hash(&mut h);
        metrics.usage_today.turns.hash(&mut h);
        metrics.active_swarms.hash(&mut h);
        metrics.recent_conversations.len().hash(&mut h);
        metrics.active_conv_title.hash(&mut h);
        h.finish()
    }

    pub fn sync_live(&mut self, settings: &PetSettings, metrics: &SnapshotMetrics, online: bool, visible: bool) {
        let lang_changed = self.catalog.as_ref().is_some_and(|c| c.lang != I18nStore::normalize_lang(&settings.language));
        let fp = Self::compute_live_fingerprint(settings, metrics, online, visible);
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.antigravity_open = online;
        self.pet_visible = visible;
        if self.visible && (lang_changed || fp != self.last_live_fp) {
            self.last_live_fp = fp;
            if lang_changed {
                self.reload_catalog();
            } else if self.cat_filter == CatFilter::Favorites {
                self.rebuild_filtered_groups();
            }
            self.invalidate();
        }
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool { self.visible }

    fn reload_catalog(&mut self) {
        self.catalog = Some(load_catalog(&self.rig_data, &self.app_root, &self.settings.language));
        self.rebuild_filtered_groups();
    }

    fn inspect_current_pet(&mut self) {
        let cur_id = &self.settings.pet_id;
        if let Some(idx) = self.filtered_groups.iter().position(|g| g.variants.iter().any(|v| &v.id == cur_id)) {
            self.selected_group_idx = idx;
            self.selected_variant_id = cur_id.clone();
            self.ensure_preview_loaded();
        } else if let Some(first) = self.filtered_groups.first() {
            self.selected_group_idx = 0;
            self.selected_variant_id = first.variants.first().map(|v| v.id.clone()).unwrap_or_default();
            self.ensure_preview_loaded();
        }
    }

    fn rebuild_filtered_groups(&mut self) {
        let Some(cat) = &self.catalog else { self.filtered_groups.clear(); return; };
        let favs: HashSet<&str> = self.settings.favorite_pets.iter().map(|s| s.as_str()).collect();
        let q = self.search_query.trim().to_ascii_lowercase();
        let all_it = || cat.operator_groups.iter().chain(cat.boss_groups.iter());
        let source: Vec<&CatalogGroup> = match self.cat_filter {
            CatFilter::Arknights => cat.operator_groups.iter().collect(),
            CatFilter::Bosses => cat.boss_groups.iter().collect(),
            CatFilter::Favorites => all_it().filter(|g| g.variants.iter().any(|v| favs.contains(v.id.as_str()))).collect(),
            CatFilter::Ready => all_it().filter(|g| g.any_baked).collect(),
        };
        self.filtered_groups = filter_catalog_groups(&source, &q, self.rarity_filter);
        if self.selected_group_idx >= self.filtered_groups.len() { self.selected_group_idx = 0; }
        if let Some(g) = self.filtered_groups.get(self.selected_group_idx) {
            if !g.variants.iter().any(|v| v.id == self.selected_variant_id) {
                self.selected_variant_id = g.variants.first().map(|v| v.id.clone()).unwrap_or_default();
            }
        }
        self.grid_scroll = 0;
    }

    fn ensure_preview_loaded(&mut self) {
        let Some(cat) = &self.catalog else { return };
        let Some(v) = cat.by_id.get(&self.selected_variant_id).cloned() else {
            self.preview_player = None;
            self.preview_key.clear();
            return;
        };
        if self.preview_key == v.id && self.preview_player.is_some() {
            return;
        }
        self.preview_key = v.id.clone();
        let p = PetPlayer::load_by_id(&v.id, &self.cache_root, &self.poses);
        self.preview_player = (!matches!(p, PetPlayer::None)).then_some(p);
    }

    fn set_banner(&mut self, msg: impl Into<String>, ok: bool) {
        self.banner_msg = Some((msg.into(), ok, Instant::now() + std::time::Duration::from_secs(4)));
        self.invalidate();
    }

    fn apply_scroll_value(&mut self, target: ScrollTarget, val: i32) {
        match target {
            ScrollTarget::CatalogGrid => self.grid_scroll = val.clamp(0, self.grid_max_scroll.max(0)),
            ScrollTarget::CatalogSkins => self.skin_scroll = val.clamp(0, self.skin_max_scroll.max(0)),
            ScrollTarget::Assistant => self.assist_scroll = val.clamp(0, self.assist_max_scroll.max(0)),
            ScrollTarget::WorkspaceList => self.ws_list_scroll = val.clamp(0, self.ws_list_max_scroll.max(0)),
            ScrollTarget::WorkspaceRight => self.ws_scroll = val.clamp(0, self.ws_max_scroll.max(0)),
            ScrollTarget::Quota => self.quota_scroll = val.clamp(0, self.quota_max_scroll.max(0)),
            ScrollTarget::Settings => self.set_scroll = val.clamp(0, self.set_max_scroll.max(0)),
        }
    }

    fn handle_shortcut_key(&mut self, vk: usize) -> bool {
        let ctrl_down = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
        if vk == 0x1B {
            self.dispatch_cmd(HitCmd::Close);
            return true;
        }
        if !ctrl_down {
            return false;
        }
        match vk {
            0x46 => {
                // Ctrl+F: jump to Catalog & focus search bar
                self.tab = StudioTab::Catalog;
                self.sync_child_edits();
                if !self.edit_search.is_null() {
                    unsafe { ShowWindow(self.edit_search, SW_SHOW); SetFocus(self.edit_search); }
                }
                self.invalidate();
                true
            }
            0x31..=0x36 => {
                let target = match vk {
                    0x31 => StudioTab::Catalog,
                    0x32 => StudioTab::Assistant,
                    0x33 => StudioTab::Workspaces,
                    0x34 => StudioTab::Companions,
                    0x35 => StudioTab::Quota,
                    _ => StudioTab::Settings,
                };
                self.dispatch_cmd(HitCmd::Tab(target));
                true
            }
            _ => false,
        }
    }

    fn handle_double_click(&mut self, x: i32, y: i32) {
        if y <= HEADER_H && x > SIDEBAR_W && x < self.win_w - 116 {
            self.toggle_maximize();
            return;
        }
        if self.tab != StudioTab::Catalog {
            return;
        }
        let Some(idx) = self.zones.iter().find_map(|z| match z.cmd {
            HitCmd::SelectGroup(i) if z.rect.contains(x, y) => Some(i),
            _ => None,
        }) else {
            return;
        };
        if let Some(v0) = self.filtered_groups.get(idx).and_then(|g| g.variants.first()).cloned() {
            self.dispatch_cmd(HitCmd::SelectGroup(idx));
            self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
        }
    }

    fn handle_click(&mut self, x: i32, y: i32) {
        for sb in self.scrollbar_tracks.clone() {
            let hit_track = RectI::new(sb.track.x - 4, sb.track.y, sb.track.w + 8, sb.track.h);
            if sb.thumb.contains(x, y) {
                let grab_off_y = y - sb.thumb.y;
                self.scroll_drag = Some(ScrollDrag {
                    target: sb.target,
                    track: sb.track,
                    thumb_h: sb.thumb.h,
                    grab_off_y,
                    max_scroll: sb.max_scroll,
                });
                unsafe { SetCapture(self.hwnd); }
                self.invalidate();
                return;
            }
            if hit_track.contains(x, y) {
                let grab_off_y = sb.thumb.h / 2;
                let avail = (sb.track.h - sb.thumb.h).max(1) as f32;
                let ratio = ((y - grab_off_y - sb.track.y) as f32 / avail).clamp(0.0, 1.0);
                self.apply_scroll_value(sb.target, (ratio * sb.max_scroll as f32).round() as i32);
                self.scroll_drag = Some(ScrollDrag {
                    target: sb.target,
                    track: sb.track,
                    thumb_h: sb.thumb.h,
                    grab_off_y,
                    max_scroll: sb.max_scroll,
                });
                unsafe { SetCapture(self.hwnd); }
                self.invalidate();
                return;
            }
        }
        for z in self.zones.clone() {
            if z.rect.contains(x, y) { self.dispatch_cmd(z.cmd); return; }
        }
        if y <= HEADER_H && x > SIDEBAR_W && x < self.win_w - 116 && !self.maximized {
            let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
            unsafe { GetCursorPos(&mut cur); GetWindowRect(self.hwnd, &mut rc); SetCapture(self.hwnd); }
            self.dragging = true;
            self.drag_off = POINT { x: cur.x - rc.left, y: cur.y - rc.top };
        }
    }

    fn patch_setting(&self, key: &str, val: Value) {
        let mut m = Map::new();
        m.insert(key.to_string(), val);
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
    }

    fn toggle_setting(&mut self, k: &str) {
        let val = match k {
            "alwaysOnTop" => { self.settings.always_on_top = !self.settings.always_on_top; self.settings.always_on_top }
            "freeRoam" => { self.settings.free_roam = !self.settings.free_roam; self.settings.free_roam }
            "windowPhysics" => { self.settings.window_physics = !self.settings.window_physics; self.settings.window_physics }
            "multiMonitor" => { self.settings.multi_monitor = !self.settings.multi_monitor; self.settings.multi_monitor }
            "showShadow" => { self.settings.show_shadow = !self.settings.show_shadow; self.settings.show_shadow }
            "autoHideFullscreen" => { self.settings.auto_hide_fullscreen = !self.settings.auto_hide_fullscreen; self.settings.auto_hide_fullscreen }
            "ghostMode" => { self.settings.ghost_mode = !self.settings.ghost_mode; self.settings.ghost_mode }
            "snapToTaskbar" => { self.settings.snap_to_taskbar = !self.settings.snap_to_taskbar; self.settings.snap_to_taskbar }
            "hideMetricsOffline" => { self.settings.hide_metrics_offline = !self.settings.hide_metrics_offline; self.settings.hide_metrics_offline }
            "soundAlert" => { self.settings.sound_alert = !self.settings.sound_alert; self.settings.sound_alert }
            "wakeAntigravityOnChat" => { self.settings.wake_antigravity_on_chat = !self.settings.wake_antigravity_on_chat; self.settings.wake_antigravity_on_chat }
            "showBubble" => { self.settings.show_bubble = !self.settings.show_bubble; self.settings.show_bubble }
            "showDesktopQuotaRing" => { self.settings.show_desktop_quota_ring = !self.settings.show_desktop_quota_ring; self.settings.show_desktop_quota_ring }
            "showDesktopCtxRing" => { self.settings.show_desktop_ctx_ring = !self.settings.show_desktop_ctx_ring; self.settings.show_desktop_ctx_ring }
            "showDesktopCacheRing" => { self.settings.show_desktop_cache_ring = !self.settings.show_desktop_cache_ring; self.settings.show_desktop_cache_ring }
            "staticIdle" => { self.settings.static_idle = !self.settings.static_idle; self.settings.static_idle }
            "swarmStandStillWhenWorking" => { self.settings.swarm_stand_still_when_working = !self.settings.swarm_stand_still_when_working; self.settings.swarm_stand_still_when_working }
            "swarmLockInteractWhenWorking" => { self.settings.swarm_lock_interact_when_working = !self.settings.swarm_lock_interact_when_working; self.settings.swarm_lock_interact_when_working }
            "swarmShowBadges" => { self.settings.swarm_show_badges = !self.settings.swarm_show_badges; self.settings.swarm_show_badges }
            "swarmSyncMainPhase" => { self.settings.swarm_sync_main_phase = !self.settings.swarm_sync_main_phase; self.settings.swarm_sync_main_phase }
            _ => return,
        };
        self.patch_setting(k, Value::from(val));
    }

    fn focus_edit_kind(&mut self, k: u8) {
        let eh = match k {
            1 => self.edit_gemini,
            2 => self.edit_note,
            3 => self.edit_ws_name,
            _ => self.edit_search,
        };
        if !eh.is_null() {
            unsafe { ShowWindow(eh, SW_SHOW); SetFocus(eh); }
            self.invalidate();
        }
    }

    fn dispatch_workspace_cmd(&mut self, cmd: HitCmd) {
        match cmd {
            HitCmd::CreateWorkspace => self.handle_create_workspace(),
            HitCmd::SelectWorkspace(id) => {
                self.selected_ws_id = id.clone();
                if !self.assistant.active_workspace_id().is_empty() {
                    let _ = self.assistant.set_active_workspace(&id);
                }
                self.ws_scroll = 0;
                self.invalidate();
            }
            HitCmd::ActivateWorkspace(id) => {
                if self.assistant.set_active_workspace(&id) {
                    self.selected_ws_id = id;
                    self.ws_scroll = 0;
                    self.set_banner(self.tr("Đã kích hoạt Project Workspace cho MCP!", "Activated Project Workspace for MCP!", "已启用 MCP 项目工作区！"), true);
                }
            }
            HitCmd::DisableWorkspace => {
                if self.selected_ws_id.is_empty() {
                    self.selected_ws_id = self.assistant.active_workspace_id();
                }
                if self.assistant.disable_active_workspace() {
                    self.set_banner(self.tr("Đã tắt MCP Workspace (chưa project nào active).", "Disabled MCP Workspace (no active project).", "已停用 MCP 工作区（当前无启用项目）。"), true);
                }
            }
            HitCmd::DeleteWorkspace(id) => {
                if self.assistant.delete_workspace(&id) {
                    if self.selected_ws_id == id {
                        self.selected_ws_id = self.assistant.active_workspace_id();
                    }
                    self.ws_scroll = 0;
                    self.set_banner(self.tr("Đã xóa Project.", "Deleted Project.", "已删除项目。"), true);
                }
            }
            HitCmd::AddWorkspaceRoot(id) => self.handle_add_workspace_root(&id),
            HitCmd::RemoveWorkspaceRoot(id, folder) => {
                if self.assistant.remove_workspace_root(&id, &folder) {
                    self.set_banner(self.tr("Đã gỡ thư mục khỏi Project.", "Removed folder from Project.", "已从项目中移除文件夹。"), true);
                }
            }
            HitCmd::OpenWorkspaceFolder(folder) => {
                if !open_folder_in_explorer(&folder) {
                    self.set_banner(self.tr("Không thể mở thư mục (đường dẫn không tồn tại).", "Could not open folder (path does not exist).", "无法打开文件夹（路径不存在）。"), false);
                }
            }
            HitCmd::ToggleWorkspaceWrite(id, cur) => {
                if self.assistant.update_workspace_flags(&id, Some(!cur), None) {
                    self.invalidate();
                }
            }
            HitCmd::ToggleWorkspaceShell(id, cur) => {
                if self.assistant.update_workspace_flags(&id, None, Some(!cur)) {
                    self.invalidate();
                }
            }
            HitCmd::RemoveSavedAllowRule(id, rule_id) => {
                if self.assistant.remove_saved_allow_rule(&id, &rule_id) {
                    self.set_banner(self.tr("Đã xóa Saved Allow rule.", "Removed Saved Allow rule.", "已删除永久允许规则。"), true);
                }
            }
            HitCmd::ClearSavedAllowRules(id) => {
                if self.assistant.clear_saved_allow_rules(&id) {
                    self.set_banner(self.tr("Đã xóa toàn bộ Saved Allow rules.", "Cleared all Saved Allow rules.", "已清空所有永久允许规则。"), true);
                }
            }
            HitCmd::ToggleUrlKey => {
                let next = !self.assistant.is_url_key_enabled();
                self.mcp.set_url_key_enabled(next);
                let msg = if next {
                    self.tr("Đã bật URL Key (?key=) cho Gemini Web.", "Enabled URL Key (?key=) for Gemini Web.", "已为 Gemini Web 启用 URL Key (?key=)。")
                } else {
                    self.tr("Đã tắt URL Key (?key=).", "Disabled URL Key (?key=).", "已关闭 URL Key (?key=)。")
                };
                self.set_banner(msg, true);
            }
            HitCmd::CopyGeminiMcpUrl => self.handle_copy_gemini_mcp_url(),
            HitCmd::RotateUrlToken => {
                if !self.mcp.rotate_url_token().is_empty() {
                    self.set_banner(self.tr("Đã đổi ?key= URL Token mới!", "Rotated ?key= URL Token!", "已更换新的 ?key= URL Token！"), true);
                }
            }
            HitCmd::CopyWorkspaceStarterPrompt => self.handle_copy_workspace_starter_prompt(),
            _ => {}
        }
    }

    fn dispatch_cmd(&mut self, cmd: HitCmd) {
        match cmd {
            HitCmd::Close => {
                self.visible = false;
                unsafe { KillTimer(self.hwnd, TIMER_PREVIEW); ShowWindow(self.hwnd, SW_HIDE); }
            }
            HitCmd::Minimize => unsafe { ShowWindow(self.hwnd, SW_MINIMIZE); },
            HitCmd::ToggleMaximize => self.toggle_maximize(),
            HitCmd::Tab(t) => { self.tab = t; self.last_assist_fp = 0; self.sync_child_edits(); self.invalidate(); }
            HitCmd::ToggleVisible => { let _ = self.action_tx.send(StudioAction::ToggleVisible); }
            HitCmd::QuickChat => { let _ = self.action_tx.send(StudioAction::OpenQuickChat); }
            HitCmd::Lang(lc) => { self.settings.language = lc.clone(); let _ = self.action_tx.send(StudioAction::SetLanguage(lc)); self.reload_catalog(); self.invalidate(); }
            HitCmd::FocusEdit(k) => self.focus_edit_kind(k),
            HitCmd::CatFilter(cf) => { self.cat_filter = cf; self.rebuild_filtered_groups(); self.ensure_preview_loaded(); self.invalidate(); }
            HitCmd::Rarity(r) => { self.rarity_filter = r; self.rebuild_filtered_groups(); self.ensure_preview_loaded(); self.invalidate(); }
            HitCmd::CatViewMode(vm) => { self.cat_view_mode = vm; self.grid_scroll = 0; self.sync_child_edits(); self.invalidate(); }
            HitCmd::CatArtMode(am) => { self.cat_art_mode = am; self.invalidate(); }
            HitCmd::TogglePreviewFlip => { self.preview_flip = !self.preview_flip; self.invalidate(); }
            HitCmd::TogglePreviewZoom => { self.preview_zoom = !self.preview_zoom; self.invalidate(); }
            HitCmd::SelectGroup(idx) => self.handle_select_group(idx),
            HitCmd::ToggleFav(pid) => { let _ = self.action_tx.send(StudioAction::ToggleFavorite(pid)); }
            HitCmd::SelectVariant(vid) => { self.selected_variant_id = vid; self.ensure_preview_loaded(); self.invalidate(); }
            HitCmd::PreviewClip(ck) => { self.preview_clip = ck; self.invalidate(); }
            HitCmd::ApplyAsMain(pid, name) => {
                let _ = self.action_tx.send(StudioAction::SelectPet(pid, name.clone()));
                let msg = match self.lang_code() {
                    "en" => format!("Selected {name} as Main Pet!"),
                    "zh" => format!("已将 {name} 设为主桌面宠物！"),
                    _ => format!("Đã chọn {name} làm Pet chính!"),
                };
                self.set_banner(msg, true);
            }
            HitCmd::AddAsCompanion(pid) => {
                let _ = self.action_tx.send(StudioAction::AddCompanion(Some(pid)));
                self.set_banner(self.tr("Đã thêm Pet phụ lên màn hình!", "Added companion pet to desktop!", "已添加副宠到桌面！"), true);
            }
            HitCmd::ImportSpine => self.handle_import_spine(),
            HitCmd::GeminiHandoff => self.handle_gemini_handoff(),
            HitCmd::OpenGemini => { std::thread::spawn(|| { let _ = open_or_focus_gemini_app(); }); }
            HitCmd::AddNote => self.handle_add_note(),
            HitCmd::AddReminder => self.handle_add_reminder(),
            HitCmd::PinNote(id) => { let _ = self.assistant.toggle_pin_note(&id); self.invalidate(); }
            HitCmd::DelNote(id) => { let _ = self.assistant.delete_note(&id); self.invalidate(); }
            HitCmd::DoneRem(id) => { let _ = self.assistant.complete_reminder(&id, true); self.invalidate(); }
            HitCmd::DelRem(id) => { let _ = self.assistant.delete_reminder(&id); self.invalidate(); }
            HitCmd::CopyBridgeTask(id) => self.handle_copy_bridge_task(&id),
            HitCmd::CloseBridgeTask(id) => {
                let _ = self.assistant.close_bridge_task(&id);
                self.set_banner(self.tr("Đã đóng Bridge Task.", "Closed Bridge Task.", "已关闭 Bridge 任务。"), true);
            }
            HitCmd::ToggleMcp => self.handle_toggle_mcp(),
            HitCmd::CopyMcpToken => self.handle_copy_mcp_token(),
            HitCmd::CopyMcpUrl => self.handle_copy_mcp_url(),
            HitCmd::CopyMcpConfig => self.handle_copy_mcp_config(),
            HitCmd::RotateMcpToken => self.handle_rotate_mcp_token(),
            HitCmd::RevokeMcpOauth => self.handle_revoke_mcp_oauth(),
            HitCmd::SelectTunnelProvider(prov) => self.handle_select_tunnel_provider(prov),
            HitCmd::ToggleTunnel => self.handle_toggle_tunnel(),
            HitCmd::OpenExternalUrl(url) => { std::thread::spawn(move || { let _ = open_external_url(&url); }); }
            c @ (HitCmd::CreateWorkspace
            | HitCmd::SelectWorkspace(_)
            | HitCmd::ActivateWorkspace(_)
            | HitCmd::DisableWorkspace
            | HitCmd::DeleteWorkspace(_)
            | HitCmd::AddWorkspaceRoot(_)
            | HitCmd::RemoveWorkspaceRoot(_, _)
            | HitCmd::OpenWorkspaceFolder(_)
            | HitCmd::ToggleWorkspaceWrite(_, _)
            | HitCmd::ToggleWorkspaceShell(_, _)
            | HitCmd::RemoveSavedAllowRule(_, _)
            | HitCmd::ClearSavedAllowRules(_)
            | HitCmd::ToggleUrlKey
            | HitCmd::CopyGeminiMcpUrl
            | HitCmd::RotateUrlToken
            | HitCmd::CopyWorkspaceStarterPrompt) => self.dispatch_workspace_cmd(c),
            HitCmd::AddRandCompanion => { let _ = self.action_tx.send(StudioAction::AddCompanion(None)); }
            HitCmd::ClearCompanions => { let _ = self.action_tx.send(StudioAction::ClearCompanions); }
            HitCmd::GatherCompanions => {
                let _ = self.action_tx.send(StudioAction::GatherCompanions);
                self.set_banner(self.tr("Đã triệu hồi các Pet về gần Main Pet!", "Gathered companions near Main Pet!", "已将副宠召集到主宠身边！"), true);
            }
            HitCmd::ShuffleSwarmModels => {
                let _ = self.action_tx.send(StudioAction::ShuffleSwarmModels);
                self.set_banner(self.tr("Đã đổi ngẫu nhiên nhân vật Swarm!", "Shuffled Swarm companion skins!", "已随机更换 Swarm 角色！"), true);
            }
            HitCmd::SetSwarmMax(n) => { self.settings.swarm_max_companions = n; self.patch_setting("swarmMaxCompanions", Value::from(n)); }
            HitCmd::RemoveCompanion(pid) => { let _ = self.action_tx.send(StudioAction::RemoveCompanion(pid)); }
            HitCmd::ToggleSwarmCompanions => { self.settings.swarm_companions = !self.settings.swarm_companions; self.patch_setting("swarmCompanions", Value::from(self.settings.swarm_companions)); }
            HitCmd::ToggleSetting(k) => self.toggle_setting(k),
            HitCmd::SetHudStyle(st) => { self.settings.desktop_hud_style = st.to_string(); self.patch_setting("desktopHudStyle", Value::from(st)); }
            HitCmd::SetSize(sz) => { self.settings.desktop_size = sz; let _ = self.action_tx.send(StudioAction::SetSize(sz)); }
            HitCmd::SetApprovalMode(m) => { self.settings.pet_approval_mode = m.to_string(); self.patch_setting("petApprovalMode", Value::from(m)); }
            HitCmd::ToggleStartup => { let _ = self.action_tx.send(StudioAction::SetWindowsStartup(!is_windows_startup_pointing_here())); }
            HitCmd::SetPetChatProvider(provider) => self.handle_set_pet_chat_provider(provider),
            HitCmd::CyclePetChatModel => self.handle_cycle_pet_chat_model(),
            HitCmd::CheckPetChatModels => self.trigger_check_pet_chat_models(),
            HitCmd::PastePetChatKey => self.handle_paste_pet_chat_key(),
            HitCmd::ClearPetChatKey => self.handle_clear_pet_chat_key(),
            HitCmd::TogglePetChatNotes => self.handle_toggle_pet_chat_notes(),
        }
    }

    fn trigger_check_pet_chat_models(&mut self) {
        if self.checking_pet_chat_models {
            return;
        }
        let rt_dir = self.assistant.rt_dir();
        let cfg = load_pet_chat_config(&rt_dir);
        if cfg.provider == PetChatProvider::GeminiApi && resolve_gemini_api_key(&cfg).is_none() {
            self.set_banner(self.tr(
                "Vui lòng dán Gemini API Key trước khi kiểm tra model.",
                "Please paste your Gemini API Key before checking models.",
                "请先粘贴 Gemini API 密钥再检测模型。",
            ), false);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pet_chat_models_rx = Some(rx);
        self.checking_pet_chat_models = true;
        let hwnd_raw = self.hwnd as usize;
        self.set_banner(self.tr(
            "Đang kiểm tra danh sách model khả dụng...",
            "Checking available models...",
            "正在检测可用模型列表...",
        ), true);
        std::thread::spawn(move || {
            let res = refresh_available_models(&rt_dir);
            let _ = tx.send(res);
            if hwnd_raw != 0 {
                unsafe {
                    PostMessageW(hwnd_raw as HWND, WM_APP_MODELS_READY, 0, 0);
                }
            }
        });
    }

    fn handle_models_ready(&mut self) {
        self.checking_pet_chat_models = false;
        let Some(rx) = self.pet_chat_models_rx.take() else {
            self.invalidate();
            return;
        };
        match rx.try_recv() {
            Ok(Ok((provider, models))) => {
                let pname = match provider {
                    PetChatProvider::GeminiApi => "Gemini API",
                    PetChatProvider::Ollama => "Ollama Local",
                };
                let picked = models.first().map(String::as_str).unwrap_or("");
                let msg = match self.lang_code() {
                    "en" => format!("{pname}: found {} models (selected: {picked})", models.len()),
                    "zh" => format!("{pname}: 找到 {} 个模型（当前: {picked}）", models.len()),
                    _ => format!("{pname}: tìm thấy {} model (đang chọn: {picked})", models.len()),
                };
                self.set_banner(msg, true);
            }
            Ok(Err(err)) => self.set_banner(err, false),
            Err(_) => self.invalidate(),
        }
    }

    fn handle_set_pet_chat_provider(&mut self, provider: PetChatProvider) {
        let rt_dir = self.assistant.rt_dir();
        let mut cfg = load_pet_chat_config(&rt_dir);
        cfg.provider = provider;
        if save_pet_chat_config(&rt_dir, &cfg) {
            let label = match provider {
                PetChatProvider::GeminiApi => "Gemini API",
                PetChatProvider::Ollama => "Ollama Local",
            };
            self.set_banner(format!("Pet Chat Backend: {label}"), true);
            let need_check = match provider {
                PetChatProvider::GeminiApi => resolve_gemini_api_key(&cfg).is_some() && cfg.gemini_models.is_empty(),
                PetChatProvider::Ollama => cfg.ollama_models.is_empty(),
            };
            if need_check {
                self.trigger_check_pet_chat_models();
            }
        } else {
            self.set_banner(self.tr("Không thể lưu cấu hình Pet Chat.", "Failed to save Pet Chat settings.", "无法保存 Pet Chat 配置。"), false);
        }
    }

    fn handle_cycle_pet_chat_model(&mut self) {
        let rt_dir = self.assistant.rt_dir();
        let mut cfg = load_pet_chat_config(&rt_dir);
        let next_model = match cfg.provider {
            PetChatProvider::GeminiApi => {
                if cfg.gemini_models.is_empty() {
                    self.trigger_check_pet_chat_models();
                    return;
                }
                let idx = cfg
                    .gemini_models
                    .iter()
                    .position(|m| m == &cfg.gemini_model)
                    .map(|i| (i + 1) % cfg.gemini_models.len())
                    .unwrap_or(0);
                cfg.gemini_model = cfg.gemini_models[idx].clone();
                cfg.gemini_model.clone()
            }
            PetChatProvider::Ollama => {
                if cfg.ollama_models.is_empty() {
                    self.trigger_check_pet_chat_models();
                    return;
                }
                let idx = cfg
                    .ollama_models
                    .iter()
                    .position(|m| m == &cfg.ollama_model)
                    .map(|i| (i + 1) % cfg.ollama_models.len())
                    .unwrap_or(0);
                cfg.ollama_model = cfg.ollama_models[idx].clone();
                cfg.ollama_model.clone()
            }
        };
        if save_pet_chat_config(&rt_dir, &cfg) {
            let msg = match self.lang_code() {
                "en" => format!("Pet Chat Model: {next_model}"),
                "zh" => format!("Pet Chat 模型: {next_model}"),
                _ => format!("Model Pet Chat: {next_model}"),
            };
            self.set_banner(msg, true);
        } else {
            self.set_banner(self.tr("Không thể lưu cấu hình Pet Chat.", "Failed to save Pet Chat settings.", "无法保存 Pet Chat 配置。"), false);
        }
    }

    fn handle_paste_pet_chat_key(&mut self) {
        let Some(txt) = read_clipboard_text() else {
            self.set_banner(self.tr("Clipboard trống hoặc không có văn bản.", "Clipboard is empty or has no text.", "剪贴板为空或无文本。"), false);
            return;
        };
        let rt_dir = self.assistant.rt_dir();
        match set_gemini_api_key(&rt_dir, &txt) {
            Ok(_) => {
                self.set_banner(self.tr("Đã lưu API Key! Đang kiểm tra các model khả dụng...", "Saved API Key! Checking available models...", "已保存 API 密钥！正在检测可用模型..."), true);
                self.trigger_check_pet_chat_models();
            }
            Err(err) => self.set_banner(err, false),
        }
    }

    fn handle_clear_pet_chat_key(&mut self) {
        let rt_dir = self.assistant.rt_dir();
        if clear_gemini_api_key(&rt_dir) {
            self.set_banner(self.tr("Đã xóa Gemini API Key đã lưu.", "Cleared saved Gemini API Key.", "已清除保存的 Gemini API 密钥。"), true);
        } else {
            self.set_banner(self.tr("Không thể xóa Gemini API Key.", "Failed to clear Gemini API Key.", "无法清除 Gemini API 密钥。"), false);
        }
    }

    fn handle_toggle_pet_chat_notes(&mut self) {
        let rt_dir = self.assistant.rt_dir();
        let mut cfg = load_pet_chat_config(&rt_dir);
        cfg.include_notes = !cfg.include_notes;
        if save_pet_chat_config(&rt_dir, &cfg) {
            self.invalidate();
        } else {
            self.set_banner(self.tr("Không thể lưu cấu hình Pet Chat.", "Failed to save Pet Chat settings.", "无法保存 Pet Chat 配置。"), false);
        }
    }

    fn handle_select_group(&mut self, idx: usize) {
        let Some(g) = self.filtered_groups.get(idx) else { return; };
        self.selected_group_idx = idx;
        self.skin_scroll = 0;
        self.selected_variant_id = g.variants.first().map(|v| v.id.clone()).unwrap_or_default();
        self.ensure_preview_loaded();
        self.invalidate();
    }

    fn handle_gemini_handoff(&mut self) {
        let txt = self.read_edit(self.edit_gemini);
        if txt.is_empty() { return; }
        if handoff_prompt_to_gemini(&txt).0 {
            self.clear_edit(self.edit_gemini);
            self.set_banner(self.tr("Đã copy câu hỏi & mở Gemini App — nhấn Ctrl+V!", "Copied prompt & opened Gemini App — press Ctrl+V!", "已复制问题并打开 Gemini App — 请按 Ctrl+V！"), true);
        } else {
            self.set_banner(self.tr("Không tìm thấy Google Gemini App.", "Google Gemini App not found.", "未找到 Google Gemini App。"), false);
        }
    }

    fn handle_add_note(&mut self) {
        let txt = self.read_edit(self.edit_note);
        if !txt.is_empty() && self.assistant.add_note(&txt).is_ok() {
            self.clear_edit(self.edit_note);
            self.set_banner(self.tr("Đã lưu ghi chú!", "Saved note!", "已保存笔记！"), true);
        }
    }

    fn handle_add_reminder(&mut self) {
        let txt = self.read_edit(self.edit_note);
        if txt.is_empty() { return; }
        if self.assistant.add_reminder_from_spec(&txt).is_ok() {
            self.clear_edit(self.edit_note);
            self.set_banner(self.tr("Đã đặt nhắc nhở!", "Reminder set!", "已设置提醒！"), true);
        } else if self.assistant.add_reminder(&txt, now_epoch_f64() + 900.0).is_ok() {
            self.clear_edit(self.edit_note);
            self.set_banner(self.tr("Đã hẹn nhắc sau 15 phút!", "Reminder set for 15 minutes!", "已设置 15 分钟后提醒！"), true);
        }
    }

    fn handle_copy_bridge_task(&mut self, id: &str) {
        let Some(task) = self
            .assistant
            .list_bridge_tasks(None, None, 50)
            .into_iter()
            .find(|t| t.id == id)
        else {
            return;
        };
        let mut text = format!(
            "[Bridge Task {}] ({} -> {})\nTitle: {}\n",
            task.id, task.from, task.to, task.title
        );
        if !task.cwd.is_empty() {
            text.push_str(&format!("CWD: {}\n", task.cwd));
        }
        if !task.conv_id.is_empty() {
            text.push_str(&format!("ConvID: {}\n", task.conv_id));
        }
        text.push_str(&format!(
            "\n{}\n\n---\nKhi trả lời xong, gọi MCP tool: bridge_reply_task(id=\"{}\", reply=\"...\")",
            task.body, task.id
        ));
        if write_clipboard_text(&text) {
            self.set_banner(self.tr("Đã copy Bridge Task cho Gemini Web!", "Copied Bridge Task for Gemini Web!", "已复制 Bridge 任务到剪贴板！"), true);
        }
    }

    fn effective_mcp_url(st: &Value) -> (String, bool) {
        let public_mcp = st
            .get("tunnel")
            .and_then(|t| t.get("mcpUrl"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !public_mcp.is_empty() {
            return (public_mcp.to_string(), true);
        }
        let port = st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        (format!("http://127.0.0.1:{port}/mcp"), false)
    }

    fn handle_copy_mcp_token(&mut self) {
        let tok = self.mcp.status_json().get("token").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !tok.is_empty() && write_clipboard_text(&tok) {
            self.set_banner(self.tr("Đã copy Bearer Token (dùng cho Header hoặc OAuth Passcode)!", "Copied Bearer Token (Header or OAuth Passcode)!", "已复制 Bearer Token（可用于请求头或 OAuth 口令）！"), true);
        }
    }

    fn handle_copy_mcp_url(&mut self) {
        let st = self.mcp.status_json();
        let (url, is_public) = Self::effective_mcp_url(&st);
        if write_clipboard_text(&url) {
            let lbl = if is_public {
                self.tr("Đã copy Public HTTPS MCP URL!", "Copied Public HTTPS MCP URL!", "已复制公网 HTTPS MCP URL！")
            } else {
                self.tr("Đã copy Local MCP URL (http://127.0.0.1)!", "Copied Local MCP URL (http://127.0.0.1)!", "已复制本地 MCP URL (http://127.0.0.1)！")
            };
            self.set_banner(lbl, true);
        }
    }

    fn handle_copy_mcp_config(&mut self) {
        let st = self.mcp.status_json();
        let (url, is_public) = Self::effective_mcp_url(&st);
        let tok = st.get("token").and_then(|v| v.as_str()).unwrap_or("");
        let cfg = serde_json::json!({
            "mcpServers": {
                "desktop-pet": {
                    "url": url,
                    "headers": {
                        "Authorization": format!("Bearer {tok}")
                    }
                }
            }
        });
        let text = serde_json::to_string_pretty(&cfg).unwrap_or_default();
        if !text.is_empty() && write_clipboard_text(&text) {
            let scope = if is_public { "Public HTTPS" } else { "Local" };
            let msg = match self.lang_code() {
                "en" => format!("Copied MCP Config JSON ({scope})!"),
                "zh" => format!("已复制 MCP 配置 JSON（{scope}）！"),
                _ => format!("Đã copy MCP Config JSON ({scope})!"),
            };
            self.set_banner(msg, true);
        }
    }

    fn handle_rotate_mcp_token(&mut self) {
        let new_tok = self.mcp.rotate_token();
        if !new_tok.is_empty() {
            let _ = write_clipboard_text(&new_tok);
            self.set_banner(self.tr("Đã tạo Bearer Token mới & copy vào Clipboard!", "Generated new Bearer Token & copied to Clipboard!", "已生成新 Bearer Token 并复制到剪贴板！"), true);
        } else {
            self.set_banner(self.tr("Không thể xoay Bearer Token.", "Failed to rotate Bearer Token.", "无法轮换 Bearer Token。"), false);
        }
    }

    fn handle_revoke_mcp_oauth(&mut self) {
        let n = self.mcp.revoke_oauth();
        let msg = match self.lang_code() {
            "en" => format!("Revoked {n} authorized OAuth sessions."),
            "zh" => format!("已撤销 {n} 个已授权的 OAuth 会话。"),
            _ => format!("Đã thu hồi {n} phiên OAuth đã cấp quyền."),
        };
        self.set_banner(msg, true);
    }

    fn handle_select_tunnel_provider(&mut self, prov: &'static str) {
        self.mcp.set_tunnel_provider(prov);
        let lbl = if prov == "cloudflared" {
            self.tr("Đã chọn Cloudflare Quick Tunnel (không cần tài khoản).", "Selected Cloudflare Quick Tunnel (no account required).", "已选择 Cloudflare Quick Tunnel（无需账号）。")
        } else {
            self.tr("Đã chọn Tailscale Funnel (URL cố định).", "Selected Tailscale Funnel (fixed URL).", "已选择 Tailscale Funnel（固定域名）。")
        };
        self.set_banner(lbl, true);
    }

    fn handle_create_workspace(&mut self) {
        let title = self.tr("Chọn thư mục gốc cho Project Workspace", "Select root folder for Project Workspace", "选择项目工作区根目录");
        let Some(folder) = pick_folder_dialog("", title) else {
            return;
        };
        let typed = self.read_edit(self.edit_ws_name);
        let name = if typed.is_empty() {
            std::path::Path::new(&folder)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Project")
                .to_string()
        } else {
            typed
        };
        match self.assistant.create_workspace(&name, Some(&folder)) {
            Ok(ws) => {
                self.clear_edit(self.edit_ws_name);
                self.ws_scroll = 0;
                let msg = match self.lang_code() {
                    "en" => format!("Created Project \"{}\"!", ws.name),
                    "zh" => format!("已创建项目“{}”！", ws.name),
                    _ => format!("Đã tạo Project \"{}\"!", ws.name),
                };
                self.set_banner(msg, true);
            }
            Err(e) => self.set_banner(e, false),
        }
    }

    fn handle_add_workspace_root(&mut self, id: &str) {
        let title = self.tr("Chọn thư mục thêm vào Project", "Select folder to add to Project", "选择要添加到项目的文件夹");
        let Some(folder) = pick_folder_dialog("", title) else {
            return;
        };
        match self.assistant.add_workspace_root(id, &folder) {
            Ok(_) => self.set_banner(self.tr("Đã thêm thư mục vào Project!", "Added folder to Project!", "已添加文件夹到项目！"), true),
            Err(e) => self.set_banner(e, false),
        }
    }

    fn handle_copy_gemini_mcp_url(&mut self) {
        let st = self.mcp.status_json();
        let (base, is_public) = Self::effective_mcp_url(&st);
        let url_tok = st
            .get("urlToken")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.assistant.get_url_token());
        let full = if url_tok.is_empty() {
            base
        } else {
            format!("{base}?key={url_tok}")
        };
        if write_clipboard_text(&full) {
            let lbl = if is_public {
                self.tr("Đã copy Gemini Public URL (?key=)!", "Copied Gemini Public URL (?key=)!", "已复制 Gemini 公网 URL (?key=)！")
            } else {
                self.tr("Đã copy Gemini Local URL (?key=)!", "Copied Gemini Local URL (?key=)!", "已复制 Gemini 本地 URL (?key=)！")
            };
            self.set_banner(lbl, true);
        }
    }

    fn handle_copy_workspace_starter_prompt(&mut self) {
        let Some(ws) = self
            .assistant
            .active_workspace()
            .or_else(|| self.assistant.list_workspaces().into_iter().next())
        else {
            self.set_banner(self.tr("Chưa có Project nào để tạo Prompt.", "No Project yet to create Prompt.", "暂无项目可生成提示词。"), false);
            return;
        };
        let roots_txt = if ws.roots.is_empty() {
            "(no root folders configured yet)".to_string()
        } else {
            ws.roots.join(", ")
        };
        let prompt = format!(
            "Project: {}\nWorkspace roots: {}\n\nUse the Desktop Pet MCP workspace tools (`ws_project_info`, `ws_list_dir`, `ws_read_file`, `ws_search_text`, `ws_edit_file`, `ws_run_command`) to inspect and work on this project.",
            ws.name, roots_txt
        );
        if write_clipboard_text(&prompt) {
            let msg = match self.lang_code() {
                "en" => format!("Copied Starter Prompt for \"{}\"!", ws.name),
                "zh" => format!("已复制项目“{}”的启动提示词！", ws.name),
                _ => format!("Đã copy Starter Prompt cho \"{}\"!", ws.name),
            };
            self.set_banner(msg, true);
        }
    }

    fn handle_import_spine(&mut self) {
        let title = self.tr(
            "Chọn thư mục Spine 3.8 (.atlas + .skel/.json + .png)",
            "Select Spine 3.8 folder (.atlas + .skel/.json + .png)",
            "选择 Spine 3.8 文件夹 (.atlas + .skel/.json + .png)",
        );
        let Some(folder) = pick_folder_dialog(&self.rig_data.display().to_string(), title) else { return; };
        let res = import_custom_spine_folder(&self.rig_data, &folder, "");
        if res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            let pid = res.get("petId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let nm = res.get("name").and_then(|v| v.as_str()).unwrap_or("Custom").to_string();
            self.reload_catalog();
            let _ = self.action_tx.send(StudioAction::CatalogReloaded);
            let _ = self.action_tx.send(StudioAction::SelectPet(pid, nm.clone()));
            let msg = match self.lang_code() {
                "en" => format!("Imported Spine: {nm}!"),
                "zh" => format!("已导入 Spine：{nm}！"),
                _ => format!("Đã import Spine: {nm}!"),
            };
            self.set_banner(msg, true);
        } else {
            let fallback = self.tr("Import thất bại", "Import failed", "导入失败");
            self.set_banner(res.get("error").and_then(|v| v.as_str()).unwrap_or(fallback), false);
        }
    }

    fn handle_toggle_mcp(&mut self) {
        if self.mcp.is_running() {
            self.mcp.stop();
            self.assistant.update_mcp_config(&serde_json::json!({"enabled": false}));
            self.set_banner(self.tr("Đã tắt MCP Server & dừng Cloudflare Tunnel.", "Stopped MCP Server & Cloudflare Tunnel.", "已停止 MCP 服务器与内网穿透隧道。"), true);
        } else {
            self.assistant.update_mcp_config(&serde_json::json!({"enabled": true}));
            let ok = self.mcp.restart_listener();
            if ok {
                self.set_banner(self.tr("Đã bật MCP Server — sẵn sàng nhận kết nối AI!", "MCP Server started — ready for AI connections!", "MCP 服务器已启动 — 准备就绪！"), true);
            } else {
                self.set_banner(self.tr("Không thể mở cổng MCP Server local.", "Failed to open local MCP Server port.", "无法打开本地 MCP 服务端口。"), false);
            }
        }
    }

    fn handle_toggle_tunnel(&mut self) {
        let st = self.mcp.status_json();
        let active = matches!(
            st.get("tunnel").and_then(|t| t.get("state")).and_then(|v| v.as_str()),
            Some("running" | "starting")
        );
        if active {
            let _ = self.mcp.stop_tunnel(None);
            self.set_banner(self.tr("Đã dừng Public HTTPS Tunnel.", "Stopped Public HTTPS Tunnel.", "已停止公网 HTTPS 隧道。"), true);
        } else {
            if !self.mcp.is_running() {
                self.assistant.update_mcp_config(&serde_json::json!({"enabled": true}));
                if !self.mcp.restart_listener() {
                    self.set_banner(self.tr("Không thể bật MCP Server local để nối Tunnel.", "Cannot start local MCP Server for Tunnel.", "无法启动本地 MCP 服务以连接隧道。"), false);
                    return;
                }
            }
            let r = self.mcp.start_tunnel(None);
            let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            let msg = if ok {
                self.tr("Đang khởi chạy Public HTTPS Tunnel (vui lòng đợi vài giây)...", "Starting Public HTTPS Tunnel (please wait a few seconds)...", "正在启动公网 HTTPS 隧道（请稍候数秒）...").to_string()
            } else {
                r.get("error").and_then(|v| v.as_str()).unwrap_or(self.tr("Không thể mở tunnel", "Failed to open tunnel", "无法开启隧道")).to_string()
            };
            self.set_banner(msg, ok);
        }
    }

    fn compute_assist_ui_fp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.mcp.is_running().hash(&mut h);
        self.mcp.status_seq().hash(&mut h);
        self.assistant.oauth_connected_count().hash(&mut h);
        self.assistant.active_workspace_id().hash(&mut h);
        let banner_alive = self
            .banner_msg
            .as_ref()
            .is_some_and(|(_, _, until)| Instant::now() < *until);
        banner_alive.hash(&mut h);
        h.finish()
    }

    fn handle_preview_timer(&mut self, wparam: WPARAM) {
        if wparam != TIMER_PREVIEW || !self.visible {
            return;
        }
        if self.tab == StudioTab::Catalog && self.preview_player.is_some() {
            self.invalidate_preview_only();
        } else if self.tab == StudioTab::Assistant || self.tab == StudioTab::Workspaces {
            self.assist_tick = self.assist_tick.wrapping_add(1);
            if self.assist_tick.is_multiple_of(16) {
                let fp = self.compute_assist_ui_fp();
                if fp != self.last_assist_fp {
                    self.last_assist_fp = fp;
                    self.invalidate();
                }
            }
        }
    }

    fn hover_sig(&self, x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
        for sb in &self.scrollbar_tracks {
            let hit_track = RectI::new(sb.track.x - 4, sb.track.y, sb.track.w + 8, sb.track.h);
            if sb.thumb.contains(x, y) || hit_track.contains(x, y) {
                return Some((sb.track.x, sb.track.y, sb.track.w, sb.track.h));
            }
        }
        self.zones
            .iter()
            .find(|z| z.rect.contains(x, y))
            .map(|z| (z.rect.x, z.rect.y, z.rect.w, z.rect.h))
    }

    unsafe fn handle_mouse_move(&mut self, hwnd: HWND, lparam: LPARAM) {
        let (mx, my) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        if let Some(sd) = self.scroll_drag {
            let avail = (sd.track.h - sd.thumb_h).max(1) as f32;
            let ratio = ((my - sd.grab_off_y - sd.track.y) as f32 / avail).clamp(0.0, 1.0);
            self.apply_scroll_value(sd.target, (ratio * sd.max_scroll as f32).round() as i32);
            self.hover_pt = (mx, my);
            self.invalidate();
            return;
        }
        if self.dragging {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                cur.x - self.drag_off.x,
                cur.y - self.drag_off.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        } else {
            self.hover_pt = (mx, my);
            let sig = self.hover_sig(mx, my);
            if sig != self.last_hover_sig {
                self.last_hover_sig = sig;
                self.invalidate();
            }
        }
    }

    unsafe fn handle_mouse_wheel(&mut self, hwnd: HWND, wparam: WPARAM) {
        let step = if ((wparam >> 16) as i16) > 0 { -56 } else { 56 };
        let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        GetCursorPos(&mut cur);
        GetWindowRect(hwnd, &mut rc);
        let layouts = self.layouts();
        let cat_l = layouts.catalog;
        match self.tab {
            StudioTab::Catalog if cur.x - rc.left >= cat_l.inspector.x => {
                self.skin_scroll = (self.skin_scroll + step).clamp(0, self.skin_max_scroll.max(0));
            }
            StudioTab::Catalog => {
                self.grid_scroll = (self.grid_scroll + step).clamp(0, self.grid_max_scroll.max(0));
            }
            StudioTab::Assistant => {
                self.assist_scroll = (self.assist_scroll + step).clamp(0, self.assist_max_scroll.max(0));
            }
            StudioTab::Workspaces => {
                let ws_l = layouts.workspaces;
                let mx = cur.x - rc.left;
                if mx >= ws_l.left_col.x && mx <= ws_l.left_col.x + ws_l.left_col.w {
                    self.ws_list_scroll = (self.ws_list_scroll + step).clamp(0, self.ws_list_max_scroll);
                } else {
                    self.ws_scroll = (self.ws_scroll + step).clamp(0, self.ws_max_scroll);
                }
            }
            StudioTab::Quota => {
                self.quota_scroll = (self.quota_scroll + step).clamp(0, self.quota_max_scroll.max(0));
            }
            StudioTab::Settings => {
                self.set_scroll = (self.set_scroll + step).clamp(0, self.set_max_scroll.max(0));
            }
            _ => {}
        }
        self.invalidate();
    }

    fn handle_search_changed(&mut self) {
        let q = self.read_edit(self.edit_search);
        if q == self.search_query { return; }
        self.search_query = q;
        self.rebuild_filtered_groups();
        self.ensure_preview_loaded();
        self.invalidate();
    }

    fn handle_edit_enter(&mut self, wparam: WPARAM) {
        match wparam {
            1 => self.dispatch_cmd(HitCmd::GeminiHandoff),
            2 => self.dispatch_cmd(HitCmd::AddNote),
            3 => self.dispatch_cmd(HitCmd::CreateWorkspace),
            _ => if let Some(v0) = self.filtered_groups.first().and_then(|g| g.variants.first()).cloned() {
                self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
            },
        }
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
            WM_PAINT => {
                let only_preview = !this.full_dirty && this.preview_dirty && this.tab == StudioTab::Catalog;
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                if only_preview {
                    let box_r = this.render_preview_only();
                    this.preview_dirty = false;
                    let hdc = BeginPaint(hwnd, &mut ps);
                    BitBlt(hdc, box_r.x, box_r.y, box_r.w, box_r.h, this.surf.hdc, box_r.x, box_r.y, SRCCOPY);
                    EndPaint(hwnd, &ps);
                } else {
                    this.render_canvas();
                    this.full_dirty = false;
                    this.preview_dirty = false;
                    let hdc = BeginPaint(hwnd, &mut ps);
                    BitBlt(hdc, 0, 0, this.win_w, this.win_h, this.surf.hdc, 0, 0, SRCCOPY);
                    EndPaint(hwnd, &ps);
                }
                0
            }
            WM_SIZE => {
                let nw = (lparam & 0xFFFF) as i16 as i32;
                let nh = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                if nw > 0 && nh > 0 { this.resize_buffers(nw, nh); }
                0
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
                this.handle_double_click(x, y);
                0
            }
            WM_KEYDOWN => {
                if this.handle_shortcut_key(wparam) { 0 } else { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_CTLCOLOREDIT => {
                SetTextColor(wparam as HDC, crate::ui::theme::EDIT_FG_COLORREF); SetBkColor(wparam as HDC, crate::ui::theme::EDIT_BG_COLORREF);
                this.edit_brush as LRESULT
            }
            WM_TIMER => { this.handle_preview_timer(wparam); 0 }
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
            WM_APP_SEARCH_CHG => {
                if wparam == 1 { this.sync_child_edits(); this.invalidate(); } else { this.handle_search_changed(); }
                0
            }
            WM_APP_EDIT_ENTER => { this.handle_edit_enter(wparam); 0 }
            WM_APP_EDIT_ESC => { this.dispatch_cmd(HitCmd::Close); 0 }
            WM_APP_THUMB_READY => {
                this.thumb_cache.retain(|_, v| v.is_some());
                this.invalidate();
                0
            }
            WM_APP_MODELS_READY => {
                this.handle_models_ready();
                0
            }
            WM_CLOSE => { this.dispatch_cmd(HitCmd::Close); 0 }
            WM_DESTROY => {
                KillTimer(hwnd, TIMER_PREVIEW);
                this.hwnd = std::ptr::null_mut();
                this.visible = false;
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn filter_catalog_groups(source: &[&CatalogGroup], query_lc: &str, rarity: i32) -> Vec<CatalogGroup> {
    source
        .iter()
        .filter(|g| (rarity <= 0 || ((rarity == 3 && g.rarity <= 3) || (rarity != 3 && g.rarity == rarity))) && (query_lc.is_empty() || g.search_text.contains(query_lc)))
        .map(|g| (*g).clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_catalog_groups_rarity_and_search() {
        let g1 = CatalogGroup { group_id: "g1".into(), series: "arknights".into(), name: "Ceobe".into(), rarity: 6, is_custom: false, any_baked: true, search_text: "ceobe honey biscuit 6".into(), variants: vec![] };
        let g2 = CatalogGroup { group_id: "g2".into(), series: "arknights".into(), name: "Fang".into(), rarity: 3, is_custom: false, any_baked: true, search_text: "fang 3".into(), variants: vec![] };
        let src = vec![&g1, &g2];
        assert_eq!(filter_catalog_groups(&src, "", 0).len(), 2);
        assert_eq!(filter_catalog_groups(&src, "ceobe", 6).len(), 1);
        assert_eq!(filter_catalog_groups(&src, "", 3).len(), 1);
        assert_eq!(filter_catalog_groups(&src, "ceobe", 3).len(), 0);
    }
}
