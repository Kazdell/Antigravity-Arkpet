use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use crate::core::assistant::now_epoch_f64;

use super::{lock_mutex, McpState};

pub(super) const MAX_CONCURRENT_CHATS: usize = 64;
pub(super) const MAX_CMDS_PER_CHAT_PER_MIN: usize = 360;
pub(super) const MAX_ANON_CMDS_PER_MIN: usize = 240;
pub(super) const MAX_GLOBAL_CMDS_PER_MIN: usize = 4800;
pub(super) const MAX_INFLIGHT_PER_SESSION: usize = 8;
pub(super) const MAX_INFLIGHT_ANON_SESSION: usize = 16;

pub(super) struct SessionInflightGuard<'a> {
    state: &'a McpState,
    bucket: String,
}

impl<'a> SessionInflightGuard<'a> {
    pub(super) fn try_acquire(state: &'a McpState, session_id: &str) -> Result<Self, (String, u64)> {
        let trimmed = if session_id.trim().starts_with("ephem_") { "" } else { session_id.trim() };
        let is_anon = trimmed.is_empty();
        let bucket = if is_anon {
            "__anon__".to_string()
        } else {
            trimmed.to_string()
        };
        let limit = if is_anon {
            MAX_INFLIGHT_ANON_SESSION
        } else {
            MAX_INFLIGHT_PER_SESSION
        };
        let mut map = lock_mutex(&state.session_inflight);
        let cur = map.get(&bucket).copied().unwrap_or(0);
        if cur >= limit {
            let msg = if is_anon {
                format!("Too many concurrent anonymous MCP requests (max {limit})")
            } else {
                format!("Too many concurrent MCP requests for this session (max {limit})")
            };
            return Err((msg, 2));
        }
        map.insert(bucket.clone(), cur + 1);
        Ok(Self { state, bucket })
    }
}

impl Drop for SessionInflightGuard<'_> {
    fn drop(&mut self) {
        let mut map = lock_mutex(&self.state.session_inflight);
        if let Some(cur) = map.get_mut(&self.bucket) {
            if *cur <= 1 {
                map.remove(&self.bucket);
            } else {
                *cur -= 1;
            }
        }
    }
}

const RATE_WINDOW_SECS: f64 = 60.0;

#[derive(Default)]
pub(super) struct ToolRateLimiter {
    global: VecDeque<f64>,
    by_chat: HashMap<String, VecDeque<f64>>,
    prune_tick: u32,
}

impl McpState {
    /// L1-24: Resolve client rate-limit source key safely behind Tailscale Funnel.
    /// Only trusts the right-most valid IP in `X-Forwarded-For` when peer is loopback,
    /// `trust_tailscale_funnel` is enabled, and `Tailscale-Funnel-Request: ?1` is present.
    pub(super) fn extract_client_source_key(
        peer_ip: Option<std::net::IpAddr>,
        xff: &str,
        funnel_hdr: &str,
        trust_funnel: bool,
    ) -> String {
        if peer_ip.is_some_and(|ip| ip.is_loopback())
            && trust_funnel
            && funnel_hdr.trim() == "?1"
        {
            for part in xff.rsplit(',') {
                let cand = part.trim();
                if let Ok(ip) = cand.parse::<std::net::IpAddr>() {
                    return format!("funnel:{ip}");
                }
            }
            return "funnel:unknown".to_string();
        }
        match peer_ip {
            Some(ip) => format!("local:{ip}"),
            None => "local:unknown".to_string(),
        }
    }

    pub(super) fn client_source_key(&self, req: &super::http_transport::HttpRequest) -> String {
        let xff = req.header("X-Forwarded-For");
        let funnel_hdr = req.header("Tailscale-Funnel-Request");
        let trust_funnel = self.store.get_mcp_config().get("tunnelMode").and_then(|v| v.as_str()) == Some("tailscale");
        Self::extract_client_source_key(req.peer_ip(), &xff, &funnel_hdr, trust_funnel)
    }

    pub(super) fn check_passcode_rate_limit_for(&self, key: &str) -> bool {
        let now = now_epoch_f64();
        let mut g = lock_mutex(&self.auth_fail_state);
        if let Some(entry) = g.get_mut(key) {
            if entry.1 > now {
                return false;
            }
            if entry.1 > 0.0 && entry.1 <= now {
                *entry = (0, 0.0);
            }
        }
        true
    }

    pub(super) fn record_passcode_result_for(&self, key: &str, ok: bool) {
        const MAX_AUTH_FAIL_KEYS: usize = 256;
        let now = now_epoch_f64();
        let mut g = lock_mutex(&self.auth_fail_state);
        if ok {
            g.remove(key);
            return;
        }
        if !g.contains_key(key) && g.len() >= MAX_AUTH_FAIL_KEYS {
            g.retain(|_, (_, until)| *until > now);
            if g.len() >= MAX_AUTH_FAIL_KEYS {
                if let Some(oldest) = g.keys().next().cloned() {
                    g.remove(&oldest);
                }
            }
        }
        let entry = g.entry(key.to_string()).or_insert((0, 0.0));
        entry.0 = entry.0.saturating_add(1);
        if entry.0 >= 5 {
            entry.1 = now + RATE_WINDOW_SECS;
        }
    }

    fn check_rate_bucket(bucket: &Mutex<VecDeque<f64>>, limit: usize) -> bool {
        let now = now_epoch_f64();
        let mut g = lock_mutex(bucket);
        while let Some(&front) = g.front() {
            if now - front > RATE_WINDOW_SECS {
                g.pop_front();
            } else {
                break;
            }
        }
        if g.len() >= limit {
            return false;
        }
        g.push_back(now);
        true
    }

    pub(super) fn check_register_rate(&self) -> bool {
        Self::check_rate_bucket(&self.register_timestamps, 60)
    }

    pub(super) fn check_authorize_rate(&self) -> bool {
        Self::check_rate_bucket(&self.authorize_timestamps, 60)
    }

    pub(super) fn check_token_rate(&self) -> bool {
        Self::check_rate_bucket(&self.token_timestamps, 240)
    }

    fn prune_queue(q: &mut VecDeque<f64>, now: f64) {
        while let Some(&front) = q.front() {
            if now - front > RATE_WINDOW_SECS {
                q.pop_front();
            } else {
                break;
            }
        }
    }

    fn compute_retry_after_secs(q: &VecDeque<f64>, now: f64) -> u64 {
        let Some(&oldest) = q.front() else {
            return 1;
        };
        let remaining = (RATE_WINDOW_SECS - (now - oldest)).ceil();
        if !remaining.is_finite() {
            return 5;
        }
        (remaining as i64).clamp(1, 60) as u64
    }

    pub(super) fn check_tool_cmd_rate(&self, session_id: &str, count: usize) -> Result<(), (String, u64)> {
        if count == 0 {
            return Ok(());
        }
        let now = now_epoch_f64();
        let mut st = lock_mutex(&self.tool_rate_limiter);
        Self::prune_queue(&mut st.global, now);
        if st.global.len().saturating_add(count) > MAX_GLOBAL_CMDS_PER_MIN {
            let retry_after = Self::compute_retry_after_secs(&st.global, now);
            return Err((
                format!(
                    "Global MCP command limit exceeded (max {MAX_GLOBAL_CMDS_PER_MIN}/min across {MAX_CONCURRENT_CHATS} chats)"
                ),
                retry_after,
            ));
        }
        let sid_trimmed = if session_id.trim().starts_with("ephem_") { "" } else { session_id.trim() };
        let is_anon = sid_trimmed.is_empty();
        let bucket_key = if is_anon { "__anon__" } else { sid_trimmed };
        let chat_limit = if is_anon {
            MAX_ANON_CMDS_PER_MIN
        } else {
            MAX_CMDS_PER_CHAT_PER_MIN
        };
        st.prune_tick = st.prune_tick.wrapping_add(1);
        if st.prune_tick.is_multiple_of(64) || st.by_chat.len() > MAX_CONCURRENT_CHATS + 8 {
            st.by_chat.retain(|_, q| {
                Self::prune_queue(q, now);
                !q.is_empty()
            });
        }
        let (cur_len, retry_after) = st
            .by_chat
            .get_mut(bucket_key)
            .map(|q| {
                Self::prune_queue(q, now);
                (q.len(), Self::compute_retry_after_secs(q, now))
            })
            .unwrap_or((0, 1));
        if cur_len.saturating_add(count) > chat_limit {
            let msg = if is_anon {
                format!("Anonymous MCP command limit exceeded (max {MAX_ANON_CMDS_PER_MIN}/min)")
            } else {
                format!("Chat command limit exceeded (max {MAX_CMDS_PER_CHAT_PER_MIN}/min per chat)")
            };
            return Err((msg, retry_after));
        }
        let entry = st.by_chat.entry(bucket_key.to_string()).or_default();
        for _ in 0..count {
            entry.push_back(now);
        }
        for _ in 0..count {
            st.global.push_back(now);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use crate::core::assistant::AssistantStore;

    #[test]
    fn test_dynamic_retry_after_and_2x_rate_limit_messages() {
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_rl_dyn_{}",
            crate::core::assistant::new_id("rl")
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        for _ in 0..MAX_ANON_CMDS_PER_MIN {
            assert!(state.check_tool_cmd_rate("", 1).is_ok());
        }
        let (msg, retry) = state.check_tool_cmd_rate("", 1).unwrap_err();
        assert!(msg.contains("240/min"), "unexpected msg: {msg}");
        assert!((1..=60).contains(&retry), "retry_after out of bounds: {retry}");

        // Verify compute_retry_after_secs clamping directly
        let mut q = VecDeque::new();
        q.push_back(1000.0);
        assert_eq!(McpState::compute_retry_after_secs(&q, 1055.2), 5);
        assert_eq!(McpState::compute_retry_after_secs(&q, 1000.0), 60);
        assert_eq!(McpState::compute_retry_after_secs(&q, 1059.9), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_m4_per_session_inflight_raii_guard_and_anon_bucket_cap() {
        let dir = std::env::temp_dir().join(format!(
            "rust_pet_m4_inflight_{}",
            crate::core::assistant::new_id("m4")
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store = Arc::new(AssistantStore::load(&dir));
        let (tx, _rx) = mpsc::channel();
        let state = McpState::new_for_test(store, tx);

        assert_eq!(MAX_INFLIGHT_PER_SESSION, 8);
        assert_eq!(MAX_INFLIGHT_ANON_SESSION, 16);

        let mut guards = Vec::new();
        for _ in 0..MAX_INFLIGHT_PER_SESSION {
            guards.push(SessionInflightGuard::try_acquire(&state, "sess_a").unwrap());
        }
        let err = SessionInflightGuard::try_acquire(&state, "sess_a").err().unwrap();
        assert_eq!(err.1, 2);

        // Independent session is unaffected
        let g_b = SessionInflightGuard::try_acquire(&state, "sess_b").unwrap();
        drop(g_b);

        // Dropping one guard frees the slot immediately
        guards.pop();
        assert!(SessionInflightGuard::try_acquire(&state, "sess_a").is_ok());
        drop(guards);
        assert!(lock_mutex(&state.session_inflight).is_empty());

        // Anonymous bucket has its own cap = MAX_CONCURRENT_CODE_EXEC / 2 = 5
        let mut anon_guards = Vec::new();
        for _ in 0..MAX_INFLIGHT_ANON_SESSION {
            anon_guards.push(SessionInflightGuard::try_acquire(&state, "").unwrap());
        }
        let anon_err = SessionInflightGuard::try_acquire(&state, "").err().unwrap();
        assert_eq!(anon_err.1, 2);
        drop(anon_guards);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
