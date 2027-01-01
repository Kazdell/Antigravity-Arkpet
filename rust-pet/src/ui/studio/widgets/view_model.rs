//! SP-4: RevisionedViewModel helper for zero-alloc-per-frame Studio tabs.
//! Lives under `ui/studio/widgets/` to respect the `WIDE_15 = 0` cap on `ui/studio/` (15/15).

/// Cache key combining a monotonic data revision with the layout pixel width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewCacheKey {
    pub data_rev: u64,
    pub width_px: i32,
}

impl ViewCacheKey {
    #[inline]
    pub const fn new(data_rev: u64, width_px: i32) -> Self {
        Self { data_rev, width_px }
    }
}

/// Caches a derived UI view-model `T` keyed by `(data_rev, width_px)` and rebuilds it in place
/// so inner `String`/`Vec` capacities are reused across revisions.
#[derive(Debug, Clone)]
pub struct RevisionedViewModel<T> {
    key: Option<ViewCacheKey>,
    value: T,
}

impl<T: Default> Default for RevisionedViewModel<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> RevisionedViewModel<T> {
    pub const fn new(initial: T) -> Self {
        Self {
            key: None,
            value: initial,
        }
    }

    #[inline]
    pub fn get(&self) -> &T {
        &self.value
    }

    /// Rebuilds `self.value` in place only when `key` differs from the cached key.
    pub fn get_or_rebuild(&mut self, key: ViewCacheKey, rebuild: impl FnOnce(&mut T)) -> &T {
        if self.key != Some(key) {
            rebuild(&mut self.value);
            self.key = Some(key);
        }
        &self.value
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn begin_rebuild_if_stale(&mut self, key: ViewCacheKey) -> Option<&mut T> {
        if self.key == Some(key) {
            None
        } else {
            self.key = Some(key);
            Some(&mut self.value)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sp4_view_model_rebuilds_only_on_rev_or_width_change() {
        let mut vm = RevisionedViewModel::new(String::with_capacity(32));
        let mut rebuilds = 0usize;

        let s1 = vm
            .get_or_rebuild(ViewCacheKey::new(1, 640), |dst| {
                rebuilds += 1;
                dst.clear();
                dst.push_str("rev=1 w=640");
            })
            .to_string();
        assert_eq!(s1, "rev=1 w=640");
        assert_eq!(rebuilds, 1);

        let s2 = vm
            .get_or_rebuild(ViewCacheKey::new(1, 640), |_| {
                rebuilds += 1;
            })
            .to_string();
        assert_eq!(s2, "rev=1 w=640");
        assert_eq!(rebuilds, 1);

        let s3 = vm
            .get_or_rebuild(ViewCacheKey::new(1, 800), |dst| {
                rebuilds += 1;
                dst.clear();
                dst.push_str("rev=1 w=800");
            })
            .to_string();
        assert_eq!(rebuilds, 2);
        assert_eq!(s3, "rev=1 w=800");
    }
}
