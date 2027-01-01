//! Wave U3.2, U3.7, U3.8: Raycast Master Column, Destructive Confirm Bar & 3-Path Onboarding Wizard.

use serde_json::Value;

use crate::platform::gfx::{draw_divider_1px, fill_rr_border, RectI};
use crate::ui::icons::IconKind;
use crate::ui::theme::{ThemePalette, RAD_CARD, RAD_CTRL};

use super::super::widgets::{BadgeTone, BtnTone};
use super::super::{HitCmd, StudioWindow};
use super::McpSetupCmd;

impl StudioWindow {
    /// U3.2: Left Master Column (240–280dp) — filter strip + server list (max 3 info/row + single '...' button).
    pub(super) fn draw_mcp_master_col(&mut self, card: RectI, mcp_st: &Value, p: ThemePalette) {
        let sc = self.dpi_scale;
        let pad = sc.dp(10);
        let mut y = card.y + pad;

        let hdr = self.tr("MCP SERVERS", "MCP SERVERS", "MCP 服务器");
        let (_, hh) = self.measure(self.font_badge, hdr);
        self.draw_text_clipped(self.font_badge, hdr, card.x + pad, y, p.ink_muted, card);

        let add_lbl = self.tr("+ Cài nhanh", "+ Setup", "+ 安装");
        let add_w = (self.measure(self.font_badge, add_lbl).0 + sc.dp(14)).clamp(sc.dp(62), sc.dp(92));
        let add_r = RectI::new(card.x + card.w - pad - add_w, y - sc.dp(2), add_w, sc.dp(22));
        let guide_tone = if self.mcp_sessions_ui.detail_subtab == 0 { BtnTone::SoftActive } else { BtnTone::Secondary };
        self.draw_pill_btn_clipped(&add_r, add_lbl, guide_tone, None, Some(card));
        self.zone(add_r, HitCmd::ToggleMcpGuide);
        y += hh + sc.dp(10);

        // Quick filter bar (triggers Ctrl+K action panel for instant filtering)
        let filt_r = RectI::new(card.x + pad, y, card.w - pad * 2, sc.dp(28));
        self.with_pm(|pm| {
            fill_rr_border(pm, (filt_r.x as f32, filt_r.y as f32, filt_r.w as f32, filt_r.h as f32), sc.dpf(RAD_CTRL), p.bg_base, p.border_subtle);
        });
        let filt_ph = self.tr("Lọc server / lệnh… (Ctrl+K)", "Filter servers / actions…", "筛选服务器 / 命令…");
        let filt_tr = self.truncate(self.font_small, filt_ph, filt_r.w - sc.dp(16));
        self.draw_text_clipped(self.font_small, &filt_tr, filt_r.x + sc.dp(8), filt_r.y + sc.dp(6), p.ink_muted, filt_r);
        self.zone(filt_r, HitCmd::ToggleCmdPalette);
        y += filt_r.h + sc.dp(10);

        let running = self.mcp.is_running();
        let tun = mcp_st.get("tunnel");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let probe_ms = mcp_st.get("lastPublicProbeMs").and_then(|v| v.as_u64()).unwrap_or(0);
        let lat_txt = if probe_ms > 0 { format!("2 tools · {probe_ms}ms") } else { "2 tools · local".to_string() };

        // Primary server row: StatusBadge + Name (min-w-0) + tool count/latency + single '...' button
        let row_h = sc.dp(58);
        let row_r = RectI::new(card.x + pad, y, card.w - pad * 2, row_h);
        self.with_pm(|pm| {
            fill_rr_border(pm, (row_r.x as f32, row_r.y as f32, row_r.w as f32, row_r.h as f32), sc.dpf(RAD_CARD), p.bg_surface0, p.border_subtle);
        });
        let more_w = sc.dp(24);
        let more_r = RectI::new(row_r.x + row_r.w - sc.dp(6) - more_w, row_r.y + sc.dp(8), more_w, sc.dp(22));
        self.draw_pill_btn_clipped(&more_r, "…", BtnTone::Secondary, None, Some(row_r));
        self.zone(more_r, HitCmd::ToggleCmdPalette);

        let (tone, st_lbl) = if !running {
            (BadgeTone::Muted, self.tr("Tắt", "Off", "关"))
        } else if t_state == "error" {
            (BadgeTone::Danger, self.tr("Lỗi", "Err", "错"))
        } else if t_state == "reconnecting" || t_state == "starting" {
            (BadgeTone::Warn, self.tr("Nối…", "Sync", "连…"))
        } else {
            (BadgeTone::Ok, self.tr("Bật", "Live", "在线"))
        };
        let bw = self.draw_status_badge(row_r.x + sc.dp(8), row_r.y + sc.dp(8), tone, st_lbl);
        let name_x = row_r.x + sc.dp(14) + bw;
        let name_max = (more_r.x - name_x - sc.dp(6)).max(sc.dp(40));
        let name_tr = self.truncate(self.font_body, "Antigravity Pet MCP", name_max);
        self.draw_text_clipped(self.font_body, &name_tr, name_x, row_r.y + sc.dp(10), p.ink_primary, row_r);
        self.draw_text_clipped(self.font_mono, &lat_txt, row_r.x + sc.dp(8), row_r.y + sc.dp(36), p.ink_muted, row_r);
        self.zone(RectI::new(row_r.x, row_r.y, (more_r.x - row_r.x - sc.dp(4)).max(sc.dp(40)), row_r.h), HitCmd::McpSetup(McpSetupCmd::SetDetailSubtab(0)));
        y += row_h + sc.dp(10);

        // Quick power toggle & S2 guide shortcut at bottom of master column
        let div_y = y as f32;
        self.with_pm(|pm| {
            draw_divider_1px(pm, ((card.x + pad) as f32, div_y), ((card.x + card.w - pad) as f32, div_y), p.border_subtle);
        });
        y += sc.dp(10);
        let pwr_lbl = if running {
            self.tr("Tắt MCP Server", "Stop MCP Server", "停止 MCP")
        } else {
            self.tr("Bật MCP Server", "Start MCP Server", "开启 MCP")
        };
        let pwr_r = RectI::new(card.x + pad, y, card.w - pad * 2, sc.dp(28));
        self.draw_pill_btn_clipped(&pwr_r, pwr_lbl, BtnTone::Secondary, None, Some(card));
        self.zone(pwr_r, HitCmd::ToggleMcp);
    }

    /// U3.7: Mandatory confirmation bar for destructive MCP commands (Logout / Gỡ server).
    pub(super) fn draw_mcp_destructive_confirm_bar(&mut self, area: RectI, p: ThemePalette) -> i32 {
        let Some(kind) = self.mcp_sessions_ui.pending_destructive else {
            return 0;
        };
        let sc = self.dpi_scale;
        let bh = sc.dp(36);
        let bar = RectI::new(area.x, area.y, area.w, bh);
        self.with_pm(|pm| {
            fill_rr_border(pm, (bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32), sc.dpf(RAD_CTRL), p.err_bg, p.border_subtle);
        });
        let msg = if kind == 1 {
            self.tr("Xác nhận đăng xuất toàn bộ phiên OAuth MCP?", "Confirm revoking all MCP OAuth sessions?", "确认注销所有 MCP OAuth 会话？")
        } else {
            self.tr("Xác nhận gỡ / tắt máy chủ MCP cục bộ?", "Confirm stopping & resetting local MCP server?", "确认停止并移除本地 MCP 服务器？")
        };
        let cancel_w = sc.dp(62);
        let ok_w = sc.dp(82);
        let cancel_r = RectI::new(bar.x + bar.w - sc.dp(8) - cancel_w, bar.y + sc.dp(6), cancel_w, sc.dp(24));
        let ok_r = RectI::new(cancel_r.x - sc.dp(6) - ok_w, bar.y + sc.dp(6), ok_w, sc.dp(24));
        let msg_tr = self.truncate(self.font_small, msg, (ok_r.x - bar.x - sc.dp(16)).max(sc.dp(60)));
        self.draw_text_clipped(self.font_small, &msg_tr, bar.x + sc.dp(10), bar.y + sc.dp(10), p.err_fg, bar);
        self.draw_pill_btn_clipped(&ok_r, self.tr("Xác nhận", "Confirm", "确认"), BtnTone::StopAction, None, Some(bar));
        self.draw_pill_btn_clipped(&cancel_r, self.tr("Hủy", "Cancel", "取消"), BtnTone::Secondary, None, Some(bar));
        self.zone(ok_r, HitCmd::McpSetup(McpSetupCmd::ConfirmDestructive));
        self.zone(cancel_r, HitCmd::McpSetup(McpSetupCmd::CancelDestructive));
        bh + sc.dp(8)
    }

    /// U3.8: Empty State + 3-path Onboarding Wizard (Form nhanh · Dán JSON · Chọn Preset M-UI-05) + Loading/Error.
    pub(super) fn draw_mcp_empty_wizard(&mut self, area: RectI, mcp_st: &Value, p: ThemePalette) {
        let sc = self.dpi_scale;
        let pad = sc.dp(12);
        let mut y = area.y + sc.dp(4);

        let tun = mcp_st.get("tunnel");
        let t_state = tun.and_then(|t| t.get("state")).and_then(|v| v.as_str()).unwrap_or("stopped");
        let t_err = tun.and_then(|t| t.get("error")).and_then(|v| v.as_str()).unwrap_or("");

        // Loading / Error banner strip
        if t_state == "starting" || t_state == "reconnecting" {
            self.draw_status_badge(area.x, y, BadgeTone::Warn, self.tr("Đang kết nối…", "Connecting…", "正在连接…"));
            y += sc.dp(28);
        } else if !t_err.is_empty() || t_state == "error" {
            let err_r = RectI::new(area.x, y, area.w, sc.dp(34));
            self.with_pm(|pm| {
                fill_rr_border(pm, (err_r.x as f32, err_r.y as f32, err_r.w as f32, err_r.h as f32), sc.dpf(RAD_CTRL), p.err_bg, p.border_subtle);
            });
            let log_w = sc.dp(74);
            let retry_w = sc.dp(72);
            let log_r = RectI::new(err_r.x + err_r.w - sc.dp(8) - log_w, err_r.y + sc.dp(5), log_w, sc.dp(24));
            let retry_r = RectI::new(log_r.x - sc.dp(6) - retry_w, err_r.y + sc.dp(5), retry_w, sc.dp(24));
            let e_tr = self.truncate(self.font_small, if t_err.is_empty() { "Tunnel error" } else { t_err }, (retry_r.x - err_r.x - sc.dp(14)).max(sc.dp(50)));
            self.draw_text_clipped(self.font_small, &e_tr, err_r.x + sc.dp(10), err_r.y + sc.dp(9), p.err_fg, err_r);
            self.draw_pill_btn_clipped(&retry_r, self.tr("Thử lại", "Retry", "重试"), BtnTone::Secondary, None, Some(err_r));
            self.draw_pill_btn_clipped(&log_r, self.tr("Xem Log", "View Log", "查看日志"), BtnTone::Secondary, None, Some(err_r));
            self.zone(retry_r, HitCmd::ReconnectAndRecoverMcp);
            self.zone(log_r, HitCmd::McpSetup(McpSetupCmd::SetDetailSubtab(2)));
            y += err_r.h + sc.dp(8);
        }

        // 3-path Wizard Header
        let title = self.tr("Thêm & kết nối MCP (3 cách nhanh)", "Add & Connect MCP (3 Quick Paths)", "添加与连接 MCP（3种快捷方式）");
        self.draw_text_clipped(self.font_h2, title, area.x, y, p.ink_primary, area);
        y += sc.dp(22);

        let gap = sc.dp(8);
        let tab_w = (area.w - gap * 2) / 3;
        let path_idx = self.mcp_sessions_ui.wizard_path;
        let paths = [
            (0u8, self.tr("1. Form nhanh", "1. Quick Form", "1. 快速表单")),
            (1u8, self.tr("2. Dán JSON", "2. Paste JSON", "2. 粘贴 JSON")),
            (2u8, self.tr("3. Chọn Preset", "3. Pick Preset", "3. 选择预设")),
        ];
        for (i, (pid, lbl)) in paths.iter().enumerate() {
            let r = RectI::new(area.x + i as i32 * (tab_w + gap), y, tab_w, sc.dp(26));
            let tone = if path_idx == *pid { BtnTone::SoftActive } else { BtnTone::Secondary };
            self.draw_pill_btn_clipped(&r, lbl, tone, None, Some(area));
            self.zone(r, HitCmd::McpSetup(McpSetupCmd::SelectWizardPath(*pid)));
        }
        y += sc.dp(34);

        let body_r = RectI::new(area.x, y, area.w, (area.y + area.h - y).max(sc.dp(96)));
        self.with_pm(|pm| {
            fill_rr_border(pm, (body_r.x as f32, body_r.y as f32, body_r.w as f32, body_r.h as f32), sc.dpf(RAD_CARD), p.bg_base, p.border_subtle);
        });
        let bx = body_r.x + pad;
        let mut by = body_r.y + pad;

        match path_idx {
            0 => {
                let d = self.tr("Bật máy chủ MCP cục bộ hoặc cài 1-click vào IDE đã phát hiện.", "Start local MCP server or 1-click install into detected IDEs.", "启动本地 MCP 或一键安装到已检测 IDE。");
                self.draw_text_clipped(self.font_small, d, bx, by, p.ink_secondary, body_r);
                by += sc.dp(24);
                let b1 = RectI::new(bx, by, sc.dp(132), sc.dp(26));
                let b2 = RectI::new(b1.x + b1.w + sc.dp(8), by, sc.dp(146), sc.dp(26));
                self.draw_pill_btn_clipped(&b1, self.tr("Bật MCP Server", "Start MCP Server", "开启 MCP"), BtnTone::Secondary, None, Some(body_r));
                self.draw_pill_btn_clipped(&b2, self.tr("Mở hướng dẫn 2 luồng", "Open 2-Track Guide", "打开双轨指南"), BtnTone::Secondary, None, Some(body_r));
                self.zone(b1, HitCmd::ToggleMcp);
                self.zone(b2, HitCmd::ToggleMcpGuide);
            }
            1 => {
                let d = self.tr("Copy cấu hình JSON chuẩn hoặc dán URL ArkPet Relay từ clipboard.", "Copy standard JSON config or paste ArkPet Relay URL from clipboard.", "复制标准 JSON 配置或粘贴 ArkPet Relay 地址。");
                self.draw_text_clipped(self.font_small, d, bx, by, p.ink_secondary, body_r);
                by += sc.dp(24);
                let b1 = RectI::new(bx, by, sc.dp(132), sc.dp(26));
                let b2 = RectI::new(b1.x + b1.w + sc.dp(8), by, sc.dp(132), sc.dp(26));
                self.draw_pill_btn_clipped(&b1, self.tr("Copy Config JSON", "Copy Config JSON", "复制 JSON"), BtnTone::Secondary, Some(IconKind::Copy), Some(body_r));
                self.draw_pill_btn_clipped(&b2, self.tr("Dán Relay URL", "Paste Relay URL", "粘贴 Relay"), BtnTone::Secondary, None, Some(body_r));
                self.zone(b1, HitCmd::CopyMcpConfig);
                self.zone(b2, HitCmd::PasteRelayUrl);
            }
            _ => {
                let hdr_p = self.tr("Chọn nhanh chính sách công cụ:", "Pick a quick tool policy preset:", "快速选择工具策略预设：");
                self.draw_text_clipped(self.font_small, hdr_p, bx, by + sc.dp(2), p.ink_secondary, body_r);
                by += sc.dp(26);
                let active_ws = self.assistant.active_workspace();
                let sel: Option<u8> = active_ws.as_ref().and_then(|ws| {
                    match (ws.allow_workspace_write, ws.allow_workspace_shell, self.settings.desktop_control_enabled) {
                        (false, false, false) => Some(0),
                        (true, false, false) => Some(1),
                        (true, true, true) => Some(2),
                        _ => None,
                    }
                });
                let presets = [
                    (
                        self.tr("Read-only", "Read-only", "只读模式"),
                        self.tr("Chỉ đọc Workspace, tắt ghi/shell/desktop", "Read workspace only, no write/shell/desktop", "仅读取工作区，关闭写入/命令/桌面控制"),
                    ),
                    (
                        self.tr("Workspace Safe", "Workspace Safe", "工作区安全"),
                        self.tr("Cho phép đọc & ghi Workspace, tắt shell/desktop", "Allow workspace read/write, shell/desktop off", "允许读写工作区，关闭命令与桌面控制"),
                    ),
                    (
                        self.tr("Full Dev", "Full Dev", "完整开发"),
                        self.tr("Bật ghi Workspace, chạy shell và Desktop Control", "Enable workspace write, shell & desktop control", "启用写入、命令执行与桌面控制"),
                    ),
                ];
                for (i, (pname, pdesc)) in presets.iter().enumerate() {
                    if by + sc.dp(28) > body_r.y + body_r.h - sc.dp(4) {
                        break;
                    }
                    let pr = RectI::new(bx, by, body_r.w - pad * 2, sc.dp(26));
                    let active = sel == Some(i as u8);
                    self.with_pm(|pm| {
                        fill_rr_border(pm, (pr.x as f32, pr.y as f32, pr.w as f32, pr.h as f32), sc.dpf(RAD_CTRL), if active { p.bg_surface0 } else { p.bg_mantle }, p.border_subtle);
                    });
                    let txt = self.truncate(self.font_small, &format!("{pname} — {pdesc}"), pr.w - sc.dp(16));
                    self.draw_text_clipped(self.font_small, &txt, pr.x + sc.dp(8), pr.y + sc.dp(5), if active { p.accent } else { p.ink_primary }, pr);
                    self.zone(pr, HitCmd::McpSetup(McpSetupCmd::ApplyPolicyPreset(i as u8)));
                    by += sc.dp(30);
                }
            }
        }
    }
}
