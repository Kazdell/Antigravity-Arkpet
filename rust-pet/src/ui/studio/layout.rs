//! Pure-Rust CSS Flexbox layouts for Pet Studio powered by `taffy`.

use taffy::prelude::*;

use crate::platform::gfx::RectI;

use super::{HEADER_H, SIDEBAR_W};

fn rect_of(tree: &TaffyTree, id: NodeId, ox: f32, oy: f32) -> RectI {
    let l = tree.layout(id).unwrap();
    RectI::new(
        (ox + l.location.x).round() as i32,
        (oy + l.location.y).round() as i32,
        l.size.width.round() as i32,
        l.size.height.round() as i32,
    )
}

pub struct ShellLayout {
    pub sidebar: RectI,
    pub header: RectI,
    pub content: RectI,
    pub btn_min: RectI,
    pub btn_max: RectI,
    pub btn_close: RectI,
}

pub struct CatalogLayout {
    pub search_box: RectI,
    pub search_edit: RectI,
    pub import_btn: RectI,
    pub filters_bar: RectI,
    pub grid_area: RectI,
    pub inspector: RectI,
}

pub struct AssistantLayout {
    pub gemini_card: RectI,
    pub gemini_box: RectI,
    pub gemini_edit: RectI,
    pub gemini_send: RectI,
    pub gemini_open: RectI,
    pub note_card: RectI,
    pub note_box: RectI,
    pub note_edit: RectI,
    pub note_add: RectI,
    pub rem_add: RectI,
    pub col_left: RectI,
    pub col_right: RectI,
}

pub struct CompanionsLayout {
    pub action_row: RectI,
    pub slots: [RectI; 3],
    pub swarm_card: RectI,
}

pub struct QuotaLayout {
    pub cards: [RectI; 3],
    pub history_card: RectI,
}

pub fn compute_shell(win_w: i32, win_h: i32) -> ShellLayout {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let sidebar_n = t.new_leaf(Style {
        size: Size { width: length(SIDEBAR_W as f32), height: percent(1.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).unwrap();

    let hdr_spacer = t.new_leaf(Style { flex_grow: 1.0, ..Default::default() }).unwrap();
    let min_n = t.new_leaf(Style {
        size: Size { width: length(30.0), height: length(28.0) },
        ..Default::default()
    }).unwrap();
    let max_n = t.new_leaf(Style {
        size: Size { width: length(30.0), height: length(28.0) },
        ..Default::default()
    }).unwrap();
    let cls_n = t.new_leaf(Style {
        size: Size { width: length(30.0), height: length(28.0) },
        ..Default::default()
    }).unwrap();
    let header_n = t.new_with_children(
        Style {
            size: Size { width: percent(1.0), height: length(HEADER_H as f32) },
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            padding: Rect { left: length(20.0), right: length(14.0), top: length(0.0), bottom: length(0.0) },
            gap: Size { width: length(4.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[hdr_spacer, min_n, max_n, cls_n],
    ).unwrap();

    let content_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: percent(1.0), height: auto() },
        ..Default::default()
    }).unwrap();

    let right_col = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            size: Size { width: auto(), height: percent(1.0) },
            ..Default::default()
        },
        &[header_n, content_n],
    ).unwrap();

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: length(win_w as f32), height: length(win_h as f32) },
            ..Default::default()
        },
        &[sidebar_n, right_col],
    ).unwrap();

    t.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let rc_l = t.layout(right_col).unwrap();
    let hdr_l = t.layout(header_n).unwrap();
    let (rc_x, rc_y) = (rc_l.location.x, rc_l.location.y);

    ShellLayout {
        sidebar: rect_of(&t, sidebar_n, 0.0, 0.0),
        header: rect_of(&t, header_n, rc_x, rc_y),
        content: rect_of(&t, content_n, rc_x, rc_y),
        btn_min: rect_of(&t, min_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
        btn_max: rect_of(&t, max_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
        btn_close: rect_of(&t, cls_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
    }
}

pub fn compute_catalog(c: RectI) -> CatalogLayout {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let search_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: auto(), height: length(34.0) },
        ..Default::default()
    }).unwrap();
    let import_n = t.new_leaf(Style {
        size: Size { width: length(146.0), height: length(34.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).unwrap();
    let topbar = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(34.0) },
            gap: Size { width: length(10.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[search_n, import_n],
    ).unwrap();

    let filters_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(64.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).unwrap();
    let grid_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: percent(1.0), height: auto() },
        ..Default::default()
    }).unwrap();

    let left_col = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            size: Size { width: auto(), height: percent(1.0) },
            gap: Size { width: length(0.0), height: length(10.0) },
            ..Default::default()
        },
        &[topbar, filters_n, grid_n],
    ).unwrap();

    let insp_n = t.new_leaf(Style {
        size: Size { width: length(296.0), height: percent(1.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).unwrap();

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(18.0), right: length(16.0), top: length(12.0), bottom: length(14.0) },
            gap: Size { width: length(14.0), height: length(0.0) },
            ..Default::default()
        },
        &[left_col, insp_n],
    ).unwrap();

    t.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let lc_l = t.layout(left_col).unwrap();
    let tb_l = t.layout(topbar).unwrap();
    let (ox, oy) = (c.x as f32, c.y as f32);
    let (lx, ly) = (ox + lc_l.location.x, oy + lc_l.location.y);

    let search_box = rect_of(&t, search_n, lx + tb_l.location.x, ly + tb_l.location.y);
    let search_edit = RectI::new(search_box.x + 34, search_box.y + 7, (search_box.w - 44).max(40), 20);

    CatalogLayout {
        search_box,
        search_edit,
        import_btn: rect_of(&t, import_n, lx + tb_l.location.x, ly + tb_l.location.y),
        filters_bar: rect_of(&t, filters_n, lx, ly),
        grid_area: rect_of(&t, grid_n, lx, ly),
        inspector: rect_of(&t, insp_n, ox, oy),
    }
}

pub fn compute_assistant(c: RectI) -> AssistantLayout {
    let mut t: TaffyTree<()> = TaffyTree::new();

    let g_in = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(32.0) }, ..Default::default() }).unwrap();
    let g_s = t.new_leaf(Style { size: Size { width: length(142.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let g_o = t.new_leaf(Style { size: Size { width: length(124.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let g_card = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FLEX_END,
            size: Size { width: percent(1.0), height: length(76.0) },
            padding: Rect { left: length(14.0), right: length(14.0), top: length(12.0), bottom: length(12.0) },
            gap: Size { width: length(8.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[g_in, g_s, g_o],
    ).unwrap();

    let n_in = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(32.0) }, ..Default::default() }).unwrap();
    let n_a = t.new_leaf(Style { size: Size { width: length(134.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let r_a = t.new_leaf(Style { size: Size { width: length(144.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let n_card = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FLEX_END,
            size: Size { width: percent(1.0), height: length(76.0) },
            padding: Rect { left: length(14.0), right: length(14.0), top: length(12.0), bottom: length(12.0) },
            gap: Size { width: length(8.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[n_in, n_a, r_a],
    ).unwrap();

    let col_l = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: percent(1.0) }, ..Default::default() }).unwrap();
    let col_r = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: percent(1.0) }, ..Default::default() }).unwrap();
    let cols = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            flex_grow: 1.0,
            size: Size { width: percent(1.0), height: auto() },
            gap: Size { width: length(14.0), height: length(0.0) },
            ..Default::default()
        },
        &[col_l, col_r],
    ).unwrap();

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(18.0), right: length(18.0), top: length(12.0), bottom: length(16.0) },
            gap: Size { width: length(0.0), height: length(12.0) },
            ..Default::default()
        },
        &[g_card, n_card, cols],
    ).unwrap();

    t.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let (ox, oy) = (c.x as f32, c.y as f32);
    let gc_l = t.layout(g_card).unwrap();
    let nc_l = t.layout(n_card).unwrap();
    let cs_l = t.layout(cols).unwrap();

    let gemini_box = rect_of(&t, g_in, ox + gc_l.location.x, oy + gc_l.location.y);
    let note_box = rect_of(&t, n_in, ox + nc_l.location.x, oy + nc_l.location.y);

    AssistantLayout {
        gemini_card: rect_of(&t, g_card, ox, oy),
        gemini_box,
        gemini_edit: RectI::new(gemini_box.x + 10, gemini_box.y + 6, (gemini_box.w - 20).max(40), 20),
        gemini_send: rect_of(&t, g_s, ox + gc_l.location.x, oy + gc_l.location.y),
        gemini_open: rect_of(&t, g_o, ox + gc_l.location.x, oy + gc_l.location.y),
        note_card: rect_of(&t, n_card, ox, oy),
        note_box,
        note_edit: RectI::new(note_box.x + 10, note_box.y + 6, (note_box.w - 20).max(40), 20),
        note_add: rect_of(&t, n_a, ox + nc_l.location.x, oy + nc_l.location.y),
        rem_add: rect_of(&t, r_a, ox + nc_l.location.x, oy + nc_l.location.y),
        col_left: rect_of(&t, col_l, ox + cs_l.location.x, oy + cs_l.location.y),
        col_right: rect_of(&t, col_r, ox + cs_l.location.x, oy + cs_l.location.y),
    }
}

pub fn compute_companions(c: RectI) -> CompanionsLayout {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let act_n = t.new_leaf(Style { size: Size { width: percent(1.0), height: length(56.0) }, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let s0 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(156.0) }, ..Default::default() }).unwrap();
    let s1 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(156.0) }, ..Default::default() }).unwrap();
    let s2 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(156.0) }, ..Default::default() }).unwrap();
    let slots_row = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(156.0) },
            gap: Size { width: length(12.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[s0, s1, s2],
    ).unwrap();
    let sw_n = t.new_leaf(Style { size: Size { width: percent(1.0), height: length(82.0) }, flex_shrink: 0.0, ..Default::default() }).unwrap();
    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(20.0), right: length(20.0), top: length(14.0), bottom: length(16.0) },
            gap: Size { width: length(0.0), height: length(14.0) },
            ..Default::default()
        },
        &[act_n, slots_row, sw_n],
    ).unwrap();
    t.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let (ox, oy) = (c.x as f32, c.y as f32);
    let sr_l = t.layout(slots_row).unwrap();
    CompanionsLayout {
        action_row: rect_of(&t, act_n, ox, oy),
        slots: [
            rect_of(&t, s0, ox + sr_l.location.x, oy + sr_l.location.y),
            rect_of(&t, s1, ox + sr_l.location.x, oy + sr_l.location.y),
            rect_of(&t, s2, ox + sr_l.location.x, oy + sr_l.location.y),
        ],
        swarm_card: rect_of(&t, sw_n, ox, oy),
    }
}

pub fn compute_quota(c: RectI) -> QuotaLayout {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let c0 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(112.0) }, ..Default::default() }).unwrap();
    let c1 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(112.0) }, ..Default::default() }).unwrap();
    let c2 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(112.0) }, ..Default::default() }).unwrap();
    let row = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(112.0) },
            gap: Size { width: length(12.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[c0, c1, c2],
    ).unwrap();
    let hist = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: percent(1.0), height: auto() }, ..Default::default() }).unwrap();
    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(20.0), right: length(20.0), top: length(14.0), bottom: length(16.0) },
            gap: Size { width: length(0.0), height: length(14.0) },
            ..Default::default()
        },
        &[row, hist],
    ).unwrap();
    t.compute_layout(root, Size::MAX_CONTENT).unwrap();
    let (ox, oy) = (c.x as f32, c.y as f32);
    let r_l = t.layout(row).unwrap();
    QuotaLayout {
        cards: [
            rect_of(&t, c0, ox + r_l.location.x, oy + r_l.location.y),
            rect_of(&t, c1, ox + r_l.location.x, oy + r_l.location.y),
            rect_of(&t, c2, ox + r_l.location.x, oy + r_l.location.y),
        ],
        history_card: rect_of(&t, hist, ox, oy),
    }
}
