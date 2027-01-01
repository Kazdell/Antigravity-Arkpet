#[cfg(feature = "perf_probe")]
use std::time::Instant;

use crate::platform::gfx::{
    draw_divider_1px, fill_rr, fill_rr_border, stroke_rr, RectI,
};
use crate::ui::icons::{draw_icon, IconKind};
use crate::ui::theme::RAD_CTRL;

use super::layout::ShellLayout;
use super::widgets::{BadgeTone, BtnTone};
use super::{HitCmd, SettingsPreset, ShellCmd, StudioTab, StudioWindow};

const STUDIO_DISPLAY_VERSION: &str = "v0.8.17";

/// Pure formatter for the minimal footer bar's ArkPet process metrics (U1.6).
/// Reads only from the cached background snapshot — zero Win32 I/O on render thread.
pub(in crate::ui::studio) fn format_footer_proc_metrics(
    top_procs: &[crate::platform::sys::cleanup::TopProcessGroup],
    sys_used_mb: u64,
    sys_total_mb: u64,
) -> String {
    if let Some(proc_grp) = top_procs.iter().find(|p| {
        let lo = p.exe_name.to_ascii_lowercase();
        lo.contains("rust-pet") || lo.contains("arkpet")
    }) {
        return format!("ArkPet {} MB · CPU —", proc_grp.working_set_mb);
    }
    if sys_total_mb > 0 {
        let used_g = sys_used_mb as f32 / 1024.0;
        let total_g = sys_total_mb as f32 / 1024.0;
        format!("RAM {used_g:.1}/{total_g:.0}G · CPU —")
    } else {
        "ArkPet — MB · CPU —".to_string()
    }
}

impl StudioWindow {
    pub(super) fn render_canvas(&mut self) {
        self.render_canvas_no_present();
        self.surf.present_rgba_rect(&self.canvas, RectI::new(0, 0, self.win_w, self.win_h));
    }

    pub(super) fn render_canvas_no_present(&mut self) {
        let clear_bytes = (self.surf.w.max(self.win_w) as usize)
            .saturating_mul(self.win_h.max(0) as usize)
            .saturating_mul(4)
            .min(self.canvas.len());
        self.canvas[..clear_bytes].fill(0);
        if !self.preserve_zones_on_partial {
            self.zones.clear();
            self.scrollbar_tracks.clear();
            self.overlay.sidebar_tooltip = None;
        }
        let (ww, wh) = (self.win_w, self.win_h);
        let shell = self.layouts().shell;
        let p = self.palette();
        let mica = self.mica_active();
        let c_rail = p.bg_rail(mica);
        let c_canvas = p.bg_canvas(mica);
        let rail_x = shell.sidebar.w as f32;
        let main_h = (shell.statusbar.y).max(0) as f32;
        self.with_pm(|pm| {
            fill_rr(pm, (0.0, 0.0, rail_x, main_h), 0.0, c_rail);
            fill_rr(pm, (rail_x, 0.0, (ww as f32 - rail_x).max(0.0), main_h), 0.0, c_canvas);
            draw_divider_1px(pm, (rail_x, 0.0), (rail_x, main_h), p.border_subtle);
            draw_divider_1px(pm, (rail_x, shell.header.h as f32), (ww as f32, shell.header.h as f32), p.border_subtle);
        });

        self.draw_sidebar(&shell);
        let (theme_btn_rect, preset_btn_rect) = self.draw_header(&shell);
        self.overlay.theme_btn_rect = theme_btn_rect;
        self.overlay.preset_btn_rect = preset_btn_rect;

        match self.tab {
            StudioTab::Catalog => self.draw_tab_catalog(shell.content),
            StudioTab::Assistant => self.draw_tab_assistant(shell.content),
            StudioTab::Mcp => self.draw_tab_mcp(shell.content),
            StudioTab::Workspaces => self.draw_tab_workspaces(shell.content),
            StudioTab::Companions => self.draw_tab_companions(shell.content),
            StudioTab::Quota => self.draw_tab_quota(shell.content),
            StudioTab::System => self.draw_tab_system(shell.content),
            StudioTab::Settings => self.draw_tab_settings(shell.content),
        }

        self.draw_statusbar(&shell);

        self.with_pm(|pm| {
            stroke_rr(pm, (0.5, 0.5, ww as f32 - 1.0, wh as f32 - 1.0), 0.0, 1.0, p.border_subtle);
        });

        // Deferred compact-sidebar tooltip rendered on top of the right-hand workspace pane.
        if !Self::overlay_is_blocking(&self.overlay.active) {
            if let Some((anchor, lbl)) = self.overlay.sidebar_tooltip.clone() {
                self.draw_sidebar_compact_tooltip(anchor, &lbl);
            }
        }

        // Layer 2 & 3: Unified Top-Layer Pass (exclusive ActiveOverlay + backdrop occlusion).
        use super::widgets::overlay_state::ActiveOverlay;
        self.overlay.last_overlay_rect = None;
        if Self::overlay_is_blocking(&self.overlay.active) {
            self.zone(RectI::new(0, 0, self.win_w, self.win_h), HitCmd::DismissOverlay);
        }
        let vp = RectI::new(0, 0, self.win_w, self.win_h);
        match self.overlay.active.clone() {
            ActiveOverlay::ThemeDropdown { .. } => self.draw_theme_dropdown(theme_btn_rect),
            ActiveOverlay::PresetPopover { .. } => self.draw_preset_popover(preset_btn_rect),
            ActiveOverlay::CmdPalette => {
                let entries = self.cmd_palette_entries();
                self.draw_cmd_palette(&entries);
            }
            ActiveOverlay::QuotaConvPopover { .. } => {
                self.draw_conv_popover_overlay(vp, p);
            }
            ActiveOverlay::ModelPopover { .. } => {
                self.draw_model_popover_overlay(vp);
            }
            ActiveOverlay::ContextMenu { anchor, pet_id, group_idx } => {
                self.draw_catalog_context_menu(anchor, &pet_id, group_idx);
            }
            ActiveOverlay::CompanionPicker { slot, anchor } => {
                self.draw_companion_picker_overlay(slot, anchor);
            }
            ActiveOverlay::SquadPresets { anchor } => {
                self.draw_squad_presets_overlay(anchor);
            }
            ActiveOverlay::None => {}
        }

        // Layer 4: ToastHost bottom-right above footer (0px layout shift).
        self.draw_toast_host();
        if Self::is_layout_debug_enabled() {
            use super::layout::StudioShellRects;
            use super::widgets::debug_overlay::DebugBox;
            let r = StudioShellRects::compute(self.win_w, self.win_h, self.is_sidebar_collapsed(), self.dpi_scale);
            let boxes = [
                DebugBox { rect: r.sidebar, tag: "sidebar" },
                DebugBox { rect: r.topbar, tag: "topbar" },
                DebugBox { rect: r.workspace, tag: "workspace" },
                DebugBox { rect: r.footer, tag: "footer" },
            ];
            self.draw_layout_debug_overlay(&boxes);
        }
    }



    pub(super) fn render_preview_only(&mut self) -> RectI {
        let l = self.layouts().catalog;
        let box_r = self.draw_preview_box_only(l.inspector);
        self.surf.present_rgba_rect(&self.canvas, box_r);
        box_r
    }

    fn draw_header(&mut self, shell: &ShellLayout) -> (RectI, RectI) {
        let s = self.dpi_scale;
        let p = self.palette();
        let hdr_y = shell.header.y;
        let hdr_h = shell.header.h;
        let rad = s.dpf(RAD_CTRL);

        // Left: screen title only (avatar in sidebar toggles expand/collapse).
        let title = match self.tab {
            StudioTab::Catalog => self.tr("Kho Nhân Vật", "Character Catalog", "角色库"),
            StudioTab::Assistant => self.tr("Trợ Lý & Ghi Chú", "Assistant & Notes", "助手与笔记"),
            StudioTab::Mcp => self.tr("MCP & Công Cụ", "MCP & Tools", "MCP 与工具"),
            StudioTab::Workspaces => self.tr("Workspaces", "Workspaces", "工作区"),
            StudioTab::Companions => self.tr("Đội Hình", "Companions", "队形"),
            StudioTab::Quota => self.tr("Quota & Bảo Vệ", "Quota & Guard", "配额与保护"),
            StudioTab::System => self.tr("Hệ Thống & RAM", "System & RAM", "系统与内存"),
            StudioTab::Settings => self.tr("Cài Đặt", "Settings", "设置"),
        };
        // Left: screen title (sidebar expand/collapse is handled by clicking the pet avatar).
        let tx = shell.header.x + s.dp(16);
        let (tw, th) = self.measure(self.font_h1, title);
        self.draw_text(self.font_h1, title, tx, hdr_y + (hdr_h - th) / 2, p.ink_primary);
        let left_end = self.draw_admin_header_badge(tx + tw + s.dp(10), hdr_y, hdr_h, p);

        // Window controls (right edge)
        let (min_r, max_r, cls_r) = (shell.btn_min, shell.btn_max, shell.btn_close);
        let mh = min_r.contains(self.hover_pt.0, self.hover_pt.1);
        let xh = max_r.contains(self.hover_pt.0, self.hover_pt.1);
        let ch = cls_r.contains(self.hover_pt.0, self.hover_pt.1);
        let is_max = self.maximized;
        let ico_sz = s.dpf(13.0);
        self.with_pm(|pm| {
            if mh { fill_rr(pm, (min_r.x as f32, min_r.y as f32, min_r.w as f32, min_r.h as f32), rad, p.bg_surface0); }
            if xh { fill_rr(pm, (max_r.x as f32, max_r.y as f32, max_r.w as f32, max_r.h as f32), rad, p.bg_surface0); }
            if ch { fill_rr(pm, (cls_r.x as f32, cls_r.y as f32, cls_r.w as f32, cls_r.h as f32), rad, p.err_bg); }
            draw_icon(pm, IconKind::Minimize, min_r.x as f32 + min_r.w as f32 * 0.5, min_r.y as f32 + min_r.h as f32 * 0.5, ico_sz, p.ink_secondary);
            draw_icon(pm, IconKind::Maximize(is_max), max_r.x as f32 + max_r.w as f32 * 0.5, max_r.y as f32 + max_r.h as f32 * 0.5, ico_sz, p.ink_secondary);
            draw_icon(pm, IconKind::Close, cls_r.x as f32 + cls_r.w as f32 * 0.5, cls_r.y as f32 + cls_r.h as f32 * 0.5, ico_sz, if ch { p.err_fg } else { p.ink_secondary });
        });
        self.zone(min_r, HitCmd::Minimize);
        self.zone(max_r, HitCmd::ToggleMaximize);
        self.zone(cls_r, HitCmd::Close);

        // U1.4 Right cluster laid out right-to-left (truncate-safe at 860dp+):
        // [Cứu Pet] [StatusBadge MCP] [Preset ▾] [<Flavor> ▾] [min max close]
        let ctrl_h = s.dp(26);
        let ctrl_y = hdr_y + (hdr_h - ctrl_h) / 2;
        let gap = s.dp(6);
        let mut rx = min_r.x - s.dp(10);

        let flavor_lbl = format!("{} ▾", self.effective_theme().short_label());
        let (fw, _) = self.measure(self.font_small, &flavor_lbl);
        let theme_w = (fw + s.dp(18)).max(s.dp(72));
        let theme_btn = RectI::new(rx - theme_w, ctrl_y, theme_w, ctrl_h);
        if theme_btn.x >= left_end {
            let tone = if matches!(self.overlay.active, super::widgets::overlay_state::ActiveOverlay::ThemeDropdown { .. }) { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn(&theme_btn, &flavor_lbl, tone, None);
            self.zone(theme_btn, HitCmd::ToggleThemeDropdown);
            rx = theme_btn.x - gap;
        }

        // Preset 1 chạm trigger
        let preset_lbl = self.tr("Preset ▾", "Preset ▾", "预设 ▾");
        let (pw, _) = self.measure(self.font_small, preset_lbl);
        let preset_w = (pw + s.dp(18)).max(s.dp(68));
        let preset_btn = RectI::new(rx - preset_w, ctrl_y, preset_w, ctrl_h);
        if preset_btn.x >= left_end {
            let tone = if matches!(self.overlay.active, super::widgets::overlay_state::ActiveOverlay::PresetPopover { .. }) || Self::active_workspace_preset_idx(&self.settings).is_some() {
                BtnTone::SoftActive
            } else {
                BtnTone::Secondary
            };
            self.draw_pill_btn(&preset_btn, preset_lbl, tone, None);
            self.zone(preset_btn, HitCmd::Shell(ShellCmd::TogglePresetPopover));
            rx = preset_btn.x - gap;
        }

        // StatusBadge MCP tổng (zero-alloc AtomicBool check; clickable -> MCP tab)
        let mcp_on = self.mcp.is_running();
        let (mcp_tone, mcp_lbl) = if mcp_on {
            (BadgeTone::Ok, self.tr("MCP Bật", "MCP On", "MCP 开"))
        } else {
            (BadgeTone::Muted, self.tr("MCP Tắt", "MCP Off", "MCP 关"))
        };
        let (mtw, mth) = self.measure(self.font_badge, mcp_lbl);
        let badge_h = (mth + s.dp(6)).max(s.dp(20));
        let badge_w = s.dp(8) + s.dp(6) + s.dp(6) + mtw + s.dp(8);
        let mcp_r = RectI::new(rx - badge_w, hdr_y + (hdr_h - badge_h) / 2, badge_w, badge_h);
        if mcp_r.x >= left_end {
            self.draw_status_badge(mcp_r.x, mcp_r.y, mcp_tone, mcp_lbl);
            self.zone(mcp_r, HitCmd::Tab(StudioTab::Mcp));
            rx = mcp_r.x - gap;
        }

        // Cứu Pet (rescue off-screen/hidden/click-through pet in 1 click)
        let rescue_lbl = self.tr("Cứu Pet", "Rescue Pet", "召回宠物");
        let (rw_btn, _) = self.measure(self.font_small, rescue_lbl);
        let rescue_w = (rw_btn + s.dp(18)).max(s.dp(66));
        let rescue_r = RectI::new(rx - rescue_w, ctrl_y, rescue_w, ctrl_h);
        if rescue_r.x >= left_end {
            let tone = if !self.pet_visible || self.settings.ghost_mode {
                BtnTone::SoftActive
            } else {
                BtnTone::Secondary
            };
            self.draw_pill_btn(&rescue_r, rescue_lbl, tone, None);
            self.zone(rescue_r, HitCmd::Shell(ShellCmd::RescuePet));
            rx = rescue_r.x - s.dp(8);
        }

        // Center: RustCast-style Command Palette trigger
        let kbd_lbl = "Ctrl+K";
        let (kw, kh) = self.measure(self.font_mono, kbd_lbl);
        let avail_w = (rx - left_end - s.dp(8)).max(0);
        let trigger_w = s.dp(220).min(avail_w);
        if trigger_w >= kw + s.dp(24) {
            let trig_h = s.dp(28);
            let trig_r = RectI::new((left_end + (avail_w - trigger_w) / 2).max(left_end), hdr_y + (hdr_h - trig_h) / 2, trigger_w, trig_h);
            let thov = trig_r.contains(self.hover_pt.0, self.hover_pt.1) || matches!(self.overlay.active, super::widgets::overlay_state::ActiveOverlay::CmdPalette);
            self.with_pm(|pm| {
                fill_rr_border(pm, (trig_r.x as f32, trig_r.y as f32, trig_r.w as f32, trig_r.h as f32), rad, if thov { p.bg_surface0 } else { p.bg_base }, if thov { p.border_control } else { p.border_subtle });
            });
            let (kchip_w, kchip_h) = (kw + s.dp(10), kh + s.dp(4));
            let kchip_r = RectI::new(trig_r.x + trig_r.w - kchip_w - s.dp(5), trig_r.y + (trig_r.h - kchip_h) / 2, kchip_w, kchip_h);
            self.with_pm(|pm| {
                fill_rr_border(pm, (kchip_r.x as f32, kchip_r.y as f32, kchip_r.w as f32, kchip_r.h as f32), s.dpf(3.0), p.bg_mantle, p.border_subtle);
            });
            self.draw_text(self.font_mono, kbd_lbl, kchip_r.x + s.dp(5), kchip_r.y + s.dp(2), p.ink_secondary);

            let prompt_space = kchip_r.x - trig_r.x - s.dp(32);
            if prompt_space >= s.dp(44) {
                self.with_pm(|pm| {
                    draw_icon(pm, IconKind::Search, trig_r.x as f32 + s.dpf(14.0), trig_r.y as f32 + trig_r.h as f32 * 0.5, s.dpf(12.5), p.ink_muted);
                });
                let p_tr = self.truncate(self.font_small, self.tr("Tìm nhanh...", "Quick search...", "快速搜索..."), prompt_space);
                let (_, ph) = self.measure(self.font_small, &p_tr);
                self.draw_text_clipped(self.font_small, &p_tr, trig_r.x + s.dp(26), trig_r.y + (trig_r.h - ph) / 2, p.ink_muted, trig_r);
            }
            self.zone(trig_r, HitCmd::ToggleCmdPalette);
        }

        (theme_btn, preset_btn)
    }

    fn draw_statusbar(&mut self, shell: &ShellLayout) {
        let s = self.dpi_scale;
        let p = self.palette();
        let sb = shell.statusbar;
        self.with_pm(|pm| {
            fill_rr(pm, (sb.x as f32, sb.y as f32, sb.w as f32, sb.h as f32), 0.0, p.bg_crust);
            draw_divider_1px(pm, (sb.x as f32, sb.y as f32), ((sb.x + sb.w) as f32, sb.y as f32), p.border_subtle);
        });

        // U1.6 Right cluster: [DEMO] (if mock active) · [Mocha/Latte toggle] · [v0.8.17]
        let mut rx = sb.x + sb.w - s.dp(10);
        let (vw, vh) = self.measure(self.font_mono, STUDIO_DISPLAY_VERSION);
        let ver_x = rx - vw;
        self.draw_text_clipped(
            self.font_mono,
            STUDIO_DISPLAY_VERSION,
            ver_x,
            sb.y + (sb.h - vh) / 2,
            p.ink_muted,
            sb,
        );
        rx = ver_x - s.dp(10);

        let is_dark = self.effective_theme().is_dark();
        let theme_lbl = if is_dark { "Mocha" } else { "Latte" };
        let (tw, th) = self.measure(self.font_badge, theme_lbl);
        let toggle_w = tw + s.dp(14);
        let toggle_h = (sb.h - s.dp(6)).max(s.dp(18));
        let toggle_r = RectI::new(rx - toggle_w, sb.y + (sb.h - toggle_h) / 2, toggle_w, toggle_h);
        let thov = toggle_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.with_pm(|pm| {
            fill_rr_border(
                pm,
                (toggle_r.x as f32, toggle_r.y as f32, toggle_r.w as f32, toggle_r.h as f32),
                s.dpf(3.0),
                if thov { p.bg_surface0 } else { p.bg_base },
                p.border_subtle,
            );
        });
        self.draw_text_clipped(
            self.font_badge,
            theme_lbl,
            toggle_r.x + (toggle_r.w - tw) / 2,
            toggle_r.y + (toggle_r.h - th) / 2,
            if thov { p.accent } else { p.ink_secondary },
            toggle_r,
        );
        self.zone(toggle_r, HitCmd::Shell(ShellCmd::QuickToggleMochaLatte));
        rx = toggle_r.x - s.dp(8);


        // U1.6 Left: real ArkPet process RAM/CPU from cached background snapshot (font_mono, tabular numbers).
        let snap = &self.sys_tab.snapshot;
        let left_txt = format_footer_proc_metrics(&snap.top_procs, snap.ram.in_use_mb, snap.ram.total_mb);
        let left_max = (rx - sb.x - s.dp(20)).max(s.dp(60));
        let left_tr = self.truncate(self.font_mono, &left_txt, left_max);
        let (lw, lh) = self.measure(self.font_mono, &left_tr);
        let left_r = RectI::new(sb.x + s.dp(8), sb.y, (lw + s.dp(12)).min(left_max + s.dp(8)), sb.h);
        let lhov = left_r.contains(self.hover_pt.0, self.hover_pt.1);
        self.draw_text_clipped(
            self.font_mono,
            &left_tr,
            sb.x + s.dp(12),
            sb.y + (sb.h - lh) / 2,
            if lhov { p.accent } else { p.ink_secondary },
            left_r,
        );
        self.zone(left_r, HitCmd::JumpToSystemTab);
    }

    pub(in crate::ui::studio) fn cmd_palette_entries(&self) -> Vec<super::widgets::CmdPaletteEntry> {
        use crate::core::settings::{CatppuccinFlavor, UiAccent};
        use super::widgets::CmdPaletteEntry;
        let mut entries = Vec::with_capacity(24);
        for tab in self.visible_tabs() {
            let lbl = match tab {
                StudioTab::Catalog => self.tr("Chuyển tab: Kho Nhân Vật", "Go to: Character Catalog", "前往：角色库"),
                StudioTab::Companions => self.tr("Chuyển tab: Đội Hình", "Go to: Companions", "前往：队形"),
                StudioTab::Assistant => self.tr("Chuyển tab: Trợ Lý & Ghi Chú", "Go to: Assistant & Notes", "前往：助手与笔记"),
                StudioTab::System => self.tr("Chuyển tab: Hệ Thống & RAM", "Go to: System & RAM", "前往：系统与内存"),
                StudioTab::Mcp => self.tr("Chuyển tab: MCP & Công Cụ", "Go to: MCP & Tools", "前往：MCP 与工具"),
                StudioTab::Workspaces => self.tr("Chuyển tab: Workspaces", "Go to: Workspaces", "前往：工作区"),
                StudioTab::Quota => self.tr("Chuyển tab: Quota & Bảo Vệ", "Go to: Quota & Guard", "前往：配额与保护"),
                StudioTab::Settings => self.tr("Chuyển tab: Cài Đặt", "Go to: Settings", "前往：设置"),
            };
            entries.push(CmdPaletteEntry { label: lbl.to_string(), action: HitCmd::Tab(tab) });
        }
        let ghost_lbl = if self.settings.ghost_mode {
            self.tr("Tắt Ghost Mode (Xuyên chuột)", "Disable Ghost Mode (Click-through)", "关闭 Ghost 模式")
        } else {
            self.tr("Bật Ghost Mode (Xuyên chuột)", "Enable Ghost Mode (Click-through)", "开启 Ghost 模式")
        };
        entries.push(CmdPaletteEntry { label: ghost_lbl.to_string(), action: HitCmd::ToggleSetting("ghostMode") });
        entries.push(CmdPaletteEntry {
            label: self.tr("Chế độ: Focus (Gaming)", "Preset: Focus (Gaming)", "预设：Focus (专注)").to_string(),
            action: HitCmd::ApplySettingsPreset(SettingsPreset::FocusGaming),
        });
        entries.push(CmdPaletteEntry {
            label: self.tr("Chế độ: Lively (Squad)", "Preset: Lively (Squad)", "预设：Lively (活跃)").to_string(),
            action: HitCmd::ApplySettingsPreset(SettingsPreset::LivelySquad),
        });
        entries.push(CmdPaletteEntry {
            label: self.tr("Chế độ: Eco (Laptop)", "Preset: Eco (Laptop)", "预设：Eco (省电)").to_string(),
            action: HitCmd::ApplySettingsPreset(SettingsPreset::EcoLaptop),
        });
        for (code, lbl) in [
            ("vi", "Ngôn ngữ: Tiếng Việt"),
            ("en", "Language: English"),
            ("zh", "语言: 中文"),
        ] {
            entries.push(CmdPaletteEntry { label: lbl.to_string(), action: HitCmd::Lang(code.to_string()) });
        }
        for flavor in CatppuccinFlavor::ALL {
            entries.push(CmdPaletteEntry {
                label: format!("{} {}", self.tr("Chủ đề:", "Theme:", "主题："), flavor.label()),
                action: HitCmd::SetThemeFlavor(flavor),
            });
        }
        for accent in UiAccent::ALL {
            entries.push(CmdPaletteEntry {
                label: format!("{} {}", self.tr("Màu nhấn:", "Accent:", "强调色："), accent.label()),
                action: HitCmd::SetThemeAccent(accent),
            });
        }
        entries.push(CmdPaletteEntry {
            label: self.tr("Dọn RAM / Mở Hệ Thống & RAM", "Flush RAM / Open System & RAM", "清理内存 / 系统与内存").to_string(),
            action: HitCmd::JumpToSystemTab,
        });
        let dev_lbl = if self.settings.is_dev_mode() {
            self.tr("Tắt chế độ DEV (AI & DEV)", "Disable DEV Mode (AI & DEV)", "关闭 DEV 模式")
        } else {
            self.tr("Bật chế độ DEV (AI & DEV)", "Enable DEV Mode (AI & DEV)", "开启 DEV 模式")
        };
        entries.push(CmdPaletteEntry { label: dev_lbl.to_string(), action: HitCmd::ToggleDevMode });
        // U3.7: MCP lifecycle & destructive commands (Logout / Remove require confirmation)
        let mcp_pwr = if self.mcp.is_running() {
            self.tr("MCP: Stop (Tắt máy chủ)", "MCP: Stop Server", "MCP：停止服务器")
        } else {
            self.tr("MCP: Start (Bật máy chủ)", "MCP: Start Server", "MCP：启动服务器")
        };
        entries.push(CmdPaletteEntry { label: mcp_pwr.to_string(), action: HitCmd::ToggleMcp });
        entries.push(CmdPaletteEntry {
            label: self.tr("MCP: Restart / Reconnect", "MCP: Restart / Reconnect", "MCP：重启 / 重连").to_string(),
            action: HitCmd::ReconnectAndRecoverMcp,
        });
        entries.push(CmdPaletteEntry {
            label: self.tr("MCP: Logout OAuth (Xác nhận)", "MCP: Logout OAuth (Confirm)", "MCP：注销 OAuth（需确认）").to_string(),
            action: HitCmd::McpSetup(super::tab_mcp::McpSetupCmd::RequestDestructiveConfirm(1)),
        });
        entries.push(CmdPaletteEntry {
            label: self.tr("MCP: Gỡ server cục bộ (Xác nhận)", "MCP: Remove Local Server (Confirm)", "MCP：移除本地服务器（需确认）").to_string(),
            action: HitCmd::McpSetup(super::tab_mcp::McpSetupCmd::RequestDestructiveConfirm(2)),
        });
        Self::filter_cmd_entries(entries, &self.overlay.cmd_palette_query)
    }

    #[cfg(feature = "perf_probe")]
    pub fn perf_probe_prepare(
        &mut self,
        w: i32,
        h: i32,
        tab_name: &str,
        settings: &crate::core::settings::PetSettings,
        metrics: &crate::core::settings::SnapshotMetrics,
    ) {
        self.win_w = w;
        self.win_h = h;
        self.settings = settings.clone();
        self.metrics = metrics.clone();
        self.metrics_rev = self.metrics_rev.wrapping_add(1);
        self.rebuild_filtered_groups();
        self.set_tab_by_name(tab_name);
        if self.tab == StudioTab::System {
            self.sys_tab.refresh_sync_for_dump();
        }
        self.ensure_exact_surface_buffers();
        assert_eq!(self.surf.w, w, "P0-3: surface width must match viewport");
        assert!(self.surf.is_valid(), "P0-3: DibSurface must be valid before measuring");
    }

    #[cfg(feature = "perf_probe")]
    pub fn perf_probe_render_frame(&mut self) -> (f64, f64, f64, f64) {
        let t_all = Instant::now();
        let t_lay = Instant::now();
        let _ = self.layouts();
        let lay_ms = t_lay.elapsed().as_secs_f64() * 1000.0;
        let t_draw = Instant::now();
        self.render_canvas_no_present();
        let draw_ms = t_draw.elapsed().as_secs_f64() * 1000.0;
        let t_swz = Instant::now();
        self.surf.present_rgba(&self.canvas);
        let swz_ms = t_swz.elapsed().as_secs_f64() * 1000.0;
        let tot_ms = t_all.elapsed().as_secs_f64() * 1000.0;
        (lay_ms, draw_ms, swz_ms, tot_ms)
    }

    #[cfg(feature = "perf_probe")]
    pub fn perf_probe_hover_step(&mut self, mx: i32, my: i32) {
        self.hover_pt = (mx, my);
        let sig = self.hover_sig(mx, my);
        if sig != self.last_hover_sig {
            self.last_hover_sig = sig;
            self.render_canvas();
        }
    }

    #[cfg(feature = "perf_probe")]
    pub fn perf_probe_scroll_step(&mut self, scroll: i32) {
        self.grid_scroll = scroll.clamp(0, self.grid_max_scroll.max(1));
        self.render_canvas();
    }
}

#[cfg(test)]
mod tests {
    use super::format_footer_proc_metrics;
    use crate::platform::sys::cleanup::TopProcessGroup;

    #[test]
    fn test_u1_footer_proc_metrics_prefers_arkpet_and_falls_back() {
        let procs = vec![TopProcessGroup {
            exe_name: "rust-pet.exe".to_string(),
            count: 1,
            working_set_mb: 74,
            private_mb: 58,
            pids: vec![1234],
            user_killable: false,
            root_pid: Some(1234),
            child_count: 0,
            tree_label: "rust-pet.exe".to_string(),
        }];
        assert_eq!(format_footer_proc_metrics(&procs, 8192, 16384), "ArkPet 74 MB · CPU —");
        assert_eq!(format_footer_proc_metrics(&[], 8192, 16384), "RAM 8.0/16G · CPU —");
        assert_eq!(format_footer_proc_metrics(&[], 0, 0), "ArkPet — MB · CPU —");
    }
}

