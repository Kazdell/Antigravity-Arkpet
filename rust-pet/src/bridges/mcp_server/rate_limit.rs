use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use crate::core::assistant::now_epoch_f64;

use super::{lock_mutex, McpState};

pub(super) const MAX_CONCURRENT_CHATS: usize = 5;
pub(super) const MAX_CMDS_PER_CHAT_PER_MIN: usize = 36;
pub(super) const MAX_ANON_CMDS_PER_MIN: usize = 12;
pub(super) const MAX_GLOBAL_CMDS_PER_MIN: usize = 150;

#[derive(Default)]
pub(super) struct ToolRateLimiter {
    global: VecDeque<f64>,
    by_chat: HashMap<String, VecDeque<f64>>,
    prune_tick: u32,
}

impl McpState {
    pub(super) fn check_passcode_rate_limit(&self) -> bool {
        let now = now_epoch_f64();
        let mut g = lock_mutex(&self.auth_fail_state);
        if g.1 > now {
            return false;
        }
        if g.1 > 0.0 && g.1 <= now {
            *g = (0, 0.0);
        }
        true
    }

    pub(super) fn record_passcode_result(&self, ok: bool) {
        let now = now_epoch_f64();
        let mut g = lock_mutex(&self.auth_fail_state);
        if ok {
            *g = (0, 0.0);
        } else {
            g.0 = g.0.saturating_add(1);
            if g.0 >= 5 {
                g.1 = now + 60.0;
            }
        }
    }

    fn check_rate_bucket(bucket: &Mutex<VecDeque<f64>>, limit: usize) -> bool {
        let now = now_epoch_f64();
        let mut g = lock_mutex(bucket);
        while let Some(&front) = g.front() {
            if now - front > 60.0 {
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
        Self::check_rate_bucket(&self.register_timestamps, 30)
    }

    pub(super) fn check_authorize_rate(&self) -> bool {
        Self::check_rate_bucket(&self.authorize_timestamps, 30)
    }

    pub(super) fn check_token_rate(&self) -> bool {
        Self::check_rate_bucket(&self.token_timestamps, 120)
    }

    fn prune_queue(q: &mut VecDeque<f64>, now: f64) {
        while let Some(&front) = q.front() {
            if now - front > 60.0 {
                q.pop_front();
            } else {
                break;
            }
        }
    }

    pub(super) fn check_tool_cmd_rate(&self, session_id: &str, count: usize) -> Result<(), &'static str> {
        if count == 0 {
            return Ok(());
        }
        let now = now_epoch_f64();
        let mut st = lock_mutex(&self.tool_rate_limiter);
        Self::prune_queue(&mut st.global, now);
        if st.global.len().saturating_add(count) > MAX_GLOBAL_CMDS_PER_MIN {
            return Err("Global MCP command limit exceeded (max 150/min across 5 chats)");
        }
        let sid_trimmed = session_id.trim();
        let is_anon = sid_trimmed.is_empty();
        let bucket_key = if is_anon { "__anon__" } else { sid_trimmed };
        let chat_limit = if is_anon {
            MAX_ANON_CMDS_PER_MIN
        } else {
            MAX_CMDS_PER_CHAT_PER_MIN
        };
        st.prune_tick = st.prune_tick.wrapping_add(1);
        if st.prune_tick.is_multiple_of(64) || st.by_chat.len() > 8 {
            st.by_chat.retain(|_, q| {
                Self::prune_queue(q, now);
                !q.is_empty()
            });
        }
        let cur_len = st
            .by_chat
            .get_mut(bucket_key)
            .map(|q| {
                Self::prune_queue(q, now);
                q.len()
            })
            .unwrap_or(0);
        if cur_len.saturating_add(count) > chat_limit {
            return Err(if is_anon {
                "Anonymous MCP command limit exceeded (max 12/min)"
            } else {
                "Chat command limit exceeded (max 36/min per chat)"
            });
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
