use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture;
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowRect, SetWindowPos,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
};

use crate::platform::gfx::RectI;

use super::{
    HitCmd, ScrollDrag, ScrollTarget, StudioTab, StudioWindow,
};

mod dispatch;
mod keyboard;
mod shell_dispatch;
mod window_proc;
#[cfg(test)]
pub(in crate::ui::studio) use keyboard::EscAction;

impl StudioWindow {
    pub(in crate::ui::studio) fn handle_double_click(&mut self, x: i32, y: i32) {
        let shell = self.layouts().shell;
        if y <= shell.header.y + shell.header.h
            && x > shell.sidebar.x + shell.sidebar.w
            && x < shell.btn_min.x
        {
            self.toggle_maximize();
            return;
        }
        if self.tab != StudioTab::Catalog {
            return;
        }
        let Some(idx) = self.zones.iter().rev().find_map(|z| match z.cmd {
            HitCmd::SelectGroup(i) if z.rect.contains(x, y) => Some(i),
            HitCmd::AssignCompanionSlot(_, _) if z.rect.contains(x, y) => Some(self.selected_group_idx),
            _ => None,
        }) else {
            return;
        };
        if let Some(v0) = self.filtered_groups.get(idx).and_then(|g| g.variants.first()).cloned() {
            if let Some(slot) = self.picking_companion_slot {
                self.dispatch_cmd(HitCmd::AssignCompanionSlot(slot, v0.id.clone()));
            } else {
                self.dispatch_cmd(HitCmd::SelectGroup(idx));
                self.dispatch_cmd(HitCmd::ApplyAsMain(v0.id.clone(), v0.name.clone()));
            }
            self.flash_card_until = Some((idx, Instant::now() + Duration::from_millis(420)));
            self.invalidate();
        }
    }

    pub(in crate::ui::studio) fn handle_right_click(&mut self, x: i32, y: i32) {
        if self.tab != StudioTab::Catalog {
            return;
        }
        let found = self.zones.iter().rev().find_map(|z| match z.cmd {
            HitCmd::SelectGroup(i) if z.rect.contains(x, y) => Some(i),
            _ => None,
        });
        if let Some(idx) = found {
            if let Some(v0) = self.filtered_groups.get(idx).and_then(|g| g.variants.first()) {
                self.overlay.active = super::widgets::overlay_state::ActiveOverlay::ContextMenu {
                    anchor: RectI::new(x, y, 0, 0),
                    pet_id: v0.id.clone(),
                    group_idx: idx,
                };
                self.sync_child_edits();
                self.invalidate();
                return;
            }
        }
        if matches!(self.overlay.active, super::widgets::overlay_state::ActiveOverlay::ContextMenu { .. }) {
            self.dismiss_all_overlays();
            self.invalidate();
        }
    }

    pub(in crate::ui::studio) fn handle_click(&mut self, x: i32, y: i32) {
        for sb in self.scrollbar_tracks.clone() {
            let hit_track = RectI::new(sb.track.x - self.dpi_scale.dp(4), sb.track.y, sb.track.w + self.dpi_scale.dp(8), sb.track.h);
            if sb.thumb.contains(x, y) {
                self.anim_clear_scroll();
                let grab_off_y = y - sb.thumb.y;
                self.scroll_drag = Some(ScrollDrag {
                    target: sb.target,
                    track: sb.track,
                    thumb_h: sb.thumb.h,
                    grab_off_y,
                    max_scroll: sb.max_scroll,
                });
                unsafe { SetCapture(self.hwnd) };
                self.invalidate();
                return;
            }
            if hit_track.contains(x, y) {
                self.anim_clear_scroll();
                let grab_off_y = sb.thumb.h / 2;
                let avail = (sb.track.h - sb.thumb.h).max(1) as f32;
                let ratio = ((y - grab_off_y - sb.track.y) as f32 / avail).clamp(0.0, 1.0);
                self.apply_scroll_value(sb.target, (ratio * sb.max_scroll as f32).round() as i32);
                self.scroll_drag = Some(ScrollDrag {
                    target: sb.target,
                    track: sb.track,
                    thumb_h: sb.thumb.h,
                    grab_off_y,
                    max_scroll: sb.max_scroll,
                });
                unsafe { SetCapture(self.hwnd) };
                self.invalidate();
                return;
            }
        }
        for z in self.zones.iter().rev().cloned() {
            if z.rect.contains(x, y) {
                self.last_click_x = x;
                self.last_hit_rect = z.rect;
                if self.sys_tab.editing_field.is_some()
                    && !matches!(
                        z.cmd,
                        HitCmd::System(super::tab_system::SysCmd::FocusNumericField(_))
                    )
                {
                    self.commit_sys_numeric_edit();
                }
                self.dispatch_cmd(z.cmd);
                return;
            }
        }
        if self.sys_tab.editing_field.is_some() {
            self.commit_sys_numeric_edit();
            self.invalidate();
        }
        if Self::overlay_is_blocking(&self.overlay.active) {
            self.dismiss_all_overlays();
            self.invalidate();
            return;
        }
        let shell = self.layouts().shell;
        if y <= shell.header.y + shell.header.h
            && x > shell.sidebar.x + shell.sidebar.w
            && x < shell.btn_min.x
            && !self.maximized
        {
            let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
            unsafe {
                GetCursorPos(&mut cur);
                GetWindowRect(self.hwnd, &mut rc);
                SetCapture(self.hwnd);
            }
            self.dragging = true;
            self.drag_off = POINT { x: cur.x - rc.left, y: cur.y - rc.top };
        }
    }

    pub(in crate::ui::studio) fn hover_sig(&self, x: i32, y: i32) -> Option<(i32, i32, i32, i32)> {
        for sb in &self.scrollbar_tracks {
            let hit_track = RectI::new(sb.track.x - self.dpi_scale.dp(4), sb.track.y, sb.track.w + self.dpi_scale.dp(8), sb.track.h);
            if sb.thumb.contains(x, y) || hit_track.contains(x, y) {
                return Some((sb.track.x, sb.track.y, sb.track.w, sb.track.h));
            }
        }
        self.zones
            .iter()
            .rev()
            .find(|z| z.rect.contains(x, y))
            .map(|z| (z.rect.x, z.rect.y, z.rect.w, z.rect.h))
    }

    pub(in crate::ui::studio) unsafe fn handle_mouse_move(&mut self, hwnd: HWND, lparam: LPARAM) {
        let (mx, my) = ((lparam & 0xFFFF) as i16 as i32, ((lparam >> 16) & 0xFFFF) as i16 as i32);
        if let Some(sd) = self.scroll_drag {
            self.anim_clear_scroll();
            let avail = (sd.track.h - sd.thumb_h).max(1) as f32;
            let ratio = ((my - sd.grab_off_y - sd.track.y) as f32 / avail).clamp(0.0, 1.0);
            self.apply_scroll_value(sd.target, (ratio * sd.max_scroll as f32).round() as i32);
            if sd.target == ScrollTarget::Settings {
                self.sync_child_edits();
            }
            self.hover_pt = (mx, my);
            self.invalidate();
            return;
        }
        if self.dragging {
            let mut cur = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cur);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                cur.x - self.drag_off.x,
                cur.y - self.drag_off.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        } else {
            if (mx, my) != self.hover_pt {
                self.suppress_flank_hover = false;
            }
            self.hover_pt = (mx, my);
            let sig = self.hover_sig(mx, my);
            if sig != self.last_hover_sig {
                let prev = self.last_hover_sig;
                self.last_hover_sig = sig;
                self.anim_on_hover_change(sig);
                if self.anim_is_active() {
                    self.ensure_anim_timer();
                }
                let sb_w = self.animated_sidebar_w();
                let touches_collapsed_sb = self.is_sidebar_collapsed()
                    && (prev.is_some_and(|(x, _, _, _)| x < sb_w)
                        || sig.is_some_and(|(x, _, _, _)| x < sb_w));
                if touches_collapsed_sb {
                    self.invalidate();
                } else {
                    match (prev, sig) {
                        (Some((ax, ay, aw, ah)), Some((bx, by, bw, bh))) => {
                            let u = super::layout::union_rect(
                                RectI::new(ax, ay, aw, ah),
                                RectI::new(bx, by, bw, bh),
                            );
                            self.invalidate_rect(u);
                        }
                        (Some((x, y, w, h)), None) | (None, Some((x, y, w, h))) => {
                            self.invalidate_rect(RectI::new(x, y, w, h));
                        }
                        (None, None) => self.invalidate(),
                    }
                }
            }
        }
    }

    pub(in crate::ui::studio) fn handle_anim_timer(&mut self) {
        let sidebar_was_anim = self.anim.sidebar_expand.is_some_and(|t| t.active);
        let only_hover = self.anim_only_hover_active();
        let active = self.anim_tick_now();
        if let Some((target, val)) = self.anim_active_scroll_step() {
            let prev_set = self.set_scroll;
            self.apply_scroll_value(target, val);
            // P1 Scroll Guard: never call sync_child_edits() on Catalog/Assistant/Workspaces;
            // on Settings only when rounded scroll offset moved >= 1px.
            if target == ScrollTarget::Settings && (self.set_scroll - prev_set).abs() >= 1 {
                self.sync_child_edits();
            }
        }
        if sidebar_was_anim {
            self.sync_child_edits();
        }
        if only_hover {
            if let Some((x, y, w, h)) = self.anim.hover_rect {
                self.invalidate_rect(RectI::new(x, y, w, h));
            } else {
                self.invalidate();
            }
        } else {
            self.invalidate();
        }
        if !active {
            self.stop_anim_timer();
            self.anim_clear_scroll();
        }
    }

    pub(in crate::ui::studio) unsafe fn handle_mouse_wheel(&mut self, hwnd: HWND, wparam: WPARAM) {
        let step = if ((wparam >> 16) as i16) > 0 { -56 } else { 56 };
        let (mut cur, mut rc) = (POINT { x: 0, y: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        GetCursorPos(&mut cur);
        GetWindowRect(hwnd, &mut rc);
        let mut client_pt = cur;
        ScreenToClient(hwnd, &mut client_pt);
        if Self::overlay_is_blocking(&self.overlay.active) {
            if Self::overlay_should_dismiss_on_wheel(&self.overlay.active, (client_pt.x, client_pt.y), self.overlay.last_overlay_rect) {
                self.dismiss_all_overlays();
                self.invalidate();
            } else if Self::overlay_is_scrollable(&self.overlay.active) {
                return;
            }
            return;
        }
        let layouts = self.layouts();
        let cat_l = layouts.catalog;
        let wheel_spec: Option<(ScrollTarget, i32, i32, i32)> = match self.tab {
            StudioTab::Catalog if cur.x - rc.left >= cat_l.inspector.x => {
                if !self.has_active_overlay_popover() {
                    let variants = self
                        .filtered_groups
                        .get(self.selected_group_idx)
                        .map(|g| g.variants.clone())
                        .unwrap_or_default();
                    if variants.len() > 1 {
                        let cur_idx = variants
                            .iter()
                            .position(|v| v.id == self.selected_variant_id)
                            .unwrap_or(0);
                        let next_idx = super::tab_catalog::cycle_outfit_index(
                            variants.len(),
                            cur_idx,
                            step > 0,
                        );
                        self.selected_variant_id = variants[next_idx].id.clone();
                        self.hover_outfit_idx = None;
                        self.suppress_flank_hover = true;
                        self.ensure_preview_loaded();
                        self.invalidate();
                    }
                }
                return;
            }
            StudioTab::Catalog => {
                Some((ScrollTarget::CatalogGrid, self.grid_scroll, self.grid_max_scroll, step))
            }
            StudioTab::Assistant => {
                let ast_l = layouts.assistant;
                if cur.x - rc.left >= ast_l.col_right.x {
                    Some((ScrollTarget::BridgeRelay, self.bridge_scroll, self.bridge_max_scroll, step))
                } else {
                    Some((ScrollTarget::Assistant, self.assist_scroll, self.assist_max_scroll, step))
                }
            }
            StudioTab::Mcp => {
                Some((ScrollTarget::McpLogs, self.mcp_log_scroll, self.mcp_log_max_scroll, step))
            }
            StudioTab::Workspaces => {
                let ws_l = layouts.workspaces;
                let mx = cur.x - rc.left;
                if mx >= ws_l.left_col.x && mx <= ws_l.left_col.x + ws_l.left_col.w {
                    Some((ScrollTarget::WorkspaceList, self.ws_list_scroll, self.ws_list_max_scroll, step))
                } else {
                    Some((ScrollTarget::WorkspaceRight, self.ws_scroll, self.ws_max_scroll, step))
                }
            }
            StudioTab::Quota => {
                Some((ScrollTarget::Quota, self.quota_scroll, self.quota_max_scroll, step))
            }
            StudioTab::System => {
                Some((ScrollTarget::System, self.sys_tab.scroll, self.sys_tab.max_scroll, step))
            }
            StudioTab::Settings => {
                Some((ScrollTarget::Settings, self.set_scroll, self.set_max_scroll, step))
            }
            StudioTab::Companions => {
                let chem_card = self.squad_chem_card_rect();
                if chem_card.contains(cur.x - rc.left, cur.y - rc.top) {
                    Some((ScrollTarget::SquadChem, self.chem_scroll, self.chem_max_scroll, step / 2))
                } else {
                    None
                }
            }
        };
        if let Some((target, cur_v, max_v, delta)) = wheel_spec {
            let base = self.anim_scroll_target_value(target, cur_v);
            let dest = (base + delta).clamp(0, max_v.max(0));
            if self.anim.reduced_motion {
                self.anim_clear_scroll();
                self.apply_scroll_value(target, dest);
                if target == ScrollTarget::Settings && (dest - cur_v).abs() >= 1 {
                    self.sync_child_edits();
                }
            } else if dest != cur_v || self.anim_is_active() {
                self.anim_set_scroll_target(target, cur_v, dest);
                self.ensure_anim_timer();
            }
        }
        self.invalidate();
    }

}