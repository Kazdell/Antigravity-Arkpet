//! Layout structs, Wave U1 shell metrics (`StudioShellRects`), dirty-rect & surface-buffer cache.

use crate::platform::gfx::RectI;
use crate::ui::theme::{snap_px, DpiScale};

use super::{
    compute_assistant, compute_catalog, compute_companions, compute_shell_with_sidebar_w,
    compute_workspaces,
};

/// Wave U1.1: Inverted-L Studio Shell logical dp constants.
pub(in crate::ui::studio) const TOPBAR_H_DP: i32 = 40;
pub(in crate::ui::studio) const FOOTER_H_DP: i32 = 26;
pub(in crate::ui::studio) const SIDEBAR_WIDE_DP: i32 = 200;
pub(in crate::ui::studio) const SIDEBAR_COMPACT_DP: i32 = 52;
pub(in crate::ui::studio) const SIDEBAR_AUTO_COMPACT_W_DP: i32 = 860;

/// Wave U1.1: Pixel-snapped shell rectangles (`snap_px`) for Inverted-L Studio Chrome.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::ui::studio) struct StudioShellRects {
    pub topbar: RectI,
    pub sidebar: RectI,
    pub workspace: RectI,
    pub footer: RectI,
}

impl StudioShellRects {
    /// Computes crisp pixel-snapped Inverted-L shell rects for `(win_w, win_h)` at `scale`.
    pub(in crate::ui::studio) fn compute(
        win_w: i32,
        win_h: i32,
        collapsed: bool,
        scale: DpiScale,
    ) -> Self {
        let w = win_w.max(1);
        let h = win_h.max(1);
        let s = scale.0.max(1.0);
        let auto_compact = w < snap_px(SIDEBAR_AUTO_COMPACT_W_DP as f32 * s);
        let sb_dp = if collapsed || auto_compact {
            SIDEBAR_COMPACT_DP
        } else {
            SIDEBAR_WIDE_DP
        };
        let sb_w = snap_px(sb_dp as f32 * s).min(w);
        let top_h = snap_px(TOPBAR_H_DP as f32 * s).min(h);
        let foot_h = snap_px(FOOTER_H_DP as f32 * s).min((h - top_h).max(0));
        let main_h = (h - foot_h).max(0);
        let right_w = (w - sb_w).max(0);
        let ws_h = (main_h - top_h).max(0);
        Self {
            sidebar: RectI::new(0, 0, sb_w, main_h),
            topbar: RectI::new(sb_w, 0, right_w, top_h),
            workspace: RectI::new(sb_w, top_h, right_w, ws_h),
            footer: RectI::new(0, main_h, w, foot_h),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShellLayout {
    pub sidebar: RectI,
    pub header: RectI,
    pub content: RectI,
    pub statusbar: RectI,
    pub btn_min: RectI,
    pub btn_max: RectI,
    pub btn_close: RectI,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatalogLayout {
    pub search_box: RectI,
    pub search_edit: RectI,
    pub import_btn: RectI,
    pub filters_bar: RectI,
    pub grid_area: RectI,
    pub inspector: RectI,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AssistantLayout {
    pub gemini_card: RectI,
    pub gemini_box: RectI,
    pub gemini_edit: RectI,
    pub gemini_send: RectI,
    pub note_card: RectI,
    pub note_box: RectI,
    pub note_edit: RectI,
    pub note_add: RectI,
    pub rem_add: RectI,
    pub col_left: RectI,
    pub col_right: RectI,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompanionsLayout {
    pub action_row: RectI,
    pub slots: [RectI; 5],
    pub slot_count: usize,
    pub swarm_card: RectI,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkspacesLayout {
    pub left_col: RectI,
    pub name_box: RectI,
    pub name_edit: RectI,
    pub create_btn: RectI,
    pub list_area: RectI,
    pub right_col: RectI,
}

#[inline]
pub(in crate::ui::studio) fn step_up_128(n: i32) -> i32 {
    let n = n.max(1);
    ((n + 127) / 128) * 128
}

#[inline]
pub(in crate::ui::studio) fn union_rect(a: RectI, b: RectI) -> RectI {
    if a.w <= 0 || a.h <= 0 {
        return b;
    }
    if b.w <= 0 || b.h <= 0 {
        return a;
    }
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    RectI::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

#[inline]
pub(in crate::ui::studio) fn clamp_rect_to_viewport(r: RectI, w: i32, h: i32) -> Option<RectI> {
    if w <= 0 || h <= 0 || r.w <= 0 || r.h <= 0 {
        return None;
    }
    let x0 = r.x.clamp(0, w);
    let y0 = r.y.clamp(0, h);
    let x1 = (r.x + r.w).clamp(0, w);
    let y1 = (r.y + r.h).clamp(0, h);
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some(RectI::new(x0, y0, x1 - x0, y1 - y0))
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StudioLayoutCache {
    key: Option<(i32, i32, i32, u32, usize)>,
    dirty_rect: Option<RectI>,
    buf_w: i32,
    buf_h: i32,
    mcp_guide_track: u8,
    pub shell: ShellLayout,
    pub catalog: CatalogLayout,
    pub assistant: AssistantLayout,
    pub companions: CompanionsLayout,
    pub workspaces: WorkspacesLayout,
}

impl StudioLayoutCache {
    pub(in crate::ui::studio) fn clear_dirty_rect(&mut self) { self.dirty_rect = None; }
    pub(in crate::ui::studio) fn has_dirty_rect(&self) -> bool { self.dirty_rect.is_some() }
    pub(in crate::ui::studio) fn resolve_effective_dirty(
        &mut self,
        paint_clamped: Option<RectI>,
        win_w: i32,
        win_h: i32,
    ) -> Option<RectI> {
        let combined = match (self.dirty_rect.take(), paint_clamped) {
            (Some(a), Some(b)) => Some(union_rect(a, b)),
            (Some(a), None) => Some(a),
            (None, b) => b,
        };
        combined.and_then(|r| clamp_rect_to_viewport(r, win_w, win_h))
    }
    pub(in crate::ui::studio) fn add_dirty_rect(&mut self, r: RectI) {
        self.dirty_rect = Some(match self.dirty_rect {
            Some(prev) => union_rect(prev, r),
            None => r,
        });
    }
    pub(in crate::ui::studio) fn ensure_buf_size(&mut self, w: i32, h: i32) -> (i32, i32) {
        self.buf_w = self.buf_w.max(w);
        self.buf_h = self.buf_h.max(h);
        (self.buf_w, self.buf_h)
    }
    pub(in crate::ui::studio) fn reset_buf_size(&mut self) { self.buf_w = 0; self.buf_h = 0; }
    pub(in crate::ui::studio) fn grow_buf_stepped(&mut self, nw: i32, nh: i32) {
        if nw > self.buf_w || nh > self.buf_h || self.buf_w == 0 {
            self.buf_w = step_up_128(nw);
            self.buf_h = step_up_128(nh);
        }
    }
    pub(in crate::ui::studio) fn shrink_buf_if_excess(&mut self, win_w: i32, win_h: i32) -> bool {
        if (self.buf_w - win_w) > 256 || (self.buf_h - win_h) > 256 {
            self.buf_w = step_up_128(win_w);
            self.buf_h = step_up_128(win_h);
            true
        } else {
            false
        }
    }
    pub(in crate::ui::studio) fn mcp_guide_track(&self) -> u8 { self.mcp_guide_track }
    pub(in crate::ui::studio) fn set_mcp_guide_track(&mut self, t: u8) { self.mcp_guide_track = t.min(1); }

    /// Returns cached Flexbox layouts for `(win_w, win_h, sidebar_w, scale, comp_max)`,
    /// recomputing Taffy trees only when window size, DPI scale, sidebar width, or companion cap changes.
    pub fn resolve(
        &mut self,
        win_w: i32,
        win_h: i32,
        sidebar_w: i32,
        scale: DpiScale,
        comp_max: usize,
    ) -> Self {
        let comp_max = comp_max.clamp(1, 5);
        let scale_bits = scale.0.to_bits();
        let next_key = (win_w, win_h, sidebar_w, scale_bits, comp_max);
        if self.key == Some(next_key) {
            return *self;
        }
        let size_or_scale_changed = self
            .key
            .is_none_or(|(w, h, sw, s, _)| w != win_w || h != win_h || sw != sidebar_w || s != scale_bits);
        let comp_changed = self.key.is_none_or(|(_, _, _, _, c)| c != comp_max);
        if size_or_scale_changed {
            self.shell = compute_shell_with_sidebar_w(win_w, win_h, sidebar_w, scale);
            self.assistant = compute_assistant(self.shell.content, scale);
            self.workspaces = compute_workspaces(self.shell.content, scale);
        }
        if size_or_scale_changed || comp_changed {
            self.companions = compute_companions(self.shell.content, scale, comp_max);
        }
        self.catalog = compute_catalog(self.shell.content, win_w, scale);
        self.key = Some(next_key);
        *self
    }
}

