use super::super::{HEADER_H, SIDEBAR_W_EXPANDED, SIDEBAR_W_RAIL, STATUSBAR_H};
use super::*;
use crate::platform::gfx::RectI;
use crate::ui::theme::{snap_px, DpiScale};

#[test]
fn test_studio_layout_cache_and_bounds() {
    let mut cache = StudioLayoutCache::default();
    let small = cache.resolve(80, 80, SIDEBAR_W_EXPANDED, DpiScale::DEFAULT, 3);
    assert_eq!(small.shell.sidebar.w, SIDEBAR_W_EXPANDED);
    assert!(small.catalog.search_edit.w >= 40);

    let full = cache.resolve(1280, 800, SIDEBAR_W_EXPANDED, DpiScale::DEFAULT, 5);
    assert!(full.shell.content.w > 800);
    assert_eq!(full.catalog.inspector.w, 332);
    assert_eq!(full.shell.statusbar.h, STATUSBAR_H);
    assert_eq!(full.shell.statusbar.w, 1280);
    assert_eq!(full.shell.statusbar.y + full.shell.statusbar.h, 800);
    assert_eq!(full.shell.content.y + full.shell.content.h, full.shell.statusbar.y);
    assert_eq!(full.shell.header.h, HEADER_H);
    assert_eq!(full.catalog.filters_bar.h, 66);
    assert!(full.assistant.col_left.w > 0);
    assert!(full.workspaces.right_col.w > 0);
    assert_eq!(full.companions.slot_count, 5);
    assert!(full.companions.slots[4].w > 0);

    let rail = cache.resolve(1280, 800, SIDEBAR_W_RAIL, DpiScale::DEFAULT, 5);
    assert_eq!(rail.shell.sidebar.w, SIDEBAR_W_RAIL);
    assert_eq!(rail.shell.content.x, SIDEBAR_W_RAIL);
    let narrow = cache.resolve(1000, 700, SIDEBAR_W_RAIL, DpiScale::DEFAULT, 5);
    assert_eq!(narrow.catalog.inspector.w, 288);
    let wide = cache.resolve(1001, 700, SIDEBAR_W_RAIL, DpiScale::DEFAULT, 5);
    assert_eq!(wide.catalog.inspector.w, 332);

    let scaled = cache.resolve(1920, 1200, DpiScale(1.5).dp(SIDEBAR_W_EXPANDED), DpiScale(1.5), 3);
    assert_eq!(scaled.shell.sidebar.w, DpiScale(1.5).dp(SIDEBAR_W_EXPANDED));
    assert_eq!(scaled.catalog.filters_bar.h, DpiScale(1.5).dp(66));
}

#[test]
fn test_p2_step_up_128_and_dirty_rect_union() {
    assert_eq!(step_up_128(1220), 1280);
    assert_eq!(step_up_128(1235), 1280);
    assert_eq!(step_up_128(760), 768);
    assert_eq!(step_up_128(768), 768);
    assert_eq!(step_up_128(770), 896);
    let u = union_rect(RectI::new(10, 20, 30, 40), RectI::new(50, 10, 20, 30));
    assert_eq!(u, RectI::new(10, 10, 60, 50));
    assert_eq!(clamp_rect_to_viewport(RectI::new(-5, -5, 20, 20), 100, 100), Some(RectI::new(0, 0, 15, 15)));
    assert_eq!(clamp_rect_to_viewport(RectI::new(120, 0, 10, 10), 100, 100), None);
}

#[test]
fn test_u1_shell_rects_snap_px_and_compact_threshold() {
    assert_eq!(TOPBAR_H_DP, 40);
    assert_eq!(FOOTER_H_DP, 26);
    assert_eq!(SIDEBAR_WIDE_DP, 200);
    assert_eq!(SIDEBAR_COMPACT_DP, 52);

    let wide = StudioShellRects::compute(1220, 760, false, DpiScale::DEFAULT);
    assert_eq!(wide.sidebar.w, SIDEBAR_WIDE_DP);
    assert_eq!(wide.topbar.h, TOPBAR_H_DP);
    assert_eq!(wide.footer.h, FOOTER_H_DP);
    assert_eq!(wide.topbar.x, wide.sidebar.w);
    assert_eq!(wide.workspace.y, wide.topbar.h);
    assert_eq!(wide.workspace.y + wide.workspace.h, wide.footer.y);
    assert_eq!(wide.footer.y + wide.footer.h, 760);

    // Narrow (< 860dp) auto-collapses to SIDEBAR_COMPACT_DP (52dp)
    let compact = StudioShellRects::compute(820, 620, false, DpiScale::DEFAULT);
    assert_eq!(compact.sidebar.w, SIDEBAR_COMPACT_DP);

    // 125% DPI pixel-snapped parity
    let hi = StudioShellRects::compute(1525, 950, false, DpiScale(1.25));
    assert_eq!(hi.sidebar.w, snap_px(SIDEBAR_WIDE_DP as f32 * 1.25));
    assert_eq!(hi.topbar.h, snap_px(TOPBAR_H_DP as f32 * 1.25));
    assert_eq!(hi.footer.h, snap_px(FOOTER_H_DP as f32 * 1.25));
}
