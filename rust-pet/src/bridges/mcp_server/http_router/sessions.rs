//! MCP Active Sessions & Connection Manager backend (Track C / v0.8.15-v0.8.16).
//!
//! - Uses opaque monotonic `session_handle: u64` for Studio UI / `HitCmd` so raw
//!   `Mcp-Session-Id` tokens never leave the server boundary.
//! - Enforces 2-phase lock ordering: mutate `session_security` -> `drop(sec)` ->
//!   batch disk persistence, spill cleanup, job/approval reap, SSE wakeup, and audit log.
//! - Strictly separates `Prune Dead` (does NOT record in `revoked_sessions`, preserving
//!   `M4-3.2b` rehydration for compacted chats) from manual `Revoke` (DOES record in
//!   `revoked_sessions`, blocking rehydration).

use std::sync::atomic::Ordering;

use serde_json::Value;

use crate::core::assistant::{now_epoch_f64, MCP_SESSION_TTL_SEC};

use super::super::{lock_mutex, read_rwlock, write_rwlock, McpState, SessionMeta, SessionSecurityState};
use super::record_revoked_session_at;

pub(crate) const ACTIVE_SESSION_SECS: f64 = 300.0;
pub(crate) const DEAD_ZERO_CALL_SESSION_SECS: f64 = 900.0;
pub(crate) const DEAD_SESSION_SECS: f64 = 21_600.0;
pub(crate) const FALLBACK_CLIENT_LABEL: &str = "Restored session";
const MAX_CLIENT_LABEL_CHARS: usize = 48;
const MAX_WORKSPACE_LABEL_CHARS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSessionStatus {
    Active,
    Idle,
    Dead,
}

#[derive(Debug, Clone)]
pub struct McpSessionSnapshot {
    pub session_handle: u64,
    pub masked_id: String,
    pub client_label: String,
    pub workspace_label: String,
    pub status: McpSessionStatus,
    pub created_at: f64,
    pub last_seen: f64,
    pub call_count: u64,
    pub last_tool: String,
    pub via_funnel: bool,
    pub via_relay: bool,
    pub live_sse_count: usize,
}

pub(in crate::bridges::mcp_server) fn sanitize_client_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.chars().take(MAX_CLIENT_LABEL_CHARS).collect()
}

pub(crate) fn sanitize_workspace_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.chars().take(MAX_WORKSPACE_LABEL_CHARS).collect()
}

pub fn build_session_display_name(
    handle: u64,
    client_label: &str,
    via_funnel: bool,
    via_relay: bool,
    workspace_label: &str,
    lang: &str,
) -> String {
    let clean_client = sanitize_client_label(client_label);
    let via_cloud = via_funnel || via_relay;
    let normalized_client = if clean_client.is_empty()
        || clean_client.eq_ignore_ascii_case(FALLBACK_CLIENT_LABEL)
    {
        crate::core::i18n::tr(lang, "Phiên khôi phục", "Restored session", "已恢复会话").to_string()
    } else if via_cloud
        && (clean_client.eq_ignore_ascii_case("Google")
            || clean_client.eq_ignore_ascii_case("OpenAuth")
            || clean_client.to_ascii_lowercase().starts_with("google/"))
    {
        "Gemini".to_string()
    } else {
        clean_client
    };
    let route = if via_relay { "Relay" } else if via_funnel { "Funnel" } else { "Local" };
    let ws = sanitize_workspace_label(workspace_label);
    if ws.is_empty() {
        format!("#{handle} · {normalized_client} ({route})")
    } else {
        format!("#{handle} · {normalized_client} ({route}) · {ws}")
    }
}

pub(in crate::bridges::mcp_server) fn mask_session_id(sid: &str) -> String {
    let s = sid.trim();
    if s.is_empty() {
        return "—".to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 12 {
        return format!("{}…", chars.iter().take(4).collect::<String>());
    }
    let prefix: String = chars.iter().take(8).collect();
    let suffix: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{prefix}…{suffix}")
}

pub(in crate::bridges::mcp_server) fn fallback_last_seen_from_exp(exp: f64, boot_epoch: f64) -> f64 {
    (exp - MCP_SESSION_TTL_SEC).max(boot_epoch).max(0.0)
}

fn server_boot_epoch(state: &McpState, now: f64) -> f64 {
    (now - state.started_at.elapsed().as_secs_f64()).max(0.0)
}

fn active_workspace_label(state: &McpState) -> String {
    state
        .store
        .active_workspace()
        .map(|w| sanitize_workspace_label(&w.name))
        .unwrap_or_default()
}

pub(in crate::bridges::mcp_server) fn classify_session_status(
    now: f64,
    last_seen: f64,
    live_sse: usize,
    epoch_ok: bool,
    call_count: u64,
) -> McpSessionStatus {
    if !epoch_ok {
        return McpSessionStatus::Dead;
    }
    let age = (now - last_seen).max(0.0);
    let dead_after = if call_count == 0 { DEAD_ZERO_CALL_SESSION_SECS } else { DEAD_SESSION_SECS };
    if live_sse == 0 && age > dead_after {
        return McpSessionStatus::Dead;
    }
    if live_sse > 0 || age <= ACTIVE_SESSION_SECS {
        return McpSessionStatus::Active;
    }
    McpSessionStatus::Idle
}

pub fn format_relative_age(delta_secs: i64) -> String {
    let d = delta_secs.max(0);
    if d < 60 {
        format!("{d}s")
    } else if d < 3600 {
        format!("{}m", d / 60)
    } else if d < 86_400 {
        format!("{}h", d / 3600)
    } else {
        format!("{}d", d / 86_400)
    }
}

pub(super) fn extract_init_client_label(body: &Value, user_agent: &str) -> String {
    if let Some(name) = body.pointer("/params/clientInfo/name").and_then(|v| v.as_str()) {
        let s = sanitize_client_label(name);
        if !s.is_empty() {
            return s;
        }
    }
    let ua = sanitize_client_label(user_agent);
    if !ua.is_empty() {
        return ua;
    }
    FALLBACK_CLIENT_LABEL.to_string()
}

pub(in crate::bridges::mcp_server) fn alloc_session_meta_locked(
    sec: &mut SessionSecurityState,
    sid: &str,
    now: f64,
    label: &str,
    via_funnel: bool,
    via_relay: bool,
) -> u64 {
    let clean_label = {
        let s = sanitize_client_label(label);
        if s.is_empty() { FALLBACK_CLIENT_LABEL.to_string() } else { s }
    };
    if let Some(meta) = sec.session_meta.get_mut(sid) {
        if meta.client_label.is_empty() || meta.client_label == FALLBACK_CLIENT_LABEL {
            meta.client_label = clean_label;
        }
        meta.last_seen = meta.last_seen.max(now);
        meta.via_funnel |= via_funnel;
        meta.via_relay |= via_relay;
        return meta.session_handle;
    }
    let handle = sec.next_session_handle.max(1);
    sec.next_session_handle = handle.saturating_add(1);
    sec.session_meta.insert(
        sid.to_string(),
        SessionMeta {
            session_handle: handle,
            client_label: clean_label,
            workspace_label: String::new(),
            created_at: now,
            last_seen: now,
            call_count: 0,
            last_tool: String::new(),
            via_funnel,
            via_relay,
            live_sse_count: 0,
        },
    );
    handle
}

pub(super) fn record_session_meta_on_init(
    state: &McpState,
    sid: &str,
    body: &Value,
    user_agent: &str,
    via_funnel: bool,
    via_relay: bool,
) {
    if sid.trim().is_empty() {
        return;
    }
    let now = now_epoch_f64();
    let label = extract_init_client_label(body, user_agent);
    let ws_label = active_workspace_label(state);
    {
        let mut sec = write_rwlock(&state.session_security);
        let _ = alloc_session_meta_locked(&mut sec, sid, now, &label, via_funnel, via_relay);
        if let Some(meta) = sec.session_meta.get_mut(sid) {
            if !ws_label.is_empty() {
                meta.workspace_label = ws_label;
            }
        }
    }
    state.bump_status_seq_throttled();
}

pub(super) fn touch_session_activity(
    state: &McpState,
    sid: &str,
    body_opt: Option<&Value>,
    user_agent: &str,
    via_funnel: bool,
    via_relay: bool,
) {
    let sid_t = sid.trim();
    if sid_t.is_empty() {
        return;
    }
    let now = now_epoch_f64();
    let method = body_opt
        .and_then(|b| b.get("method"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let tool_name = if method == "tools/call" {
        body_opt
            .and_then(|b| b.pointer("/params/name"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
    } else {
        ""
    };
    let ws_label = active_workspace_label(state);
    if method != "tools/call" {
        let sec = read_rwlock(&state.session_security);
        if let Some(m) = sec.session_meta.get(sid_t) {
            let route_ok = (!via_funnel || m.via_funnel) && (!via_relay || m.via_relay);
            let ws_ok = ws_label.is_empty() || m.workspace_label == ws_label;
            let label_ok = !m.client_label.is_empty() && m.client_label != FALLBACK_CLIENT_LABEL;
            if route_ok && ws_ok && label_ok && (now - m.last_seen) < 1.0 {
                return;
            }
        }
    }
    let mut ua_label: Option<String> = None;
    {
        let mut sec = write_rwlock(&state.session_security);
        let needs_label = sec
            .session_meta
            .get(sid_t)
            .is_none_or(|m| m.client_label.is_empty() || m.client_label == FALLBACK_CLIENT_LABEL);
        let fallback_label = if needs_label {
            ua_label.get_or_insert_with(|| sanitize_client_label(user_agent)).as_str()
        } else {
            ""
        };
        let _ = alloc_session_meta_locked(&mut sec, sid_t, now, fallback_label, via_funnel, via_relay);
        if let Some(meta) = sec.session_meta.get_mut(sid_t) {
            meta.last_seen = meta.last_seen.max(now);
            meta.via_funnel |= via_funnel;
            meta.via_relay |= via_relay;
            if !ws_label.is_empty() {
                meta.workspace_label = ws_label;
            }
            if method == "tools/call" {
                meta.call_count = meta.call_count.saturating_add(1);
                if !tool_name.is_empty() {
                    meta.last_tool = sanitize_client_label(tool_name);
                }
            }
            if !fallback_label.is_empty()
                && (meta.client_label.is_empty() || meta.client_label == FALLBACK_CLIENT_LABEL)
            {
                meta.client_label = fallback_label.to_string();
            }
        }
    }
}

fn effective_last_seen_for_entry(meta: Option<&SessionMeta>, exp: f64, boot_epoch: f64) -> f64 {
    let fb = fallback_last_seen_from_exp(exp, boot_epoch);
    match meta {
        Some(m) => {
            if m.call_count == 0 && m.client_label == FALLBACK_CLIENT_LABEL {
                m.last_seen.max(fb)
            } else {
                m.last_seen
            }
        }
        None => fb,
    }
}

fn status_sort_rank(status: McpSessionStatus) -> u8 {
    match status {
        McpSessionStatus::Active => 0,
        McpSessionStatus::Idle => 1,
        McpSessionStatus::Dead => 2,
    }
}

pub(in crate::bridges::mcp_server) fn list_sessions_at(
    state: &McpState,
    now: f64,
    current_epoch: u64,
) -> Vec<McpSessionSnapshot> {
    let boot_epoch = server_boot_epoch(state, now);
    // Lazily ensure every active session loaded from disk has a valid session_handle >= 1 (P1-A).
    let needs_backfill = {
        let sec = read_rwlock(&state.session_security);
        sec.active_sessions
            .keys()
            .any(|sid| sec.session_meta.get(sid).is_none_or(|m| m.session_handle == 0))
    };
    if needs_backfill {
        let mut sec = write_rwlock(&state.session_security);
        let missing: Vec<(String, f64)> = sec
            .active_sessions
            .iter()
            .filter(|(sid, _)| sec.session_meta.get(*sid).is_none_or(|m| m.session_handle == 0))
            .map(|(sid, &exp)| (sid.clone(), exp))
            .collect();
        for (sid, exp) in missing {
            let ts = fallback_last_seen_from_exp(exp, boot_epoch);
            let _ = alloc_session_meta_locked(&mut sec, &sid, ts, FALLBACK_CLIENT_LABEL, false, false);
        }
    }

    let sec = read_rwlock(&state.session_security);
    let mut out = Vec::with_capacity(sec.active_sessions.len());
    for (sid, &exp) in &sec.active_sessions {
        let epoch_ok = sec.session_epochs.get(sid).is_none_or(|&ep| ep == current_epoch)
            && exp > now;
        let meta = sec.session_meta.get(sid);
        let last_seen = effective_last_seen_for_entry(meta, exp, boot_epoch);
        let (handle, label, ws_label, created_at, call_count, last_tool, via_funnel, via_relay, live_sse) =
            match meta {
                Some(m) => (
                    m.session_handle,
                    if m.client_label.is_empty() {
                        FALLBACK_CLIENT_LABEL.to_string()
                    } else {
                        m.client_label.clone()
                    },
                    m.workspace_label.clone(),
                    m.created_at,
                    m.call_count,
                    m.last_tool.clone(),
                    m.via_funnel,
                    m.via_relay,
                    m.live_sse_count,
                ),
                None => (
                    0,
                    FALLBACK_CLIENT_LABEL.to_string(),
                    String::new(),
                    last_seen,
                    0,
                    String::new(),
                    false,
                    false,
                    0,
                ),
            };
        out.push(McpSessionSnapshot {
            session_handle: handle,
            masked_id: mask_session_id(sid),
            client_label: label,
            workspace_label: ws_label,
            status: classify_session_status(now, last_seen, live_sse, epoch_ok, call_count),
            created_at,
            last_seen,
            call_count,
            last_tool,
            via_funnel,
            via_relay,
            live_sse_count: live_sse,
        });
    }
    out.sort_by(|a, b| {
        status_sort_rank(a.status)
            .cmp(&status_sort_rank(b.status))
            .then_with(|| b.last_seen.total_cmp(&a.last_seen))
            .then_with(|| b.created_at.total_cmp(&a.created_at))
            .then_with(|| b.session_handle.cmp(&a.session_handle))
    });
    out
}

/// Phase-1/Phase-2 dead session pruning.
/// IMPORTANT: Intentionally does NOT insert into `revoked_sessions` so compacted chats
/// with a valid `authEpoch = 2` Bearer token can seamlessly rehydrate under `M4-3.2b`.
pub(in crate::bridges::mcp_server) fn prune_dead_sessions_at(
    state: &McpState,
    now: f64,
    current_epoch: u64,
    record_ui_log: bool,
) -> usize {
    let boot_epoch = server_boot_epoch(state, now);
    let dead_sids: Vec<String> = {
        let mut sec = write_rwlock(&state.session_security);
        let candidates: Vec<String> = sec
            .active_sessions
            .iter()
            .filter_map(|(sid, &exp)| {
                let epoch_ok =
                    sec.session_epochs.get(sid).is_none_or(|&ep| ep == current_epoch) && exp > now;
                let meta = sec.session_meta.get(sid);
                let last_seen = effective_last_seen_for_entry(meta, exp, boot_epoch);
                let live_sse = meta.map(|m| m.live_sse_count).unwrap_or(0);
                let call_count = meta.map(|m| m.call_count).unwrap_or(0);
                (classify_session_status(now, last_seen, live_sse, epoch_ok, call_count)
                    == McpSessionStatus::Dead)
                    .then(|| sid.clone())
            })
            .collect();
        for sid in &candidates {
            sec.active_sessions.remove(sid);
            sec.session_epochs.remove(sid);
            sec.session_principals.remove(sid);
            sec.session_meta.remove(sid);
        }
        candidates
    };
    if dead_sids.is_empty() {
        return 0;
    }
    let count = dead_sids.len();
    state.store.remove_mcp_sessions_batch(&dead_sids);
    for sid in &dead_sids {
        state.spill_store.remove_by_session(sid);
        state.job_manager.reap_session_jobs(sid);
        state.approval_broker.reap_session(sid);
    }
    {
        let _g = lock_mutex(&state.sse_wake_lock);
        state.sse_wake_cv.notify_all();
    }
    if record_ui_log {
        state.record_tool_log("session_prune", &format!("{count} dead"), "ok");
    } else {
        crate::core::record_diagnostic("mcp", &format!("auto-prune removed {count} dead session(s)"));
    }
    state.bump_status_seq();
    count
}

/// Manual session revocation by opaque `session_handle`.
/// Records the session in `revoked_sessions` to block `M4-3.2b` rehydration,
/// wakes SSE loops immediately, and cleans spill/job/approval state outside the lock.
pub(in crate::bridges::mcp_server) fn revoke_session_by_handle_at(
    state: &McpState,
    handle: u64,
    now: f64,
) -> bool {
    if handle == 0 {
        return false;
    }
    let revoked_sid = {
        let mut sec = write_rwlock(&state.session_security);
        let found = sec
            .session_meta
            .iter()
            .find(|(_, m)| m.session_handle == handle)
            .map(|(sid, _)| sid.clone());
        let Some(sid) = found else {
            return false;
        };
        sec.active_sessions.remove(&sid);
        sec.session_epochs.remove(&sid);
        sec.session_principals.remove(&sid);
        sec.session_meta.remove(&sid);
        record_revoked_session_at(&mut sec.revoked_sessions, &sid, now);
        sid
    };
    state.store.record_revoked_mcp_session(&revoked_sid);
    state.spill_store.remove_by_session(&revoked_sid);
    state.job_manager.reap_session_jobs(&revoked_sid);
    state.approval_broker.reap_session(&revoked_sid);
    {
        let _g = lock_mutex(&state.sse_wake_lock);
        state.sse_wake_cv.notify_all();
    }
    state.record_tool_log("session_revoke", &mask_session_id(&revoked_sid), "ok");
    state.status_seq.fetch_add(1, Ordering::Relaxed);
    true
}

pub(in crate::bridges::mcp_server) fn revoked_sessions_count(state: &McpState) -> usize {
    read_rwlock(&state.session_security).revoked_sessions.len()
}

#[cfg(test)]
pub(in crate::bridges::mcp_server) fn revoke_handle_for_sid(sid: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in sid.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h.max(1)
}

#[cfg(test)]
pub(in crate::bridges::mcp_server) fn unrevoke_session_by_handle(
    state: &McpState,
    handle: u64,
) -> bool {
    if handle == 0 {
        return false;
    }
    let removed_sid = {
        let mut sec = write_rwlock(&state.session_security);
        let found = sec
            .revoked_sessions
            .keys()
            .find(|sid| revoke_handle_for_sid(sid) == handle)
            .cloned();
        let Some(sid) = found else {
            return false;
        };
        sec.revoked_sessions.remove(&sid);
        sid
    };
    let _ = state.store.unrevoke_mcp_session(&removed_sid);
    state.bump_status_seq_throttled();
    true
}

pub(in crate::bridges::mcp_server) fn clear_all_revoked_sessions(state: &McpState) -> usize {
    let count = {
        let mut sec = write_rwlock(&state.session_security);
        let n = sec.revoked_sessions.len();
        sec.revoked_sessions.clear();
        n
    };
    let disk_cleared = state.store.clear_revoked_mcp_sessions();
    let total = count.max(disk_cleared);
    if total > 0 {
        state.record_tool_log("session_unrevoke", &format!("{total} restored"), "ok");
        state.bump_status_seq_throttled();
    }
    total
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
