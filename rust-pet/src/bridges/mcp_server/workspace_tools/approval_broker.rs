//! P15: Zero-Worker-Block ApprovalBroker (placed in `workspace_tools/approval_broker.rs` to keep `MCP_DIR_ITEMS = 15`).
//!
//! - Never blocks an MCP worker thread waiting on a 120s desktop popup: returns `APPROVAL_PENDING` + `approvalId` in <5ms.
//! - Deduplicates/coalesces identical requests by `(session_id, tool, canonical_target, args_hash)`.
//! - Enforces `MAX_PENDING_APPROVALS = 16` and `APPROVAL_TTL_SECS = 90.0` with automatic stale pruning.
//! - Fast-fails with `USER_AWAY_APPROVAL_DEFERRED` when user is AFK (>10m idle) or workstation is locked.
//! - Cleans up immediately on `cmd_tx.send` channel error or session `DELETE /mcp`.

use std::collections::HashMap;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use std::path::Path;

use crate::core::assistant::{new_id, now_epoch_f64, tool_supports_folder_rule, AssistantStore};

use std::sync::Arc;

use super::super::McpPetCommand;

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub(crate) const MAX_PENDING_APPROVALS: usize = 16;
pub(crate) const APPROVAL_TTL_SECS: f64 = 90.0;
const AFK_IDLE_THRESHOLD_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApprovalDecision {
    Pending,
    Approved,
    Denied,
    Expired,
}

impl ApprovalDecision {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone)]
struct PendingEntry {
    id: String,
    session_id: String,
    dedup_key: String,
    tool: String,
    target: String,
    expires_at: f64,
    decision: ApprovalDecision,
}

pub(crate) struct ApprovalBroker {
    entries: Mutex<HashMap<String, PendingEntry>>,
    dedup_index: Mutex<HashMap<String, String>>,
}

impl ApprovalBroker {
    pub(crate) fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            dedup_index: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn compute_dedup_key(session_id: &str, tool: &str, canonical_target: &str, args_json: &str) -> String {
        let short_hash = fnv1a_hex(args_json.as_bytes());
        format!("{}|{}|{}|{}", session_id.trim(), tool.trim(), canonical_target.trim().to_ascii_lowercase(), short_hash)
    }

    fn prune_locked(entries: &mut HashMap<String, PendingEntry>, dedup: &mut HashMap<String, String>, now: f64) {
        let mut stale_ids = Vec::new();
        for (id, e) in entries.iter_mut() {
            if e.decision == ApprovalDecision::Pending && now >= e.expires_at {
                e.decision = ApprovalDecision::Expired;
            }
            if now >= e.expires_at + 60.0 {
                stale_ids.push((id.clone(), e.dedup_key.clone()));
            }
        }
        for (id, dk) in stale_ids {
            entries.remove(&id);
            if dedup.get(&dk).is_some_and(|v| v == &id) {
                dedup.remove(&dk);
            }
        }
    }

    /// Phase B: Expires abandoned pending approvals past TTL and removes stale entries.
    pub(crate) fn expire_paused_at(&self, now: f64) -> usize {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
        let before_pending = entries.values().filter(|e| e.decision == ApprovalDecision::Pending).count();
        let before_len = entries.len();
        Self::prune_locked(&mut entries, &mut dedup, now);
        let after_pending = entries.values().filter(|e| e.decision == ApprovalDecision::Pending).count();
        let after_len = entries.len();
        before_pending.saturating_sub(after_pending).max(before_len.saturating_sub(after_len))
    }

    pub(crate) fn expire_paused(&self) -> usize {
        self.expire_paused_at(now_epoch_f64())
    }

    /// Wave 16D (SP-2): Cancels all pending approvals during privilege hot-switch.
    pub(crate) fn cancel_all(&self) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
        for e in entries.values_mut() {
            if e.decision == ApprovalDecision::Pending {
                e.decision = ApprovalDecision::Denied;
            }
        }
        dedup.clear();
    }

    pub(crate) fn reap_session(&self, session_id: &str) {
        let sid = session_id.trim();
        if sid.is_empty() {
            return;
        }
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
        let to_remove: Vec<(String, String)> = entries
            .iter()
            .filter(|(_, e)| e.session_id == sid)
            .map(|(id, e)| (id.clone(), e.dedup_key.clone()))
            .collect();
        for (id, dk) in to_remove {
            entries.remove(&id);
            if dedup.get(&dk).is_some_and(|v| v == &id) {
                dedup.remove(&dk);
            }
        }
    }

    /// M1 (`L5-02`): Ownership-checked approval status lookup to prevent cross-session IDOR.
    pub(crate) fn get_status_for_session(&self, approval_id: &str, session_id: &str) -> Value {
        let now = now_epoch_f64();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_locked(&mut entries, &mut dedup, now);
        match entries.get(approval_id) {
            Some(e) => {
                let caller = session_id.trim();
                if !e.session_id.is_empty() && e.session_id != caller {
                    return json!({
                        "ok": false,
                        "code": "ACCESS_DENIED",
                        "error": "Approval belongs to another session"
                    });
                }
                json!({
                    "ok": true,
                    "approvalId": e.id,
                    "tool": e.tool,
                    "target": e.target,
                    "status": e.decision.as_str(),
                    "expiresInSecs": (e.expires_at - now).max(0.0).round() as u64,
                })
            }
            None => json!({ "ok": false, "code": "NOT_FOUND", "error": format!("Approval ID not found: {approval_id}") }),
        }
    }

    #[cfg(test)]
    pub(crate) fn get_status(&self, approval_id: &str) -> Value {
        let now = now_epoch_f64();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_locked(&mut entries, &mut dedup, now);
        match entries.get(approval_id) {
            Some(e) => json!({
                "ok": true,
                "approvalId": e.id,
                "tool": e.tool,
                "target": e.target,
                "status": e.decision.as_str(),
                "expiresInSecs": (e.expires_at - now).max(0.0).round() as u64,
            }),
            None => json!({ "ok": false, "code": "NOT_FOUND", "error": format!("Approval ID not found: {approval_id}") }),
        }
    }

    /// Submits a non-blocking approval request (or coalesces into an existing pending one).
    /// Returns immediately in <5ms; never blocks the caller worker thread.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn submit_non_blocking(
        self: &Arc<Self>,
        cmd_tx: &mpsc::Sender<McpPetCommand>,
        session_id: &str,
        tool: &str,
        canonical_target: &str,
        args_json: &str,
        detail: &str,
        summary: &str,
        persist_ctx: Option<(Arc<AssistantStore>, String, String)>,
        user_away_override: Option<bool>,
    ) -> Value {
        let user_away = user_away_override.unwrap_or_else(is_user_away_for_approval);
        if user_away {
            return json!({
                "ok": false,
                "code": "USER_AWAY_APPROVAL_DEFERRED",
                "error": "User is AFK or workstation is locked; manual approval deferred.",
                "tool": tool,
                "target": canonical_target,
            });
        }

        let now = now_epoch_f64();
        let dedup_key = Self::compute_dedup_key(session_id, tool, canonical_target, args_json);

        let approval_id = {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
            Self::prune_locked(&mut entries, &mut dedup, now);

            if let Some(existing_id) = dedup.get(&dedup_key).cloned() {
                if let Some(existing) = entries.get(&existing_id) {
                    if existing.decision == ApprovalDecision::Approved {
                        entries.remove(&existing_id);
                        dedup.remove(&dedup_key);
                        return json!({
                            "ok": true,
                            "code": "APPROVED",
                            "approvalId": existing_id,
                            "status": "approved",
                        });
                    }
                    if existing.decision == ApprovalDecision::Pending {
                        return json!({
                            "ok": false,
                            "code": "APPROVAL_PENDING",
                            "approvalId": existing.id,
                            "coalesced": true,
                            "status": "pending",
                            "expiresInSecs": (existing.expires_at - now).max(0.0).round() as u64,
                        });
                    }
                }
            }

            let pending_count = entries.values().filter(|e| e.decision == ApprovalDecision::Pending).count();
            if pending_count >= MAX_PENDING_APPROVALS {
                return json!({
                    "ok": false,
                    "code": "BUSY",
                    "error": format!("MAX_PENDING_APPROVALS ({MAX_PENDING_APPROVALS}) reached; wait for existing prompts"),
                });
            }

            let id = new_id("appr");
            let entry = PendingEntry {
                id: id.clone(),
                session_id: session_id.trim().to_string(),
                dedup_key: dedup_key.clone(),
                tool: tool.to_string(),
                target: canonical_target.to_string(),
                expires_at: now + APPROVAL_TTL_SECS,
                decision: ApprovalDecision::Pending,
            };
            entries.insert(id.clone(), entry);
            dedup.insert(dedup_key.clone(), id.clone());
            id
        };

        let (reply_tx, reply_rx) = mpsc::channel::<String>();
        let payload = json!({
            "id": approval_id,
            "tool": tool,
            "target": canonical_target,
            "detail": detail,
            "summary": summary,
            "kind": "risky",
            "source": "mcp",
            "forcePrompt": true,
            "createdAt": now * 1000.0,
            "expiresAt": (now + APPROVAL_TTL_SECS) * 1000.0,
        });

        if cmd_tx.send(McpPetCommand::RequestApproval { payload, reply_tx }).is_err() {
            // Channel-error auto-heal: immediately remove pending entry so no slot leaks.
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
            entries.remove(&approval_id);
            if dedup.get(&dedup_key).is_some_and(|v| v == &approval_id) {
                dedup.remove(&dedup_key);
            }
            return json!({
                "ok": false,
                "code": "APPROVAL_CHANNEL_UNAVAILABLE",
                "error": "Approval UI channel unavailable",
            });
        }

        let broker = Arc::clone(self);
        let id_bg = approval_id.clone();
        let tool_bg = tool.to_string();
        let target_bg = canonical_target.to_string();
        // L5-03: Handle spawn failure by immediately cleaning up pending entry so no slot leaks.
        let spawn_res = std::thread::Builder::new()
            .name(format!("ApprWait-{id_bg}"))
            .stack_size(256 * 1024)
            .spawn(move || {
                let dec = match reply_rx.recv_timeout(Duration::from_secs(APPROVAL_TTL_SECS as u64)) {
                    Ok(d) if matches!(d.as_str(), "allow" | "allow_always" | "allow_folder") => {
                        if let Some((store, ws_id, cwd)) = persist_ctx {
                            if !ws_id.is_empty() {
                                if d == "allow_always" {
                                    let _ = store.add_saved_allow_rule(&ws_id, &tool_bg, &target_bg, &cwd);
                                } else if d == "allow_folder" {
                                    let rule_target = if tool_supports_folder_rule(&tool_bg) {
                                        let p = Path::new(&target_bg);
                                        let folder_str = if p.is_dir() {
                                            target_bg.clone()
                                        } else {
                                            p.parent()
                                                .map(|parent| parent.to_string_lossy().to_string())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| target_bg.clone())
                                        };
                                        let trimmed = folder_str.trim_end_matches(['\\', '/']);
                                        if trimmed.len() <= 2 && trimmed.ends_with(':') {
                                            target_bg.clone()
                                        } else {
                                            format!("{trimmed}\\*")
                                        }
                                    } else {
                                        target_bg.clone()
                                    };
                                    let _ = store.add_saved_allow_rule(&ws_id, &tool_bg, &rule_target, &cwd);
                                }
                            }
                        }
                        ApprovalDecision::Approved
                    }
                    Ok(_) => ApprovalDecision::Denied,
                    Err(_) => ApprovalDecision::Expired,
                };
                let mut entries = broker.entries.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(e) = entries.get_mut(&id_bg) {
                    if e.decision == ApprovalDecision::Pending {
                        e.decision = dec;
                    }
                }
            });
        if spawn_res.is_err() {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut dedup = self.dedup_index.lock().unwrap_or_else(|e| e.into_inner());
            entries.remove(&approval_id);
            if dedup.get(&dedup_key).is_some_and(|v| v == &approval_id) {
                dedup.remove(&dedup_key);
            }
            return json!({
                "ok": false,
                "code": "APPROVAL_SPAWN_FAILED",
                "error": "Failed to spawn approval watcher thread",
            });
        }

        json!({
            "ok": false,
            "code": "APPROVAL_PENDING",
            "approvalId": approval_id,
            "coalesced": false,
            "status": "pending",
            "expiresInSecs": APPROVAL_TTL_SECS as u64,
        })
    }
}

#[cfg(windows)]
fn is_user_away_for_approval() -> bool {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: Valid initialized LASTINPUTINFO struct.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return false;
    }
    let now_tick = unsafe { GetTickCount() };
    let idle_ms = now_tick.wrapping_sub(info.dwTime) as u64;
    idle_ms >= AFK_IDLE_THRESHOLD_MS
}

#[cfg(not(windows))]
fn is_user_away_for_approval() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_p15_approval_broker_dedup_afk_channel_cleanup_and_session_reap() {
        let (tx, _rx) = mpsc::channel();
        let broker = Arc::new(ApprovalBroker::new());

        // 1. AFK fast-fail
        let afk = broker.submit_non_blocking(
            &tx, "sess1", "ws_write_file", "D:\\a.txt", "{}", "d", "s", None, Some(true),
        );
        assert_eq!(afk["code"], "USER_AWAY_APPROVAL_DEFERRED");

        // 2. Non-blocking submit + dedup/coalesce returns SAME approvalId
        let r1 = broker.submit_non_blocking(
            &tx, "sess1", "ws_write_file", "D:\\a.txt", "{}", "d", "s", None, Some(false),
        );
        assert_eq!(r1["code"], "APPROVAL_PENDING");
        assert_eq!(r1["coalesced"], false);
        let id1 = r1["approvalId"].as_str().unwrap().to_string();

        let r2 = broker.submit_non_blocking(
            &tx, "sess1", "ws_write_file", "D:\\a.txt", "{}", "d", "s", None, Some(false),
        );
        assert_eq!(r2["code"], "APPROVAL_PENDING");
        assert_eq!(r2["coalesced"], true);
        assert_eq!(r2["approvalId"], id1);

        // 3. Session delete auto-heal removes pending entry
        broker.reap_session("sess1");
        let st = broker.get_status(&id1);
        assert_eq!(st["code"], "NOT_FOUND");

        // 4. Channel error cleans up slot immediately
        let (tx_dead, rx_dead) = mpsc::channel();
        drop(rx_dead);
        let dead_res = broker.submit_non_blocking(
            &tx_dead, "sess2", "ws_write_file", "D:\\b.txt", "{}", "d", "s", None, Some(false),
        );
        assert_eq!(dead_res["code"], "APPROVAL_CHANNEL_UNAVAILABLE");
        assert!(broker.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn test_phase_b_expire_paused_cleans_abandoned_approvals() {
        let broker = Arc::new(ApprovalBroker::new());
        let (tx, _rx) = mpsc::channel();
        let r = broker.submit_non_blocking(
            &tx, "sess_exp", "ws_write_file", r"D:\c.txt", "{}", "d", "s", None, Some(false),
        );
        assert_eq!(r["code"], "APPROVAL_PENDING");
        let id = r["approvalId"].as_str().unwrap().to_string();
        let expires_at = broker.entries.lock().unwrap().get(&id).unwrap().expires_at;
        assert_eq!(broker.expire_paused_at(expires_at - 1.0), 0);
        assert_eq!(broker.expire_paused_at(expires_at + 1.0), 1);
        assert_eq!(broker.entries.lock().unwrap().get(&id).unwrap().decision, ApprovalDecision::Expired);
        // After grace window (+60s), stale entry is removed completely.
        assert_eq!(broker.expire_paused_at(expires_at + 61.0), 1);
        assert!(broker.entries.lock().unwrap().is_empty());
    }
}
