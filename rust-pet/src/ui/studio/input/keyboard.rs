use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::WPARAM;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ShowWindow, SW_SHOW,
};


use super::super::{
    HitCmd, ScrollTarget, StudioTab, StudioWindow,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::studio) enum EscAction {
    CloseCtxMenu,
    CloseThemeDropdown,
    CloseCmdPalette,
    CloseConvPopover,
    CloseModelPopover,
    CancelPickCompanion,
    ClearSearch,
    CloseWindow,
}

impl StudioWindow {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::ui::studio) fn resolve_esc_action(
        ctx_menu: bool,
        theme_open: bool,
        cmd_palette_open: bool,
        conv_popover_open: bool,
        model_popover_open: bool,
        picking_companion: bool,
        in_catalog_with_query: bool,
    ) -> EscAction {
        if ctx_menu {
            EscAction::CloseCtxMenu
        } else if theme_open {
            EscAction::CloseThemeDropdown
        } else if cmd_palette_open {
            EscAction::CloseCmdPalette
        } else if conv_popover_open {
            EscAction::CloseConvPopover
        } else if model_popover_open {
            EscAction::CloseModelPopover
        } else if picking_companion {
            EscAction::CancelPickCompanion
        } else if in_catalog_with_query {
            EscAction::ClearSearch
        } else {
            EscAction::CloseWindow
        }
    }

    pub(in crate::ui::studio) fn handle_palette_char(&mut self, ch: u32) -> bool {
        if ch < 0x20 || ch == 0x7F {
            return false;
        }
        if let Some(c) = char::from_u32(ch) {
            self.cmd_palette_query.push(c);
            self.cmd_palette_sel = 0;
            self.invalidate();
            true
        } else {
            false
        }
    }

    pub(in crate::ui::studio) fn apply_scroll_value(&mut self, target: ScrollTarget, val: i32) {
        match target {
            ScrollTarget::CatalogGrid => self.grid_scroll = val.clamp(0, self.grid_max_scroll.max(0)),
            ScrollTarget::Assistant => self.assist_scroll = val.clamp(0, self.assist_max_scroll.max(0)),
            ScrollTarget::BridgeRelay => self.bridge_scroll = val.clamp(0, self.bridge_max_scroll.max(0)),
            ScrollTarget::McpLogs => self.mcp_log_scroll = val.clamp(0, self.mcp_log_max_scroll.max(0)),
            ScrollTarget::WorkspaceList => {
                self.ws_list_scroll = val.clamp(0, self.ws_list_max_scroll.max(0))
            }
            ScrollTarget::WorkspaceRight => self.ws_scroll = val.clamp(0, self.ws_max_scroll.max(0)),
            ScrollTarget::Quota => self.quota_scroll = val.clamp(0, self.quota_max_scroll.max(0)),
            ScrollTarget::System => self.sys_tab.scroll = val.clamp(0, self.sys_tab.max_scroll.max(0)),
            ScrollTarget::Settings => self.set_scroll = val.clamp(0, self.set_max_scroll.max(0)),
            ScrollTarget::SquadChem => self.chem_scroll = val.clamp(0, self.chem_max_scroll.max(0)),
        }
    }

    pub(in crate::ui::studio) fn handle_shortcut_key(&mut self, vk: usize) -> bool {
        if self.handle_hotkey_capture_key(vk as u32) {
            return true;
        }
        if self.tab == StudioTab::System && self.sys_tab.editing_field.is_some() {
            return self.handle_sys_numeric_keydown(vk);
        }
        if self.tab == StudioTab::Workspaces && self.ws_renaming_id.is_some() {
            match vk {
                0x0D => self.dispatch_cmd(HitCmd::CommitRenameWorkspace),
                0x1B => self.dispatch_cmd(HitCmd::CancelRenameWorkspace),
                0x08 => {
                    self.ws_rename_buf.pop();
                    self.invalidate();
                }
                _ => {}
            }
            return true;
        }
        let ctrl_down = unsafe { (GetKeyState(0x11) as u16 & 0x8000) != 0 };
        if vk == 0x1B {
            match Self::resolve_esc_action(
                self.ctx_menu.is_some(),
                self.theme_dropdown_open,
                self.cmd_palette_open,
                self.conv_popover_open,
                self.model_popover_open,
                self.picking_companion_slot.is_some(),
                self.tab == StudioTab::Catalog && !self.search_query.is_empty(),
            ) {
                EscAction::CloseCtxMenu => {
                    self.ctx_menu = None;
                    self.invalidate();
                }
                EscAction::CloseThemeDropdown => {
                    self.theme_dropdown_open = false;
                    self.invalidate();
                }
                EscAction::CloseCmdPalette => {
                    self.cmd_palette_open = false;
                    self.cmd_palette_query.clear();
                    self.cmd_palette_sel = 0;
                    self.invalidate();
                }
                EscAction::CloseConvPopover => {
                    self.conv_popover_open = false;
                    self.invalidate();
                }
                EscAction::CloseModelPopover => {
                    self.model_popover_open = false;
                    self.invalidate();
                }
                EscAction::CancelPickCompanion => {
                    self.picking_companion_slot = None;
                    self.invalidate();
                }
                EscAction::ClearSearch => self.dispatch_cmd(HitCmd::ClearSearch),
                EscAction::CloseWindow => self.dispatch_cmd(HitCmd::Close),
            }
            return true;
        }
        if ctrl_down && vk == 0x42 {
            self.dispatch_cmd(HitCmd::ToggleSidebar);
            return true;
        }
        if ctrl_down && vk == 0x4B {
            self.dispatch_cmd(HitCmd::ToggleCmdPalette);
            return true;
        }
        if self.cmd_palette_open {
            let len = self.cmd_palette_entries().len();
            return match vk {
                0x26 => {
                    self.cmd_palette_sel = Self::move_palette_sel(self.cmd_palette_sel, len, false);
                    self.invalidate();
                    true
                }
                0x28 => {
                    self.cmd_palette_sel = Self::move_palette_sel(self.cmd_palette_sel, len, true);
                    self.invalidate();
                    true
                }
                0x0D => {
                    self.dispatch_cmd(HitCmd::ExecCmdPalette(self.cmd_palette_sel));
                    true
                }
                0x08 => {
                    self.cmd_palette_query.pop();
                    self.cmd_palette_sel = 0;
                    self.invalidate();
                    true
                }
                _ => false,
            };
        }
        if (ctrl_down && vk == 0x46) || (!ctrl_down && vk == 0xBF && self.focused_edit.is_none()) {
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
            if let 0x31..=0x38 = vk {
                let tabs = self.visible_tabs();
                if let Some(&target) = tabs.get(vk - 0x31) {
                    self.dispatch_cmd(HitCmd::Tab(target));
                }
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
                        self.dispatch_cmd(HitCmd::AssignCompanionSlot(slot, v0.id.clone()));
                    } else {
                        self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id.clone(), v0.name.clone()));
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
                let clips = self.preview_available_clips();
                let pos = clips.iter().position(|(k, _)| *k == self.preview_clip).unwrap_or(0);
                self.preview_clip = clips[(pos + 1) % clips.len()].0;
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
                    self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id.clone(), v0.name.clone()));
                }
            }
        }
    }
}
