//! Pure-Rust CSS Flexbox layouts for Pet Studio powered by `taffy`.

use taffy::prelude::*;

use crate::platform::gfx::RectI;
use crate::ui::theme::{DpiScale, ROW_H_DP};

use super::{
    CatalogViewMode, StudioTab, StudioWindow, HEADER_H, SIDEBAR_W_RAIL, STATUSBAR_H,
};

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

#[derive(Debug, Clone, Copy, Default)]
pub struct StudioLayoutCache {
    key: Option<(i32, i32, i32, u32, usize)>,
    pub shell: ShellLayout,
    pub catalog: CatalogLayout,
    pub assistant: AssistantLayout,
    pub companions: CompanionsLayout,
    pub workspaces: WorkspacesLayout,
}

impl StudioLayoutCache {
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
        let size_or_scale_changed =
            self.key.is_none_or(|(w, h, sw, s, _)| w != win_w || h != win_h || sw != sidebar_w || s != scale_bits);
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

fn try_compute_shell_w(win_w: i32, win_h: i32, sidebar_w_px: i32, scale: DpiScale) -> Option<ShellLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let sidebar_w = sidebar_w_px.max(scale.dp(SIDEBAR_W_RAIL)) as f32;
    let header_h = scale.dp(HEADER_H) as f32;
    let status_h = scale.dp(STATUSBAR_H) as f32;
    let btn_w = scale.dp(30) as f32;
    let btn_h = scale.dp(28) as f32;
    let sidebar_n = t.new_leaf(Style {
        size: Size { width: length(sidebar_w), height: percent(1.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;

    let hdr_spacer = t.new_leaf(Style { flex_grow: 1.0, ..Default::default() }).ok()?;
    let min_n = t.new_leaf(Style {
        size: Size { width: length(btn_w), height: length(btn_h) },
        ..Default::default()
    }).ok()?;
    let max_n = t.new_leaf(Style {
        size: Size { width: length(btn_w), height: length(btn_h) },
        ..Default::default()
    }).ok()?;
    let cls_n = t.new_leaf(Style {
        size: Size { width: length(btn_w), height: length(btn_h) },
        ..Default::default()
    }).ok()?;
    let header_n = t.new_with_children(
        Style {
            size: Size { width: percent(1.0), height: length(header_h) },
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::CENTER,
            padding: Rect { left: length(scale.dp(20) as f32), right: length(scale.dp(14) as f32), top: length(0.0), bottom: length(0.0) },
            gap: Size { width: length(scale.dp(4) as f32), height: length(0.0) },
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

    let main_row = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            flex_grow: 1.0,
            size: Size { width: percent(1.0), height: auto() },
            ..Default::default()
        },
        &[sidebar_n, right_col],
    ).ok()?;
    let status_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(status_h) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(win_w as f32), height: length(win_h as f32) },
            ..Default::default()
        },
        &[main_row, status_n],
    ).ok()?;

    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let rc_l = t.layout(right_col).ok()?;
    let mr_l = t.layout(main_row).ok()?;
    let hdr_l = t.layout(header_n).ok()?;
    let (rc_x, rc_y) = (mr_l.location.x + rc_l.location.x, mr_l.location.y + rc_l.location.y);

    Some(ShellLayout {
        sidebar: rect_of(&t, sidebar_n, 0.0, 0.0),
        header: rect_of(&t, header_n, rc_x, rc_y),
        content: rect_of(&t, content_n, rc_x, rc_y),
        statusbar: rect_of(&t, status_n, 0.0, 0.0),
        btn_min: rect_of(&t, min_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
        btn_max: rect_of(&t, max_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
        btn_close: rect_of(&t, cls_n, rc_x + hdr_l.location.x, rc_y + hdr_l.location.y),
    })
}

pub fn compute_shell_with_sidebar_w(win_w: i32, win_h: i32, sidebar_w: i32, scale: DpiScale) -> ShellLayout {
    try_compute_shell_w(win_w, win_h, sidebar_w, scale).unwrap_or_default()
}

#[cfg(test)]
pub fn compute_shell(win_w: i32, win_h: i32, collapsed: bool, scale: DpiScale) -> ShellLayout {
    use super::SIDEBAR_W_EXPANDED;
    let sw = scale.dp(if collapsed { SIDEBAR_W_RAIL } else { SIDEBAR_W_EXPANDED });
    compute_shell_with_sidebar_w(win_w, win_h, sw, scale)
}

fn try_compute_catalog(c: RectI, win_w: i32, scale: DpiScale) -> Option<CatalogLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let bar_h = scale.dp(34) as f32;
    let search_n = t.new_leaf(Style {
        flex_grow: 1.0,
        size: Size { width: auto(), height: length(bar_h) },
        ..Default::default()
    }).ok()?;
    let import_n = t.new_leaf(Style {
        size: Size { width: length(scale.dp(36) as f32), height: length(bar_h) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let topbar = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(bar_h) },
            gap: Size { width: length(scale.dp(10) as f32), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[search_n, import_n],
    ).ok()?;

    let filters_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(scale.dp(66) as f32) },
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
            gap: Size { width: length(0.0), height: length(scale.dp(8) as f32) },
            ..Default::default()
        },
        &[topbar, filters_n, grid_n],
    ).ok()?;

    let insp_w = scale.dp(if win_w <= scale.dp(1000) { 288 } else { 332 }) as f32;
    let insp_n = t.new_leaf(Style {
        size: Size { width: length(insp_w), height: percent(1.0) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect {
                left: length(scale.dp(18) as f32),
                right: length(scale.dp(16) as f32),
                top: length(scale.dp(12) as f32),
                bottom: length(scale.dp(14) as f32),
            },
            gap: Size { width: length(scale.dp(14) as f32), height: length(0.0) },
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
    let search_edit = RectI::new(
        search_box.x + scale.dp(34),
        search_box.y + scale.dp(7),
        (search_box.w - scale.dp(44)).max(40),
        scale.dp(20),
    );

    Some(CatalogLayout {
        search_box,
        search_edit,
        import_btn: rect_of(&t, import_n, lx + tb_l.location.x, ly + tb_l.location.y),
        filters_bar: rect_of(&t, filters_n, lx, ly),
        grid_area: rect_of(&t, grid_n, lx, ly),
        inspector: rect_of(&t, insp_n, ox, oy),
    })
}

pub fn compute_catalog(c: RectI, win_w: i32, scale: DpiScale) -> CatalogLayout {
    try_compute_catalog(c, win_w, scale).unwrap_or_default()
}

fn try_compute_assistant(c: RectI, scale: DpiScale) -> Option<AssistantLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let row_h = scale.dp(32) as f32;
    let card_h = scale.dp(76) as f32;

    let g_in = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(row_h) }, ..Default::default() }).ok()?;
    let g_s = t.new_leaf(Style { size: Size { width: length(scale.dp(164) as f32), height: length(row_h) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
    let g_card = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::FLEX_END,
            size: Size { width: percent(1.0), height: length(card_h) },
            padding: Rect { left: length(scale.dp(14) as f32), right: length(scale.dp(14) as f32), top: length(scale.dp(12) as f32), bottom: length(scale.dp(12) as f32) },
            gap: Size { width: length(scale.dp(8) as f32), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &[g_in, g_s],
    ).ok()?;

    let col_l = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: percent(1.0) }, ..Default::default() }).ok()?;
    let col_r = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: percent(1.0) }, ..Default::default() }).ok()?;
    let cols = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            flex_grow: 1.0,
            size: Size { width: percent(1.0), height: auto() },
            gap: Size { width: length(scale.dp(14) as f32), height: length(0.0) },
            ..Default::default()
        },
        &[col_l, col_r],
    ).ok()?;

    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(scale.dp(18) as f32), right: length(scale.dp(18) as f32), top: length(scale.dp(12) as f32), bottom: length(scale.dp(16) as f32) },
            gap: Size { width: length(0.0), height: length(scale.dp(12) as f32) },
            ..Default::default()
        },
        &[g_card, cols],
    ).ok()?;

    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let (ox, oy) = (c.x as f32, c.y as f32);
    let gc_l = t.layout(g_card).ok()?;
    let cs_l = t.layout(cols).ok()?;

    let gemini_box = rect_of(&t, g_in, ox + gc_l.location.x, oy + gc_l.location.y);
    let col_left = rect_of(&t, col_l, ox + cs_l.location.x, oy + cs_l.location.y);
    let col_right = rect_of(&t, col_r, ox + cs_l.location.x, oy + cs_l.location.y);

    // Merged note/reminder input row directly inside top of col_left
    let ny = col_left.y + scale.dp(42);
    let nh = scale.dp(30);
    let n_add_w = scale.dp(92);
    let r_add_w = scale.dp(106);
    let gap = scale.dp(6);
    let rem_add = RectI::new(col_left.x + col_left.w - scale.dp(14) - r_add_w, ny, r_add_w, nh);
    let note_add = RectI::new(rem_add.x - gap - n_add_w, ny, n_add_w, nh);
    let note_box_w = (note_add.x - gap - (col_left.x + scale.dp(14))).max(80);
    let note_box = RectI::new(col_left.x + scale.dp(14), ny, note_box_w, nh);

    Some(AssistantLayout {
        gemini_card: rect_of(&t, g_card, ox, oy),
        gemini_box,
        gemini_edit: RectI::new(gemini_box.x + scale.dp(10), gemini_box.y + scale.dp(6), (gemini_box.w - scale.dp(20)).max(40), scale.dp(20)),
        gemini_send: rect_of(&t, g_s, ox + gc_l.location.x, oy + gc_l.location.y),
        note_card: col_left,
        note_box,
        note_edit: RectI::new(note_box.x + scale.dp(10), note_box.y + scale.dp(5), (note_box.w - scale.dp(20)).max(40), scale.dp(20)),
        note_add,
        rem_add,
        col_left,
        col_right,
    })
}

pub fn compute_assistant(c: RectI, scale: DpiScale) -> AssistantLayout {
    try_compute_assistant(c, scale).unwrap_or_default()
}

fn try_compute_companions(c: RectI, scale: DpiScale, comp_max: usize) -> Option<CompanionsLayout> {
    let slot_count = comp_max.clamp(1, 5);
    let mut t: TaffyTree<()> = TaffyTree::new();
    let slot_h = scale.dp(178) as f32;
    let col_gap = scale.dp(10) as f32;

    let act_n = t.new_leaf(Style { size: Size { width: percent(1.0), height: length(scale.dp(54) as f32) }, flex_shrink: 0.0, ..Default::default() }).ok()?;
    let mut slot_nodes = Vec::with_capacity(slot_count);
    for _ in 0..slot_count {
        slot_nodes.push(t.new_leaf(Style { flex_grow: 1.0, size: Size { width: auto(), height: length(slot_h) }, ..Default::default() }).ok()?);
    }
    let slots_block = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Row,
            size: Size { width: percent(1.0), height: length(slot_h) },
            gap: Size { width: length(col_gap), height: length(0.0) },
            flex_shrink: 0.0,
            ..Default::default()
        },
        &slot_nodes,
    ).ok()?;

    let sw_n = t.new_leaf(Style { flex_grow: 1.0, size: Size { width: percent(1.0), height: auto() }, min_size: Size { width: auto(), height: length(scale.dp(200) as f32) }, ..Default::default() }).ok()?;
    let root = t.new_with_children(
        Style {
            flex_direction: FlexDirection::Column,
            size: Size { width: length(c.w as f32), height: length(c.h as f32) },
            padding: Rect { left: length(scale.dp(20) as f32), right: length(scale.dp(20) as f32), top: length(scale.dp(10) as f32), bottom: length(scale.dp(12) as f32) },
            gap: Size { width: length(0.0), height: length(scale.dp(10) as f32) },
            ..Default::default()
        },
        &[act_n, slots_block, sw_n],
    ).ok()?;
    t.compute_layout(root, Size::MAX_CONTENT).ok()?;
    let (ox, oy) = (c.x as f32, c.y as f32);
    let sb_l = t.layout(slots_block).ok()?;
    let s_ox = ox + sb_l.location.x;
    let s_oy = oy + sb_l.location.y;

    let mut slots = [RectI::default(); 5];
    for (idx, n) in slot_nodes.iter().enumerate() {
        slots[idx] = rect_of(&t, *n, s_ox, s_oy);
    }

    Some(CompanionsLayout {
        action_row: rect_of(&t, act_n, ox, oy),
        slots,
        slot_count,
        swarm_card: rect_of(&t, sw_n, ox, oy),
    })
}

pub fn compute_companions(c: RectI, scale: DpiScale, comp_max: usize) -> CompanionsLayout {
    try_compute_companions(c, scale, comp_max).unwrap_or_default()
}

fn try_compute_workspaces(c: RectI, scale: DpiScale) -> Option<WorkspacesLayout> {
    let mut t: TaffyTree<()> = TaffyTree::new();
    let item_h = scale.dp(30) as f32;
    let name_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(item_h) },
        flex_shrink: 0.0,
        ..Default::default()
    }).ok()?;
    let create_n = t.new_leaf(Style {
        size: Size { width: percent(1.0), height: length(item_h) },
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
            size: Size { width: length(scale.dp(270) as f32), height: percent(1.0) },
            padding: Rect { left: length(scale.dp(12) as f32), right: length(scale.dp(12) as f32), top: length(scale.dp(40) as f32), bottom: length(scale.dp(12) as f32) },
            gap: Size { width: length(0.0), height: length(scale.dp(8) as f32) },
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
            padding: Rect { left: length(scale.dp(18) as f32), right: length(scale.dp(18) as f32), top: length(scale.dp(12) as f32), bottom: length(scale.dp(16) as f32) },
            gap: Size { width: length(scale.dp(14) as f32), height: length(0.0) },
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
        name_edit: RectI::new(name_box.x + scale.dp(10), name_box.y + scale.dp(5), (name_box.w - scale.dp(20)).max(40), scale.dp(20)),
        create_btn: rect_of(&t, create_n, lx, ly),
        list_area: rect_of(&t, list_n, lx, ly),
        right_col: rect_of(&t, right_n, ox, oy),
    })
}

pub fn compute_workspaces(c: RectI, scale: DpiScale) -> WorkspacesLayout {
    try_compute_workspaces(c, scale).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::ui::studio) enum SettingsFilter {
    #[default]
    Basic,
    Advanced,
}

impl StudioWindow {
    pub(in crate::ui::studio) fn settings_user_title_rects(&mut self) -> (RectI, RectI, RectI, RectI, bool) {
        let sc = self.dpi_scale;
        let content = self.layouts().shell.content;
        let clip = RectI::new(content.x + sc.dp(18), content.y + sc.dp(10), content.w - sc.dp(36), content.h - sc.dp(20));
        let inner_w = clip.w - sc.dp(18);
        let left_w = (inner_w - sc.dp(12)) / 2;
        let h = compute_settings_card_heights(sc, false, false, false);
        let btn_h = sc.dp(28).max(28);
        let cy = clip.y - self.set_scroll + h.top_bar_h + h.hdr_h + (h.row_h - btn_h) / 2;
        let right = clip.x + left_w - sc.dp(12);
        let reset_r = RectI::new(right - sc.dp(74), cy, sc.dp(74), btn_h);
        let save_r = RectI::new(reset_r.x - sc.dp(6) - sc.dp(50), cy, sc.dp(50), btn_h);
        let box_r = RectI::new(save_r.x - sc.dp(6) - sc.dp(110), cy, sc.dp(110), btn_h);
        let edit_r = RectI::new(box_r.x + sc.dp(8), box_r.y + sc.dp(5), (box_r.w - sc.dp(16)).max(8), (box_r.h - sc.dp(10)).max(8));
        let in_view = self.settings_filter == super::SettingsFilter::Basic && cy >= clip.y + 2 && cy + btn_h <= clip.y + clip.h - 2;
        (box_r, edit_r, save_r, reset_r, in_view)
    }
    pub(in crate::ui::studio) fn squad_chem_card_rect(&mut self) -> RectI {
        let sc = self.dpi_scale;
        let sw_total = self.layouts().companions.swarm_card;
        let chem_h = (sw_total.h - sc.dp(168)).clamp(sc.dp(220), sc.dp(260));
        RectI::new(sw_total.x, sw_total.y, sw_total.w, chem_h)
    }
    pub(in crate::ui::studio) fn catalog_top_strip_height(&self) -> i32 {
        if self.picking_companion_slot.is_some() {
            self.dpi_scale.dp(44)
        } else if !self.settings.recent_pets.is_empty() {
            self.dpi_scale.dp(42)
        } else {
            0
        }
    }
    pub(in crate::ui::studio) fn catalog_grid_metrics(&self, area: RectI) -> (usize, i32, i32, bool) {
        let sc = self.dpi_scale;
        let is_wide = area.w >= sc.dp(720);
        match self.cat_view_mode {
            CatalogViewMode::Gallery => {
                let target_w = sc.dp(if is_wide { 194 } else { 140 });
                let cols = (area.w / target_w).clamp(2, 6) as usize;
                let card_h = sc.dp(if is_wide { 210 } else { 176 });
                let thumb = sc.dp(if is_wide { 116 } else { 88 });
                (cols, card_h, thumb, true)
            }
            CatalogViewMode::Cards | CatalogViewMode::Showcase => {
                let target_w = sc.dp(if is_wide { 280 } else { 226 });
                let cols = (area.w / target_w).clamp(1, 4) as usize;
                let card_h = sc.dp(if is_wide { 102 } else { 86 });
                let thumb = sc.dp(if is_wide { 68 } else { 54 });
                (cols, card_h, thumb, false)
            }
        }
    }
    pub(in crate::ui::studio) fn sidebar_tab_y(&self, target: StudioTab) -> f32 {
        let s = self.dpi_scale;
        let ny0 = s.dp(168);
        let item_step = s.dp(34);
        let grp_hdr_h = s.dp(17);
        let grp_gap = s.dp(8);
        let g1_y = ny0 + grp_hdr_h;
        let g2_y = g1_y + 2 * item_step + grp_gap + grp_hdr_h;
        let y = match target {
            StudioTab::Catalog => g1_y,
            StudioTab::Companions => g1_y + item_step,
            StudioTab::Quota => g2_y,
            StudioTab::Assistant => g2_y + item_step,
            StudioTab::Mcp => g2_y + 2 * item_step,
            StudioTab::Workspaces => g2_y + 3 * item_step,
            StudioTab::System => g2_y + 4 * item_step,
            StudioTab::Settings => g2_y + 5 * item_step,
        };
        y as f32
    }
}

pub(in crate::ui::studio) struct SettingsCardHeights {
    pub top_bar_h: i32,
    pub hdr_h: i32,
    pub row_h: i32,
    pub hud_h: i32,
    pub ide_h: i32,
    pub perf_h: i32,
    pub pc_h: i32,
    pub ui_h: i32,
    pub adv_phys_h: i32,
    pub adv_ai_h: i32,
}

pub(in crate::ui::studio) fn compute_settings_card_heights(
    sc: DpiScale,
    hud_off: bool,
    is_ollama: bool,
    hk_failed: bool,
) -> SettingsCardHeights {
    let top_bar_h = sc.dp(54 + 8 + 30 + 12);
    let hdr_h = sc.dp(42);
    let row_h = sc.dp(ROW_H_DP).max(30);
    let pad_b = sc.dp(12);
    let kicker_h = sc.dp(22);
    let hud_rows = if hud_off { 6 } else { 8 };
    let hud_h = hdr_h + row_h * hud_rows + pad_b;
    let ide_h = hdr_h + row_h * 5 + sc.dp(46) + pad_b + if hk_failed { sc.dp(30) } else { 0 };
    let perf_h = hdr_h + row_h * 8 + pad_b;
    let pc_rows = if is_ollama { 3 } else { 4 };
    let pc_h = hdr_h + row_h * pc_rows + pad_b;
    let ui_h = hdr_h + row_h * 3 + pad_b;
    let adv_phys_h = hdr_h + kicker_h + row_h * 5 + pad_b;
    let adv_ai_h = hdr_h + kicker_h * 2 + row_h * 7 + pad_b;
    SettingsCardHeights {
        top_bar_h,
        hdr_h,
        row_h,
        hud_h,
        ide_h,
        perf_h,
        pc_h,
        ui_h,
        adv_phys_h,
        adv_ai_h,
    }
}

#[cfg(test)]
mod tests {
    use super::super::SIDEBAR_W_EXPANDED;
    use super::*;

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
}
