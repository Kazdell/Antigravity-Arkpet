//! Sprint 7.2c: Bounded 8 MB / 54-entry LRU thumbnail cache budget for StudioWindow.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

pub const THUMB_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const THUMB_CACHE_MAX_ENTRIES: usize = 54;

impl super::super::StudioWindow {
    /// Inserts a thumbnail into `cache` while enforcing Sprint 7's hard 8 MB & 54-entry LRU budget.
    pub(super) fn insert_thumb_with_budget(
        cache: &mut HashMap<String, Option<Arc<[u8]>>>,
        order: &mut VecDeque<String>,
        total_bytes: &mut usize,
        key: String,
        val: Option<Arc<[u8]>>,
    ) {
        if let Some(prev) = cache.remove(&key) {
            if let Some(buf) = prev {
                *total_bytes = total_bytes.saturating_sub(buf.len());
            }
            order.retain(|k| k != &key);
        }
        let add_bytes = val.as_ref().map_or(0, |b| b.len());
        while !order.is_empty()
            && (cache.len() >= THUMB_CACHE_MAX_ENTRIES
                || total_bytes.saturating_add(add_bytes) > THUMB_CACHE_MAX_BYTES)
        {
            if let Some(old_key) = order.pop_front() {
                if let Some(Some(old_buf)) = cache.remove(&old_key) {
                    *total_bytes = total_bytes.saturating_sub(old_buf.len());
                }
            }
        }
        *total_bytes = total_bytes.saturating_add(add_bytes);
        order.push_back(key.clone());
        cache.insert(key, val);
    }

    pub(super) fn touch_thumb_lru(order: &mut VecDeque<String>, key: &str) {
        if order.back().is_some_and(|k| k == key) {
            return;
        }
        if let Some(pos) = order.iter().position(|k| k == key) {
            if let Some(k) = order.remove(pos) {
                order.push_back(k);
            }
        }
    }

    pub(in crate::ui::studio) fn recompute_thumb_bytes(
        cache: &HashMap<String, Option<Arc<[u8]>>>,
        order: &mut VecDeque<String>,
    ) -> usize {
        order.retain(|k| cache.contains_key(k));
        cache
            .values()
            .filter_map(|v| v.as_ref().map(|b| b.len()))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_cache_enforces_54_entry_and_8mb_hard_cap() {
        let mut cache: HashMap<String, Option<Arc<[u8]>>> = HashMap::new();
        let mut order: VecDeque<String> = VecDeque::new();
        let mut bytes = 0usize;

        for i in 0..70 {
            let buf: Arc<[u8]> = Arc::from(vec![0u8; 1024]);
            super::super::super::StudioWindow::insert_thumb_with_budget(
                &mut cache,
                &mut order,
                &mut bytes,
                format!("k{i}"),
                Some(buf),
            );
        }
        assert!(cache.len() <= THUMB_CACHE_MAX_ENTRIES);
        assert!(bytes <= THUMB_CACHE_MAX_BYTES);

        for i in 0..45 {
            let buf: Arc<[u8]> = Arc::from(vec![1u8; 256 * 1024]);
            super::super::super::StudioWindow::insert_thumb_with_budget(
                &mut cache,
                &mut order,
                &mut bytes,
                format!("big{i}"),
                Some(buf),
            );
        }
        assert!(bytes <= THUMB_CACHE_MAX_BYTES);
        assert!(cache.len() <= THUMB_CACHE_MAX_ENTRIES);
    }
}
