mod render;

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetMonitorInfoW, MonitorFromPoint, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION,
    MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, LoadCursorW,
    RegisterClassW, SetWindowLongPtrW, SetWindowPos, ShowWindow, UpdateLayeredWindow, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::core::write_json_atomic;
use crate::platform::gfx::{make_font, wide_null, DibSurface, GdiTextMask};
use crate::platform::sys::{play_subtle_chime, wake_or_focus_antigravity, write_clipboard_text};
use render::{
    draw_approval_card, draw_waiting_card, present_card_surface, ApprovalRenderCtx, CardFonts,
    CardRects, CARD_W_APPROVAL, MAX_CARD_H,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    AllowAlways,
    AllowFolder,
    Deny,
    Ask,
}

impl ApprovalDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalDecision::Allow => "allow",
            ApprovalDecision::AllowAlways => "allow_always",
            ApprovalDecision::AllowFolder => "allow_folder",
            ApprovalDecision::Deny => "deny",
            ApprovalDecision::Ask => "ask",
        }
    }
}

pub fn normalize_expires_ms(raw: f64) -> f64 {
    if raw > 0.0 && raw < 10_000_000_000.0 {
        raw * 1000.0
    } else {
        raw
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ApprovalCardOutcome {
    pub id: String,
    pub decision: ApprovalDecision,
    pub is_waiting: bool,
}

pub fn waiting_threshold_sec(category: &str) -> f64 {
    match category.trim().to_ascii_lowercase().as_str() {
        "deferred" => 0.8,
        "question" => 1.2,
        "upload" => 1.5,
        "non_workspace" => 2.0,
        "native_confirm" => 7.0,
        "browser" => 8.0,
        _ => 9999.0,
    }
}

pub fn detect_risk_tags(tool: &str, target: &str, detail: &str) -> Vec<&'static str> {
    let combined = format!(
        "{} {} {}",
        tool.to_ascii_lowercase(),
        target.to_ascii_lowercase(),
        detail.to_ascii_lowercase()
    );
    let mut tags = Vec::new();

    if ["rm ", "rm\t", "del ", "rmdir", "remove-item", "unlink", "shred", "wipe"].iter().any(|k| combined.contains(k)) {
        tags.push("delete");
    }
    if ["drop table", "drop database", "truncate ", "delete from", "sqlite", "postgres", "mysql", "prisma migrate", "sql"].iter().any(|k| combined.contains(k)) {
        tags.push("database");
    }
    if ["reg ", "regedit", "sc ", "chmod", "chown", "sudo", "shutdown", "format ", "diskpart", "net user", "powershell -enc", "system32"].iter().any(|k| combined.contains(k)) {
        tags.push("system");
    }
    if ["deny", "blocked", "forbidden", "policy"].iter().any(|k| combined.contains(k)) {
        tags.push("deny_rule");
    }
    if ["git push", "git reset --hard", "git rebase", "git clean -f", "git branch -d", "--force"].iter().any(|k| combined.contains(k)) {
        tags.push("git");
    }
    if ["deploy", "kubectl", "docker push", "terraform apply", "vercel", "wrangler publish", "helm "].iter().any(|k| combined.contains(k)) {
        tags.push("deploy");
    }
    if combined.contains("mcp_") || combined.contains("mcp ") || tool.to_ascii_lowercase().starts_with("mcp") {
        tags.push("mcp");
    }

    tags
}

fn safe_req_id(rid: &str) -> String {
    let clean: String = rid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    if clean.is_empty() || clean.contains("..") {
        "req".to_string()
    } else {
        clean
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

#[derive(Debug, Clone)]
struct IpcQueuedReq {
    payload: Value,
    reply_tx: Sender<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CardMode {
    Hidden,
    Approval,
    Waiting,
}

pub struct ApprovalCardWindow {
    hinstance: HINSTANCE,
    rt_dir: PathBuf,
    approvals_dir: PathBuf,
    ready_file: PathBuf,
    hwnd: HWND,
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
    last_hook_mtime: Option<SystemTime>,
    cached_hook: Value,
    last_chime_id: String,

    hover_pt: (i32, i32),
    rects: CardRects,
    last_outcome: Option<ApprovalCardOutcome>,
    cur_w: i32,
    cur_h: i32,
}

impl ApprovalCardWindow {
    pub fn new(hinstance: HINSTANCE, rt_dir: PathBuf) -> Self {
        let approvals_dir = rt_dir.join("approvals");
        let ready_file = approvals_dir.join(".ready");
        let _ = std::fs::create_dir_all(&approvals_dir);
        let _ = std::fs::write(&ready_file, format!("{}", std::process::id()));

        Self {
            hinstance,
            rt_dir,
            approvals_dir,
            ready_file,
            hwnd: std::ptr::null_mut(),
            fonts: CardFonts {
                title: make_font(13, true),
                meta: make_font(11, false),
                mono: make_font(12, false),
                btn: make_font(12, true),
            },
            surface: DibSurface::new(CARD_W_APPROVAL, MAX_CARD_H),
            scratch: GdiTextMask::new(400, 32),
            rgba: vec![0u8; (CARD_W_APPROVAL * MAX_CARD_H * 4) as usize],
            mode: CardMode::Hidden,
            ipc_queue: VecDeque::new(),
            active_req: None,
            active_reply_tx: None,
            active_pending: None,
            dismissed_pending_ids: HashSet::new(),
            last_hook_mtime: None,
            cached_hook: Value::Null,
            last_chime_id: String::new(),
            hover_pt: (-1, -1),
            rects: CardRects::default(),
            last_outcome: None,
            cur_w: CARD_W_APPROVAL,
            cur_h: 220,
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
                && matches!(
                    req.get("tool").and_then(|x| x.as_str()).unwrap_or(""),
                    "ws_list_dir" | "ws_read_file" | "ws_search_text"
                )
        })
    }

    fn should_auto_allow(enabled: bool, mode: &str, req: &Value) -> bool {
        if req.get("forcePrompt").and_then(|x| x.as_bool()).unwrap_or(false) {
            return false;
        }
        if !enabled || mode.eq_ignore_ascii_case("off") || mode.eq_ignore_ascii_case("auto_allow") {
            return true;
        }
        if mode.eq_ignore_ascii_case("risky_only") {
            let kind = req.get("kind").and_then(|x| x.as_str()).unwrap_or("");
            let tool = req.get("tool").and_then(|x| x.as_str()).unwrap_or("");
            let target = req.get("target").and_then(|x| x.as_str()).unwrap_or("");
            let detail = req.get("detail").and_then(|x| x.as_str()).unwrap_or("");
            return kind != "risky" && detect_risk_tags(tool, target, detail).is_empty();
        }
        false
    }

    fn scan_file_requests(&self, t_ms: f64) -> Vec<Value> {
        let Ok(rd) = std::fs::read_dir(&self.approvals_dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ent in rd.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !name.starts_with("req-") || !name.ends_with(".json") {
                continue;
            }
            let Ok(txt) = std::fs::read_to_string(&p) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                continue;
            };
            let Some(rid) = val.get("id").and_then(|x| x.as_str()) else {
                continue;
            };
            let exp = normalize_expires_ms(val.get("expiresAt").and_then(|x| x.as_f64()).unwrap_or(0.0));
            if exp > 0.0 && t_ms > exp + 1000.0 {
                continue;
            }
            if self.approvals_dir.join(format!("res-{rid}.json")).exists() {
                continue;
            }
            out.push(val);
        }
        out.sort_by(|a, b| {
            let ca = normalize_expires_ms(a.get("createdAt").and_then(|x| x.as_f64()).unwrap_or(0.0));
            let cb = normalize_expires_ms(b.get("createdAt").and_then(|x| x.as_f64()).unwrap_or(0.0));
            ca.partial_cmp(&cb).unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    }

    fn read_pending_tool(&mut self) -> Option<Value> {
        let hook_path = self.rt_dir.join("hook-state.json");
        let meta = std::fs::metadata(&hook_path).ok()?;
        let mtime = meta.modified().ok()?;
        if self.last_hook_mtime != Some(mtime) {
            if let Ok(txt) = std::fs::read_to_string(&hook_path) {
                if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                    self.last_hook_mtime = Some(mtime);
                    self.cached_hook = val;
                }
            }
        }
        let pt = self.cached_hook.get("pendingTool")?.clone();
        if pt.get("id").and_then(|x| x.as_str()).is_some() {
            Some(pt)
        } else {
            None
        }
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

        let resp_json = json!({
            "id": rid,
            "decision": decision.as_str(),
            "reason": reason,
            "at": now_ms() / 1000.0
        });

        if let Some(tx) = self.active_reply_tx.take() {
            let _ = tx.send(decision.as_str().to_string());
        } else {
            let safe_id = safe_req_id(&rid);
            let res_path = self.approvals_dir.join(format!("res-{safe_id}.json"));
            write_json_atomic(&res_path, &resp_json, false);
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
            if Self::should_auto_allow(enabled, mode, &ipc_item.payload) {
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
        let freq = self.scan_file_requests(t_ms).into_iter().next()?;
        if Self::should_auto_allow(enabled, mode, &freq) {
            let rid = freq.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let safe_id = safe_req_id(&rid);
            let res_path = self.approvals_dir.join(format!("res-{safe_id}.json"));
            write_json_atomic(
                &res_path,
                &json!({"id": rid, "decision": "allow", "reason": "", "at": t_ms / 1000.0}),
                false,
            );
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
        let pending = self.read_pending_tool()?;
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
        let margin = 10;
        let mut x = if ax - w - 6 < work.left + margin { ax + aw + 6 } else { ax - w - 6 };
        x = x.clamp(work.left + margin, (work.right - w - margin).max(work.left + margin));
        let mut y = ay + ah / 2 - h / 2;
        y = y.clamp(work.top + margin, (work.bottom - h - margin).max(work.top + margin));

        unsafe {
            let pt_dst = POINT { x, y };
            let sz = SIZE { cx: w, cy: h };
            let pt_src = POINT { x: 0, y: 0 };
            let bf = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hwnd,
                std::ptr::null_mut(),
                &pt_dst,
                &sz,
                self.surface.hdc,
                &pt_src,
                0,
                &bf,
                ULW_ALPHA,
            );
            SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    fn render_approval(&mut self, req: &Value, q_total: usize, t_ms: f64, lang: &str, anchor: (i32, i32, i32, i32)) {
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
        };
        let (w, h) = draw_approval_card(&mut self.rgba, &mut self.scratch, &self.fonts, &mut self.rects, &ctx);
        self.commit_layered_window(w, h, anchor);
    }

    fn render_waiting(&mut self, pending: &Value, lang: &str, anchor: (i32, i32, i32, i32)) {
        let (w, h) = draw_waiting_card(&mut self.rgba, &mut self.scratch, &self.fonts, &mut self.rects, pending, lang);
        self.commit_layered_window(w, h, anchor);
    }

    fn copy_active_detail(&self) {
        let Some(req) = &self.active_req else {
            return;
        };
        let d = req
            .get("detail")
            .or_else(|| req.get("target"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !d.is_empty() {
            write_clipboard_text(d);
        }
    }

    fn handle_approval_click(&mut self, x: i32, y: i32) {
        if self.rects.copy.contains(x, y) {
            self.copy_active_detail();
        } else if self.rects.allow.contains(x, y) {
            self.respond_active(ApprovalDecision::Allow, false);
        } else if self.rects.deny.contains(x, y) {
            self.respond_active(ApprovalDecision::Deny, false);
        } else if self.rects.folder.contains(x, y) && self.active_is_mcp_readonly() {
            self.respond_active(ApprovalDecision::AllowFolder, false);
        } else if self.rects.ask.contains(x, y) {
            if self.active_is_mcp() {
                self.respond_active(ApprovalDecision::AllowAlways, false);
            } else {
                self.respond_active(ApprovalDecision::Ask, true);
            }
        }
    }

    fn handle_waiting_click(&mut self, x: i32, y: i32) {
        if self.rects.dismiss.contains(x, y) {
            self.dismiss_waiting(false);
        } else if self.rects.focus.contains(x, y) {
            self.dismiss_waiting(true);
        }
    }

    fn handle_lbutton_down(&mut self, x: i32, y: i32) {
        if self.rects.close.contains(x, y) {
            if self.mode == CardMode::Approval {
                let dec = if self.active_is_mcp() {
                    ApprovalDecision::Deny
                } else {
                    ApprovalDecision::Ask
                };
                self.respond_active(dec, false);
            } else {
                self.dismiss_waiting(false);
            }
            return;
        }
        match self.mode {
            CardMode::Approval => self.handle_approval_click(x, y),
            CardMode::Waiting => self.handle_waiting_click(x, y),
            CardMode::Hidden => {}
        }
    }

    fn handle_key_down(&mut self, vk: u32) {
        match self.mode {
            CardMode::Approval => match vk {
                0x59 | 0x0D => self.respond_active(ApprovalDecision::Allow, false), // Y or Enter
                0x4E => self.respond_active(ApprovalDecision::Deny, false),         // N
                0x53 if self.active_is_mcp() => {
                    self.respond_active(ApprovalDecision::AllowAlways, false);      // S
                }
                0x46 if self.active_is_mcp_readonly() => {
                    self.respond_active(ApprovalDecision::AllowFolder, false);      // F
                }
                0x1B => {
                    if self.active_is_mcp() {
                        self.respond_active(ApprovalDecision::Deny, false);         // Esc
                    } else {
                        self.respond_active(ApprovalDecision::Ask, true);           // Esc
                    }
                }
                _ => {}
            },
            CardMode::Waiting => match vk {
                0x0D => self.dismiss_waiting(true),
                0x1B => self.dismiss_waiting(false),
                _ => {}
            },
            CardMode::Hidden => {}
        }
    }

    unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_NCCREATE {
            let cs = &*(lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return 1;
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Self;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let this = &mut *ptr;

        match msg {
            WM_MOUSEMOVE => {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                this.hover_pt = (x, y);
                0
            }
            WM_LBUTTONDOWN => {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                this.handle_lbutton_down(x, y);
                0
            }
            WM_KEYDOWN => {
                this.handle_key_down(wparam as u32);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

impl Drop for ApprovalCardWindow {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.ready_file);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_waiting_threshold_sec() {
        assert_eq!(waiting_threshold_sec("deferred"), 0.8);
        assert_eq!(waiting_threshold_sec("question"), 1.2);
        assert_eq!(waiting_threshold_sec("upload"), 1.5);
        assert_eq!(waiting_threshold_sec("non_workspace"), 2.0);
        assert_eq!(waiting_threshold_sec("native_confirm"), 7.0);
        assert_eq!(waiting_threshold_sec("browser"), 8.0);
        assert_eq!(waiting_threshold_sec("unknown"), 9999.0);
    }

    #[test]
    fn test_detect_risk_tags() {
        assert!(detect_risk_tags("run_command", "", "rm -rf /tmp/test").contains(&"delete"));
        assert!(detect_risk_tags("run_command", "", "DROP TABLE users;").contains(&"database"));
        assert!(detect_risk_tags("run_command", "", "git push --force origin main").contains(&"git"));
        assert!(detect_risk_tags("mcp_supabase_query", "", "select 1").contains(&"mcp"));
        assert!(detect_risk_tags("read_file", "README.md", "view").is_empty());
    }

    #[test]
    fn test_should_auto_allow_force_prompt() {
        assert!(!ApprovalCardWindow::should_auto_allow(false, "off", &json!({"forcePrompt": true})));
        assert!(!ApprovalCardWindow::should_auto_allow(true, "auto_allow", &json!({"forcePrompt": true})));
        assert!(ApprovalCardWindow::should_auto_allow(true, "auto_allow", &json!({"forcePrompt": false})));
    }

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
