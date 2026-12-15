//! Pure-Rust CSS Flexbox layouts for Pet Studio powered by `taffy`.

use taffy::prelude::*;

use crate::platform::gfx::RectI;

use super::{HEADER_H, SIDEBAR_W};

fn rect_of(tree: &TaffyTree, id: NodeId, ox: f32, oy: f32) -> RectI {
    let Ok(l) = tree.layout(id) else {
        return RectI::default();
    };
    RectI::new(
        (ox + l.location.x).round() as i32,
        (oy + l.location.y).round() as i32,
        l.size.width.round() as i32,
        l.size.height.round() as i32,
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShellLayout {
    pub sidebar: RectI,
    pub header: RectI,
    pub content: RectI,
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
    pub gemini_open: RectI,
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
    pub slots: [RectI; 3],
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

#[derive(Debug, Clone, Copy, Default)]
pub struct StudioLayoutCache {
    key: Option<(i32, i32, bool)>,
    pub shell: ShellLayout,
    pub catalog: CatalogLayout,
    pub assistant: AssistantLayout,
    pub companions: CompanionsLayout,
    pub workspaces: WorkspacesLayout,
}

impl StudioLayoutCache {
    /// Returns cached Flexbox layouts for `(win_w, win_h, showcase_mode)`,
    /// recomputing Taffy trees only when window size or catalog showcase mode changes.
    pub fn resolve(&mut self, win_w: i32, win_h: i32, showcase_mode: bool) -> Self {
        let next_key = (win_w, win_h, showcase_mode);
        if self.key == Some(next_key) {
            return *self;
        }
        let size_changed = self.key.is_none_or(|(w, h, _)| w != win_w || h != win_h);
        if size_changed {
            self.shell = compute_shell(win_w, win_h);
            self.assistant = compute_assistant(self.shell.content);
            self.companions = compute_companions(self.shell.content);
            self.workspaces = compute_workspaces(self.shell.content);
        }
        self.catalog = compute_catalog(self.shell.content, showcase_mode);
        self.key = Some(next_key);
        *self
    }
}

fn try_compute_shell(win_w: i32, win_h: i32) -> Option<ShellLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let sidebar_n = t.new_leaf(Style {
        size: Size { width: length(SIDEBAR_W as f32), height: percent(1.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;

    let hdr_spacer = t.new_leaf(Style { flex_grow: 1.0, ..Default::default() }).ok()?;
    let min_n = t.new_leaf(Style {
        size: Size { width: length(30.0), height: length(28.0) },
        ..Default::default()
    }).ok()?;
    let max_n = t.new_leaf(Style {
        size: Size { width: length(30.0), height: length(28.0) },
        ..Default::default()
    }).ok()?;
    let cls_n = t.new_leaf(Style {
        size: Size { width: length(30.0), height: length(28.0) },
        ..Default::default()
    }).ok()?;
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
    ).ok()?;

    let content_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: percent(1.0), height: auto() },
        ..Default::default()
    }).ok()?;

    let right_col = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            size: Size { width: auto(), height: percent(1.0) },
            ..Default::default()
        },
        &[header_n, content_n],
    ).ok()?;

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: length(win_w as f32), height: length(win_h as f32) },
            ..Default::default()
        },
        &[sidebar_n, right_col],
    ).ok()?;

    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let rc_l = t.layout(right_col).ok()?;
    let hdr_l = t.layout(header_n).ok()?;
    let (rc_x, rc_y) = (rc_l.location.x, rc_l.location.y);

    Some(ShellLayout {
        sidebar: rect_of(&t, sidebar_n, 0.0, 0.0),
        header: rect_of(&t, header_n, rc_x, rc_y),
        content: rect_of(&t, content_n, rc_x, rc_y),
        btn_min: rect_of(&t, min_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
        btn_max: rect_of(&t, max_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
        btn_close: rect_of(&t, cls_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
    })
}

pub fn compute_shell(win_w: i32, win_h: i32) -> ShellLayout {
    try_compute_shell(win_w, win_h).unwrap_or_default()
}

fn try_compute_catalog(c: RectI, showcase_mode: bool) -> Option<CatalogLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let search_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: auto(), height: length(34.0) },
        ..Default::default()
    }).ok()?;
    let import_n = t.new_leaf(Style {
        size: Size { width: length(146.0), height: length(34.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let topbar = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(34.0) },
            gap: Size { width: length(10.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[search_n, import_n],
    ).ok()?;

    let filters_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(94.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let grid_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: percent(1.0), height: auto() },
        ..Default::default()
    }).ok()?;

    let left_col = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            size: Size { width: auto(), height: percent(1.0) },
            gap: Size { width: length(0.0), height: length(10.0) },
            ..Default::default()
        },
        &[topbar, filters_n, grid_n],
    ).ok()?;

    let insp_w = if showcase_mode {
        (c.w as f32 * 0.48).clamp(400.0, 640.0)
    } else {
        (c.w as f32 * 0.30).clamp(296.0, 440.0)
    };
    let insp_n = t.new_leaf(Style {
        size: Size { width: length(insp_w), height: percent(1.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(18.0), right: length(16.0), top: length(12.0), bottom: length(14.0) },
            gap: Size { width: length(14.0), height: length(0.0) },
            ..Default::default()
        },
        &[left_col, insp_n],
    ).ok()?;

    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let lc_l = t.layout(left_col).ok()?;
    let tb_l = t.layout(topbar).ok()?;
    let (ox, oy) = (c.x as f32, c.y as f32);
    let (lx, ly) = (ox + lc_l.location.x, oy + lc_l.location.y);

    let search_box = rect_of(&t, search_n, lx + tb_l.location.x, ly + tb_l.location.y);
    let search_edit = RectI::new(search_box.x + 34, search_box.y + 7, (search_box.w - 44).max(40), 20);

    Some(CatalogLayout {
        search_box,
        search_edit,
        import_btn: rect_of(&t, import_n, lx + tb_l.location.x, ly + tb_l.location.y),
        filters_bar: rect_of(&t, filters_n, lx, ly),
        grid_area: rect_of(&t, grid_n, lx, ly),
        inspector: rect_of(&t, insp_n, ox, oy),
    })
}

pub fn compute_catalog(c: RectI, showcase_mode: bool) -> CatalogLayout {
    try_compute_catalog(c, showcase_mode).unwrap_or_default()
}

fn try_compute_assistant(c: RectI) -> Option<AssistantLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();

    let g_in = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(32.0) }, ..Default::default() }).ok()?;
    let g_s = t.new_leaf(Style { size: Size { width: length(142.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
    let g_o = t.new_leaf(Style { size: Size { width: length(124.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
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
    ).ok()?;

    let n_in = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(32.0) }, ..Default::default() }).ok()?;
    let n_a = t.new_leaf(Style { size: Size { width: length(134.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
    let r_a = t.new_leaf(Style { size: Size { width: length(144.0), height: length(32.0) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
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
    ).ok()?;

    let col_l = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: percent(1.0) }, ..Default::default() }).ok()?;
    let col_r = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: percent(1.0) }, ..Default::default() }).ok()?;
    let cols = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            flex_grow: 1.0,
            size: Size { width: percent(1.0), height: auto() },
            gap: Size { width: length(14.0), height: length(0.0) },
            ..Default::default()
        },
        &[col_l, col_r],
    ).ok()?;

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(18.0), right: length(18.0), top: length(12.0), bottom: length(16.0) },
            gap: Size { width: length(0.0), height: length(12.0) },
            ..Default::default()
        },
        &[g_card, n_card, cols],
    ).ok()?;

    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let (ox, oy) = (c.x as f32, c.y as f32);
    let gc_l = t.layout(g_card).ok()?;
    let nc_l = t.layout(n_card).ok()?;
    let cs_l = t.layout(cols).ok()?;

    let gemini_box = rect_of(&t, g_in, ox + gc_l.location.x, oy + gc_l.location.y);
    let note_box = rect_of(&t, n_in, ox + nc_l.location.x, oy + nc_l.location.y);

    Some(AssistantLayout {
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
    })
}

pub fn compute_assistant(c: RectI) -> AssistantLayout {
    try_compute_assistant(c).unwrap_or_default()
}

fn try_compute_companions(c: RectI) -> Option<CompanionsLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let act_n = t.new_leaf(Style { size: Size { width: percent(1.0), height: length(56.0) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
    let s0 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(132.0) }, ..Default::default() }).ok()?;
    let s1 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(132.0) }, ..Default::default() }).ok()?;
    let s2 = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(132.0) }, ..Default::default() }).ok()?;
    let slots_row = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(132.0) },
            gap: Size { width: length(12.0), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[s0, s1, s2],
    ).ok()?;
    let sw_n = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: percent(1.0), height: auto() }, min_size: Size { width: auto(), height: length(200.0) }, ..Default::default() }).ok()?;
    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(20.0), right: length(20.0), top: length(14.0), bottom: length(16.0) },
            gap: Size { width: length(0.0), height: length(14.0) },
            ..Default::default()
        },
        &[act_n, slots_row, sw_n],
    ).ok()?;
    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let (ox, oy) = (c.x as f32, c.y as f32);
    let sr_l = t.layout(slots_row).ok()?;
    Some(CompanionsLayout {
        action_row: rect_of(&t, act_n, ox, oy),
        slots: [
            rect_of(&t, s0, ox + sr_l.location.x, oy + sr_l.location.y),
            rect_of(&t, s1, ox + sr_l.location.x, oy + sr_l.location.y),
            rect_of(&t, s2, ox + sr_l.location.x, oy + sr_l.location.y),
        ],
        swarm_card: rect_of(&t, sw_n, ox, oy),
    })
}

pub fn compute_companions(c: RectI) -> CompanionsLayout {
    try_compute_companions(c).unwrap_or_default()
}

fn try_compute_workspaces(c: RectI) -> Option<WorkspacesLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let name_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(30.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let create_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(30.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let list_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: percent(1.0), height: auto() },
        ..Default::default()
    }).ok()?;
    let left_n = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(270.0), height: percent(1.0) },
            padding: Rect { left: length(12.0), right: length(12.0), top: length(40.0), bottom: length(12.0) },
            gap: Size { width: length(0.0), height: length(8.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[name_n, create_n, list_n],
    ).ok()?;
    let right_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: auto(), height: percent(1.0) },
        ..Default::default()
    }).ok()?;
    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(18.0), right: length(18.0), top: length(12.0), bottom: length(16.0) },
            gap: Size { width: length(14.0), height: length(0.0) },
            ..Default::default()
        },
        &[left_n, right_n],
    ).ok()?;

    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let (ox, oy) = (c.x as f32, c.y as f32);
    let lc_l = t.layout(left_n).ok()?;
    let (lx, ly) = (ox + lc_l.location.x, oy + lc_l.location.y);
    let name_box = rect_of(&t, name_n, lx, ly);

    Some(WorkspacesLayout {
        left_col: rect_of(&t, left_n, ox, oy),
        name_box,
        name_edit: RectI::new(name_box.x + 10, name_box.y + 5, (name_box.w - 20).max(40), 20),
        create_btn: rect_of(&t, create_n, lx, ly),
        list_area: rect_of(&t, list_n, lx, ly),
        right_col: rect_of(&t, right_n, ox, oy),
    })
}

pub fn compute_workspaces(c: RectI) -> WorkspacesLayout {
    try_compute_workspaces(c).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_studio_layout_cache_and_bounds() {
        let mut cache = StudioLayoutCache::default();
        let small = cache.resolve(80, 80, false);
        assert_eq!(small.shell.sidebar.w, SIDEBAR_W);
        assert!(small.catalog.search_edit.w >= 40);

        let full = cache.resolve(1280, 800, false);
        assert!(full.shell.content.w > 800);
        assert!(full.catalog.inspector.w >= 296);
        assert!(full.assistant.col_left.w > 0);
        assert!(full.workspaces.right_col.w > 0);
        assert_eq!(full.companions.slots.len(), 3);

        let showcase = cache.resolve(1280, 800, true);
        assert!(showcase.catalog.inspector.w > full.catalog.inspector.w);
        assert_eq!(showcase.shell, full.shell);
    }
}
