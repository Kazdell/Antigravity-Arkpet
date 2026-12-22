use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::WPARAM;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ShowWindow, SW_SHOW,
};


use super::super::{
    HitCmd, ScrollTarget, StudioTab, StudioWindow,
};

impl StudioWindow {
    pub(in crate::ui::studio) fn apply_scroll_value(&mut self, target: ScrollTarget, val: i32) {
        match target {
            ScrollTarget::CatalogGrid => self.grid_scroll = val.clamp(0, self.grid_max_scroll.max(0)),
            ScrollTarget::CatalogSkins => self.skin_scroll = val.clamp(0, self.skin_max_scroll.max(0)),
            ScrollTarget::Assistant => self.assist_scroll = val.clamp(0, self.assist_max_scroll.max(0)),
            ScrollTarget::BridgeRelay => self.bridge_scroll = val.clamp(0, self.bridge_max_scroll.max(0)),
            ScrollTarget::McpLogs => self.mcp_log_scroll = val.clamp(0, self.mcp_log_max_scroll.max(0)),
            ScrollTarget::WorkspaceList => {
                self.ws_list_scroll = val.clamp(0, self.ws_list_max_scroll.max(0))
            }
            ScrollTarget::WorkspaceRight => self.ws_scroll = val.clamp(0, self.ws_max_scroll.max(0)),
            ScrollTarget::Quota => self.quota_scroll = val.clamp(0, self.quota_max_scroll.max(0)),
            ScrollTarget::Settings => self.set_scroll = val.clamp(0, self.set_max_scroll.max(0)),
            ScrollTarget::SquadChem => self.chem_scroll = val.clamp(0, self.chem_max_scroll.max(0)),
        }
    }

    pub(in crate::ui::studio) fn handle_shortcut_key(&mut self, vk: usize) -> bool {
        if self.handle_hotkey_capture_key(vk as u32) {
            return true;
        }
        let ctrl_down = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
        if vk == 0x1B {
            if self.ctx_menu.take().is_some() {
                self.invalidate();
                return true;
            }
            if self.conv_popover_open {
                self.conv_popover_open = false;
                self.invalidate();
                return true;
            }
            if self.model_popover_open {
                self.model_popover_open = false;
                self.invalidate();
                return true;
            }
            if self.picking_companion_slot.take().is_some() {
                self.invalidate();
                return true;
            }
            if self.tab == StudioTab::Catalog && !self.search_query.is_empty() {
                self.dispatch_cmd(HitCmd::ClearSearch);
                return true;
            }
            self.dispatch_cmd(HitCmd::Close);
            return true;
        }
        if (ctrl_down && (vk == 0x46 || vk == 0x4B)) || (!ctrl_down && vk == 0xBF && self.focused_edit.is_none()) {
            self.tab = StudioTab::Catalog;
            self.sync_child_edits();
            if !self.edit_search.is_null() {
                unsafe {
                    ShowWindow(self.edit_search, SW_SHOW);
                    SetFocus(self.edit_search);
                }
            }
            self.invalidate();
            return true;
        }
        if ctrl_down {
            if let 0x31..=0x37 = vk {
                let target = match vk {
                    0x31 => StudioTab::Catalog,
                    0x32 => StudioTab::Companions,
                    0x33 => StudioTab::Quota,
                    0x34 => StudioTab::Assistant,
                    0x35 => StudioTab::Mcp,
                    0x36 => StudioTab::Workspaces,
                    _ => StudioTab::Settings,
                };
                self.dispatch_cmd(HitCmd::Tab(target));
                return true;
            }
            return false;
        }
        if self.tab != StudioTab::Catalog || self.focused_edit.is_some() {
            return false;
        }
        let len = self.filtered_groups.len();
        match vk {
            0x25..=0x28 if len > 0 => {
                let grid_area = self.layouts().catalog.grid_area;
                let (cols, card_h, _, _) = self.catalog_grid_metrics(grid_area);
                let cur = self.selected_group_idx.min(len - 1);
                let next = match vk {
                    0x25 => cur.saturating_sub(1),
                    0x27 => (cur + 1).min(len - 1),
                    0x26 => cur.saturating_sub(cols),
                    _ => (cur + cols).min(len - 1),
                };
                self.keyboard_card_focus = true;
                let header_h = self.catalog_top_strip_height();
                let view_h = (grid_area.h - header_h).max(40);
                let gap = self.dpi_scale.dp(10);
                let row_top = (next / cols) as i32 * (card_h + gap);
                let row_bot = row_top + card_h;
                if row_top < self.grid_scroll {
                    self.grid_scroll = row_top.max(0);
                } else if row_bot > self.grid_scroll + view_h {
                    self.grid_scroll = (row_bot - view_h).clamp(0, self.grid_max_scroll.max(0));
                }
                self.handle_select_group(next);
                true
            }
            0x0D => {
                if let Some(v0) = self
                    .filtered_groups
                    .get(self.selected_group_idx)
                    .and_then(|g| g.variants.first())
                    .cloned()
                {
                    if let Some(slot) = self.picking_companion_slot {
                        self.dispatch_cmd(HitCmd::AssignCompanionSlot(slot, v0.id));
                    } else {
                        self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
                    }
                    self.flash_card_until = Some((
                        self.selected_group_idx,
                        Instant::now() + Duration::from_millis(420),
                    ));
                    self.invalidate();
                }
                true
            }
            0x20 => {
                const CLIPS: [&str; 6] = ["idle", "move", "interact", "special", "grab", "fall"];
                let pos = CLIPS.iter().position(|c| *c == self.preview_clip).unwrap_or(0);
                self.preview_clip = CLIPS[(pos + 1) % CLIPS.len()];
                self.invalidate();
                true
            }
            _ => false,
        }
    }

    pub(in crate::ui::studio) fn handle_search_changed(&mut self) {
        let q = self.read_edit(self.edit_search);
        if q == self.search_query {
            return;
        }
        self.search_query = q;
        self.rebuild_filtered_groups();
        self.ensure_preview_loaded();
        self.invalidate();
    }

    pub(in crate::ui::studio) fn handle_edit_enter(&mut self, wparam: WPARAM) {
        match wparam {
            1 => self.dispatch_cmd(HitCmd::GeminiHandoff),
            2 => self.dispatch_cmd(HitCmd::AddNote),
            3 => self.dispatch_cmd(HitCmd::CreateWorkspace),
            4 => self.dispatch_cmd(HitCmd::SaveUserTitle),
            _ => {
                if let Some(v0) = self.filtered_groups.first().and_then(|g| g.variants.first()).cloned() {
                    self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id, v0.name));
                }
            }
        }
    }
}
