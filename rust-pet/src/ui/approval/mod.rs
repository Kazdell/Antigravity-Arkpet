mod lifecycle;
mod render;
mod state;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

use serde_json::{json, Value};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, LoadCursorW, RegisterClassW, SetWindowPos, ShowWindow,
    CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub use crate::core::approval_queue::normalize_expires_ms;
use crate::core::approval_queue::{
    now_ms, remove_ready_marker, scan_pending_requests, write_file_approval_response,
    write_ready_marker, HookToolCache,
};
use crate::platform::gfx::{
    make_role_font, present_layered_surface, wide_null, window_dpi_scale, DibSurface, FontRole,
    GdiTextMask,
};
use crate::platform::sys::{play_subtle_chime, wake_or_focus_antigravity};
use crate::ui::theme::{CatppuccinFlavor, DpiScale, ThemePalette, UiAccent};
use render::{
    draw_approval_card, draw_waiting_card, present_card_surface, ApprovalRenderCtx, CardFonts,
    CardRects, CARD_W_APPROVAL,
};
pub use state::{detect_risk_tags, waiting_threshold_sec, ApprovalCardOutcome, ApprovalDecision};
use state::{should_auto_allow, CardMode, IpcQueuedReq};

pub struct ApprovalCardWindow {
    hinstance: HINSTANCE,
    rt_dir: PathBuf,
    approvals_dir: PathBuf,
    ready_file: PathBuf,
    hwnd: HWND,
    dpi_scale: DpiScale,
    fonts: CardFonts,
    surface: DibSurface,
    scratch: GdiTextMask,
    rgba: Vec<u8>,

    mode: CardMode,
    ipc_queue: VecDeque<IpcQueuedReq>,
    active_req: Option<Value>,
    active_reply_tx: Option<Sender<String>>,
    active_pending: Option<Value>,
    dismissed_pending_ids: HashSet<String>,
    hook_cache: HookToolCache,
    last_chime_id: String,

    hover_pt: (i32, i32),
    rects: CardRects,
    last_outcome: Option<ApprovalCardOutcome>,
    cur_w: i32,
    cur_h: i32,
    ui_theme: CatppuccinFlavor,
    ui_accent: UiAccent,
}

impl ApprovalCardWindow {
    pub fn new(hinstance: HINSTANCE, rt_dir: PathBuf) -> Self {
        let approvals_dir = rt_dir.join("approvals");
        let ready_file = approvals_dir.join(".ready");
        write_ready_marker(&approvals_dir, &ready_file);

        Self {
            hinstance,
            rt_dir,
            approvals_dir,
            ready_file,
            hwnd: std::ptr::null_mut(),
            dpi_scale: DpiScale::DEFAULT,
            fonts: CardFonts {
                title: make_role_font(FontRole::Display, 14, true),
                meta: make_role_font(FontRole::Text, 12, false),
                mono: make_role_font(FontRole::Mono, 12, false),
                btn: make_role_font(FontRole::Text, 12, true),
            },
            surface: DibSurface::empty(),
            scratch: GdiTextMask::new(CARD_W_APPROVAL.max(540), 32),
            rgba: Vec::new(),
            mode: CardMode::Hidden,
            ipc_queue: VecDeque::new(),
            active_req: None,
            active_reply_tx: None,
            active_pending: None,
            dismissed_pending_ids: HashSet::new(),
            hook_cache: HookToolCache::new(),
            last_chime_id: String::new(),
            hover_pt: (-1, -1),
            rects: CardRects::default(),
            last_outcome: None,
            cur_w: CARD_W_APPROVAL,
            cur_h: 220,
            ui_theme: CatppuccinFlavor::Mocha,
            ui_accent: UiAccent::Mauve,
        }
    }

    pub fn set_theme(&mut self, flavor: CatppuccinFlavor, accent: UiAccent) {
        if self.ui_theme == flavor && self.ui_accent == accent {
            return;
        }
        self.ui_theme = flavor;
        self.ui_accent = accent;
        if self.is_open() {
            self.hover_pt = (-1, -1);
            self.last_chime_id.clear();
        }
    }

    fn ensure_window(&mut self) {
        if !self.hwnd.is_null() {
            return;
        }
        unsafe {
            let cls = wide_null("AntigravityApprovalCardClass");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(Self::wnd_proc),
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

            let title = wide_null("Antigravity Approval");
            let self_ptr = self as *mut Self as *mut std::ffi::c_void;
            self.hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                100,
                100,
                CARD_W_APPROVAL,
                220,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                self.hinstance,
                self_ptr,
            );
            crate::platform::desktop_ctl::capture::set_exclude_from_capture(self.hwnd, true);
            self.sync_dpi_scale();
        }
    }

    /// Toggles WDA_EXCLUDEFROMCAPTURE (default: excluded at creation).
    pub fn set_capture_excluded(&self, exclude: bool) {
        crate::platform::desktop_ctl::capture::set_exclude_from_capture(self.hwnd, exclude);
    }

    fn rebuild_fonts(&mut self) {
        unsafe {
            for f in [self.fonts.title, self.fonts.meta, self.fonts.mono, self.fonts.btn] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
        self.fonts = CardFonts {
            title: make_role_font(FontRole::Display, self.dpi_scale.dp(14), true),
            meta: make_role_font(FontRole::Text, self.dpi_scale.dp(12), false),
            mono: make_role_font(FontRole::Mono, self.dpi_scale.dp(12), false),
            btn: make_role_font(FontRole::Text, self.dpi_scale.dp(12), true),
        };
    }

    fn sync_dpi_scale(&mut self) {
        let new_scale = window_dpi_scale(self.hwnd);
        if new_scale != self.dpi_scale {
            self.dpi_scale = new_scale;
            self.rebuild_fonts();
            self.scratch = GdiTextMask::new(
                new_scale.dp(CARD_W_APPROVAL).max(540),
                new_scale.dp(40).max(32),
            );
        }
    }

    /// Renders a sample Desktop Control/MCP approval card to a PNG file for isolated visual QA.
    pub fn dump_sample_png(
        &mut self,
        out_path: &std::path::Path,
        lang: &str,
        flavor: CatppuccinFlavor,
        accent: UiAccent,
    ) -> Result<(), String> {
        let now = now_ms();
        let req = json!({
            "id": "qa_sample",
            "tool": "desktop_control",
            "target": "active window",
            "summary": "Fill UI field",
            "detail": "clipboard_paste -> Gemini (\"Desktop Control test\")",
            "kind": "risky",
            "source": "mcp",
            "createdAt": now,
            "expiresAt": now + 25_000.0,
        });
        let ctx = ApprovalRenderCtx {
            req: &req,
            lang,
            scale: self.dpi_scale,
            is_risky: true,
            risk_lbl: "risky",
            t_ms: now + 3_000.0,
            q_total: 1,
            hover_pt: (-1, -1),
            palette: ThemePalette::for_theme(flavor, accent),
        };
        let (w, h) = draw_approval_card(&mut self.rgba, &mut self.scratch, &self.fonts, &mut self.rects, &ctx);
        if crate::core::thumb_io::write_unpremul_rgba_png(out_path, w as u32, h as u32, &self.rgba) {
            Ok(())
        } else {
            Err(format!("failed to write {}", out_path.display()))
        }
    }

    pub fn enqueue_ipc_request(&mut self, mut payload: Value, reply_tx: Sender<String>) {
        let rid = payload
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if rid.is_empty() {
            return;
        }
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("_via_ipc".to_string(), Value::Bool(true));
            if !obj.contains_key("expiresAt") {
                obj.insert("expiresAt".to_string(), json!(now_ms() + 55_000.0));
            }
        }
        self.ipc_queue.retain(|q| {
            q.payload.get("id").and_then(|x| x.as_str()) != Some(rid.as_str())
        });
        self.ipc_queue.push_back(IpcQueuedReq { payload, reply_tx });
    }

    fn is_mcp_source(req: &Value) -> bool {
        req.get("source").and_then(|x| x.as_str()) == Some("mcp")
    }

    fn active_is_mcp(&self) -> bool {
        self.active_req.as_ref().is_some_and(Self::is_mcp_source)
    }

    fn active_is_mcp_readonly(&self) -> bool {
        self.active_req.as_ref().is_some_and(|req| {
            Self::is_mcp_source(req)
                && crate::core::assistant::tool_supports_folder_rule(
                    req.get("tool").and_then(|x| x.as_str()).unwrap_or(""),
                )
        })
    }

    fn respond_active(&mut self, decision: ApprovalDecision, focus_app: bool) {
        let Some(req) = self.active_req.take() else {
            self.hide_card();
            return;
        };
        let rid = req
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let reason = match decision {
            ApprovalDecision::Deny => "Denied by user via Desktop Pet.",
            ApprovalDecision::Ask => "Deferred to Antigravity window.",
            ApprovalDecision::Allow | ApprovalDecision::AllowAlways | ApprovalDecision::AllowFolder => "",
        };

        if let Some(tx) = self.active_reply_tx.take() {
            let _ = tx.send(decision.as_str().to_string());
        } else {
            write_file_approval_response(
                &self.approvals_dir,
                &rid,
                decision.as_str(),
                reason,
                now_ms() / 1000.0,
            );
        }

        if focus_app && !matches!(decision, ApprovalDecision::AllowAlways | ApprovalDecision::AllowFolder) {
            wake_or_focus_antigravity();
        }
        self.last_outcome = Some(ApprovalCardOutcome {
            id: rid,
            decision,
            is_waiting: false,
        });
        self.hide_card();
    }

    fn dismiss_waiting(&mut self, focus_app: bool) {
        if let Some(pt) = self.active_pending.take() {
            let pid = pt.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            if !pid.is_empty() {
                if self.dismissed_pending_ids.len() > 40 {
                    self.dismissed_pending_ids.clear();
                }
                self.dismissed_pending_ids.insert(pid.clone());
                self.last_outcome = Some(ApprovalCardOutcome {
                    id: pid,
                    decision: if focus_app {
                        ApprovalDecision::Ask
                    } else {
                        ApprovalDecision::Deny
                    },
                    is_waiting: true,
                });
            }
        }
        if focus_app {
            wake_or_focus_antigravity();
        }
        self.hide_card();
    }

    pub fn is_open(&self) -> bool {
        self.mode != CardMode::Hidden
    }

    fn hide_card(&mut self) {
        self.mode = CardMode::Hidden;
        if !self.hwnd.is_null() {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.surface = DibSurface::empty();
        self.rgba.clear();
        self.rgba.shrink_to_fit();
        self.scratch.clear_cache();
    }

    fn prune_expired_ipc(&mut self, t_ms: f64) {
        while let Some(front) = self.ipc_queue.front() {
            let exp = normalize_expires_ms(
                front.payload.get("expiresAt").and_then(|x| x.as_f64()).unwrap_or(0.0),
            );
            if exp > 0.0 && exp <= t_ms {
                self.ipc_queue.pop_front();
            } else {
                break;
            }
        }
    }

    fn try_acquire_next_request(&mut self, enabled: bool, mode: &str, t_ms: f64) -> Option<ApprovalCardOutcome> {
        if self.active_req.is_some() {
            return None;
        }
        if let Some(mut ipc_item) = self.ipc_queue.pop_front() {
            if should_auto_allow(enabled, mode, &ipc_item.payload) {
                let rid = ipc_item.payload.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let _ = ipc_item.reply_tx.send("allow".to_string());
                return Some(ApprovalCardOutcome {
                    id: rid,
                    decision: ApprovalDecision::Allow,
                    is_waiting: false,
                });
            }
            if let Some(obj) = ipc_item.payload.as_object_mut() {
                let cur_exp = obj
                    .get("expiresAt")
                    .and_then(|x| x.as_f64())
                    .map(normalize_expires_ms)
                    .unwrap_or(0.0);
                obj.insert("expiresAt".to_string(), json!(cur_exp.max(t_ms + 55_000.0)));
                let created = obj
                    .get("createdAt")
                    .and_then(|x| x.as_f64())
                    .map(normalize_expires_ms)
                    .filter(|&v| v > 0.0)
                    .unwrap_or(t_ms);
                obj.insert("createdAt".to_string(), json!(created));
            }
            self.active_req = Some(ipc_item.payload);
            self.active_reply_tx = Some(ipc_item.reply_tx);
            return None;
        }
        let freq = scan_pending_requests(&self.approvals_dir, t_ms).into_iter().next()?;
        if should_auto_allow(enabled, mode, &freq) {
            let rid = freq.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            write_file_approval_response(&self.approvals_dir, &rid, "allow", "", t_ms / 1000.0);
            return Some(ApprovalCardOutcome {
                id: rid,
                decision: ApprovalDecision::Allow,
                is_waiting: false,
            });
        }
        self.active_req = Some(freq);
        self.active_reply_tx = None;
        None
    }

    fn poll_active_approval(
        &mut self,
        t_ms: f64,
        sound_alert: bool,
        lang: &str,
        anchor: (i32, i32, i32, i32),
    ) -> Option<Option<ApprovalCardOutcome>> {
        let req = self.active_req.clone()?;
        let exp = req
            .get("expiresAt")
            .and_then(|x| x.as_f64())
            .map(normalize_expires_ms)
            .filter(|&v| v > 0.0)
            .unwrap_or(t_ms + 55_000.0);
        if t_ms > exp + 1000.0 {
            self.active_req = None;
            self.active_reply_tx = None;
            self.hide_card();
            return Some(self.last_outcome.take());
        }
        let rid = req.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if sound_alert && self.last_chime_id != rid {
            self.last_chime_id = rid;
            play_subtle_chime();
        }
        let q_total = 1 + self.ipc_queue.len();
        self.mode = CardMode::Approval;
        self.render_approval(&req, q_total, t_ms, lang, anchor);
        Some(self.last_outcome.take())
    }

    fn poll_waiting_watchdog(
        &mut self,
        t_ms: f64,
        sound_alert: bool,
        lang: &str,
        anchor: (i32, i32, i32, i32),
    ) -> Option<Option<ApprovalCardOutcome>> {
        let pending = self.hook_cache.read_pending_tool(&self.rt_dir)?;
        let pid = pending.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let cat = pending.get("category").and_then(|x| x.as_str()).unwrap_or("native_confirm");
        let started_at = pending.get("startedAt").and_then(|x| x.as_f64()).unwrap_or(0.0);
        let elapsed_sec = if started_at > 0.0 {
            ((t_ms - started_at) / 1000.0).max(0.0)
        } else {
            0.0
        };
        let threshold = waiting_threshold_sec(cat);
        if pid.is_empty()
            || self.dismissed_pending_ids.contains(&pid)
            || elapsed_sec < threshold
            || elapsed_sec > 300.0
        {
            return None;
        }
        if sound_alert && self.last_chime_id != pid {
            self.last_chime_id = pid;
            play_subtle_chime();
        }
        self.mode = CardMode::Waiting;
        self.active_pending = Some(pending.clone());
        self.render_waiting(&pending, lang, anchor);
        Some(self.last_outcome.take())
    }

    pub fn poll_and_render(
        &mut self,
        enabled: bool,
        mode: &str,
        waiting_alert: bool,
        sound_alert: bool,
        lang: &str,
        anchor: (i32, i32, i32, i32),
    ) -> Option<ApprovalCardOutcome> {
        let t_ms = now_ms();
        self.prune_expired_ipc(t_ms);

        if mode.eq_ignore_ascii_case("off") && self.active_req.is_some() {
            self.respond_active(ApprovalDecision::Allow, false);
            return self.last_outcome.take();
        }

        if let Some(outcome) = self.try_acquire_next_request(enabled, mode, t_ms) {
            return Some(outcome);
        }
        if let Some(outcome) = self.poll_active_approval(t_ms, sound_alert, lang, anchor) {
            return outcome;
        }
        if waiting_alert {
            if let Some(outcome) = self.poll_waiting_watchdog(t_ms, sound_alert, lang, anchor) {
                return outcome;
            }
        }

        if self.mode != CardMode::Hidden {
            self.hide_card();
        }
        self.last_outcome.take()
    }

    fn commit_layered_window(&mut self, w: i32, h: i32, anchor: (i32, i32, i32, i32)) {
        self.ensure_window();
        self.cur_w = w;
        self.cur_h = h;
        if self.surface.w != w || self.surface.h != h {
            self.surface = DibSurface::new(w, h);
        }
        present_card_surface(&mut self.surface, &self.rgba, w, h);

        let (ax, ay, aw, ah) = anchor;
        let mut work = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: ax + aw / 2, y: ay + ah / 2 }, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                work = mi.rcWork;
            }
        }
        let margin = self.dpi_scale.dp(10);
        let gap = self.dpi_scale.dp(6);
        let mut x = if ax - w - gap < work.left + margin { ax + aw + gap } else { ax - w - gap };
        x = x.clamp(work.left + margin, (work.right - w - margin).max(work.left + margin));
        let mut y = ay + ah / 2 - h / 2;
        y = y.clamp(work.top + margin, (work.bottom - h - margin).max(work.top + margin));

        // MCP / desktop_control cards: follow the user's foreground monitor instead of the pet's.
        let wants_fg = self.active_req.as_ref().is_some_and(|r| {
            Self::is_mcp_source(r) || r.get("tool").and_then(|t| t.as_str()) == Some("desktop_control")
        });
        if wants_fg {
            unsafe {
                use windows_sys::Win32::Graphics::Gdi::MonitorFromWindow;
                let fg = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
                if !fg.is_null() {
                    let fmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                    let mut fmi: MONITORINFO = std::mem::zeroed();
                    fmi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                    if !fmon.is_null() && fmon != hmon_of(ax, ay, aw, ah) && GetMonitorInfoW(fmon, &mut fmi) != 0 {
                        let fw = fmi.rcWork;
                        x = (fw.right - w - margin).max(fw.left + margin);
                        y = (fw.bottom - h - margin).max(fw.top + margin);
                    }
                }
            }
        }

        present_layered_surface(self.hwnd, &self.surface, POINT { x, y });
        unsafe {
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    fn render_approval(&mut self, req: &Value, q_total: usize, t_ms: f64, lang: &str, anchor: (i32, i32, i32, i32)) {
        self.ensure_window();
        self.sync_dpi_scale();
        let kind = req.get("kind").and_then(|x| x.as_str()).unwrap_or("command");
        let tool = req.get("tool").and_then(|x| x.as_str()).unwrap_or("");
        let target = req.get("target").and_then(|x| x.as_str()).unwrap_or("");
        let detail = req
            .get("detail")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(if !target.is_empty() { target } else { tool });
        let risk_tags = detect_risk_tags(tool, target, detail);
        let is_risky = kind == "risky" || !risk_tags.is_empty();
        let risk_lbl = risk_tags.first().copied().unwrap_or(kind);
        let ctx = ApprovalRenderCtx {
            req,
            q_total,
            t_ms,
            lang,
            hover_pt: self.hover_pt,
            is_risky,
            risk_lbl,
            scale: self.dpi_scale,
            palette: ThemePalette::for_theme(self.ui_theme, self.ui_accent),
        };
        let (w, h) = draw_approval_card(&mut self.rgba, &mut self.scratch, &self.fonts, &mut self.rects, &ctx);
        self.commit_layered_window(w, h, anchor);
    }

    fn render_waiting(&mut self, pending: &Value, lang: &str, anchor: (i32, i32, i32, i32)) {
        self.ensure_window();
        self.sync_dpi_scale();
        let palette = ThemePalette::for_theme(self.ui_theme, self.ui_accent);
        let (w, h) = draw_waiting_card(&mut self.rgba, &mut self.scratch, &self.fonts, &mut self.rects, pending, lang, self.dpi_scale, palette);
        self.commit_layered_window(w, h, anchor);
    }
}

impl Drop for ApprovalCardWindow {
    fn drop(&mut self) {
        remove_ready_marker(&self.ready_file);
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            for f in [self.fonts.title, self.fonts.meta, self.fonts.mono, self.fonts.btn] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
    }
}

fn hmon_of(ax: i32, ay: i32, aw: i32, ah: i32) -> windows_sys::Win32::Graphics::Gdi::HMONITOR {
    unsafe { MonitorFromPoint(POINT { x: ax + aw / 2, y: ay + ah / 2 }, MONITOR_DEFAULTTONEAREST) }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mcp_approval_not_pruned_as_expired() {
        assert_eq!(normalize_expires_ms(1_700_000_000.0), 1_700_000_000_000.0);
        assert_eq!(normalize_expires_ms(1_700_000_000_000.0), 1_700_000_000_000.0);
        assert_eq!(normalize_expires_ms(0.0), 0.0);

        let rt = std::env::temp_dir().join(format!("rust_pet_approval_test_{}", std::process::id()));
        let mut win = ApprovalCardWindow::new(std::ptr::null_mut(), rt.clone());
        let (tx, _rx) = std::sync::mpsc::channel();
        let t_ms = 1_700_000_000_000.0;

        win.enqueue_ipc_request(json!({"id": "expired-sec", "expiresAt": 1_699_999_990.0}), tx.clone());
        win.enqueue_ipc_request(json!({"id": "valid-sec", "expiresAt": 1_700_000_050.0}), tx.clone());
        win.enqueue_ipc_request(json!({"id": "valid-ms", "expiresAt": 1_700_000_050_000.0}), tx);

        win.prune_expired_ipc(t_ms);
        assert_eq!(win.ipc_queue.len(), 2);
        assert_eq!(win.ipc_queue[0].payload.get("id").and_then(|x| x.as_str()), Some("valid-sec"));
        assert_eq!(win.ipc_queue[1].payload.get("id").and_then(|x| x.as_str()), Some("valid-ms"));

        drop(win);
        let _ = std::fs::remove_dir_all(&rt);
    }
}
