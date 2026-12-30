//! SP-4: RevisionedViewModel & StringScratch helpers for zero-alloc-per-frame Studio tabs.
//! Lives under `ui/studio/widgets/` to respect the `WIDE_15 = 0` cap on `ui/studio/` (15/15).

#![allow(dead_code)] // W0 shared primitive (SP-4); consumers wire in W1.

use std::fmt::{self, Write};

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
    pub fn key(&self) -> Option<ViewCacheKey> {
        self.key
    }

    #[inline]
    pub fn is_valid(&self, key: ViewCacheKey) -> bool {
        self.key == Some(key)
    }

    #[inline]
    pub fn invalidate(&mut self) {
        self.key = None;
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

    /// Returns `Some(&mut T)` and records `key` if stale, or `None` if already fresh.
    pub fn begin_rebuild_if_stale(&mut self, key: ViewCacheKey) -> Option<&mut T> {
        if self.key == Some(key) {
            None
        } else {
            self.key = Some(key);
            Some(&mut self.value)
        }
    }
}

/// Reusable scratch `String` for eliminating per-frame `format!` heap allocations.
#[derive(Debug, Clone, Default)]
pub struct StringScratch {
    buf: String,
}

impl StringScratch {
    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: String::with_capacity(cap),
        }
    }

    #[inline]
    pub fn reset(&mut self) -> &mut String {
        self.buf.clear();
        &mut self.buf
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        &self.buf
    }

    /// Clears the scratch buffer, formats `args` into it, and returns the borrowed slice.
    #[inline]
    pub fn fmt_args(&mut self, args: fmt::Arguments<'_>) -> &str {
        self.buf.clear();
        let _ = self.buf.write_fmt(args);
        &self.buf
    }
}

/// Formats `args` into an existing `String` after clearing it, avoiding fresh allocations.
#[inline]
pub fn fmt_into<'a>(buf: &'a mut String, args: fmt::Arguments<'_>) -> &'a str {
    buf.clear();
    let _ = buf.write_fmt(args);
    buf.as_str()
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
                fmt_into(dst, format_args!("rev=1 w=640"));
            })
            .to_string();
        assert_eq!(s1, "rev=1 w=640");
        assert_eq!(rebuilds, 1);

        // Same key -> zero rebuilds.
        let s2 = vm
            .get_or_rebuild(ViewCacheKey::new(1, 640), |_| {
                rebuilds += 1;
            })
            .to_string();
        assert_eq!(s2, "rev=1 w=640");
        assert_eq!(rebuilds, 1);

        // Width changed -> rebuilds in place.
        let _ = vm.get_or_rebuild(ViewCacheKey::new(1, 800), |dst| {
            rebuilds += 1;
            fmt_into(dst, format_args!("rev=1 w=800"));
        });
        assert_eq!(rebuilds, 2);
        assert_eq!(vm.get().as_str(), "rev=1 w=800");

        // Invalidate forces rebuild even on identical key.
        vm.invalidate();
        assert!(!vm.is_valid(ViewCacheKey::new(1, 800)));
        assert!(vm.begin_rebuild_if_stale(ViewCacheKey::new(1, 800)).is_some());
        assert!(vm.begin_rebuild_if_stale(ViewCacheKey::new(1, 800)).is_none());
    }

    #[test]
    fn sp4_string_scratch_reuses_heap_capacity() {
        let mut scratch = StringScratch::with_capacity(64);
        let cap0 = scratch.reset().capacity();
        assert_eq!(scratch.fmt_args(format_args!("RAM {}%", 42)), "RAM 42%");
        assert_eq!(scratch.fmt_args(format_args!("CPU {}%", 7)), "CPU 7%");
        assert_eq!(scratch.as_str(), "CPU 7%");
        assert_eq!(scratch.reset().capacity(), cap0);
    }
}
