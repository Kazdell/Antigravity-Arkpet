use super::*;

impl StudioWindow {
    pub(in crate::ui::studio) fn effective_mcp_url(st: &Value) -> (String, bool) {
        let public_mcp = st
            .get("tunnel")
            .and_then(|t| t.get("mcpUrl"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !public_mcp.is_empty() {
            return (public_mcp.to_string(), true);
        }
        let port = st.get("port").and_then(|v| v.as_u64()).unwrap_or(37918);
        (format!("http://127.0.0.1:{port}/mcp"), false)
    }

    pub(in crate::ui::studio) fn handle_copy_mcp_token(&mut self) {
        let tok = self
            .mcp
            .status_json()
            .get("token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if !tok.is_empty() && write_clipboard_text(&tok) {
            self.set_banner(
                self.tr("Đã copy Bearer Token (dùng cho Header hoặc OAuth Passcode)!", "Copied Bearer Token (Header or OAuth Passcode)!", "已复制 Bearer Token（可用于请求头或 OAuth 口令）！"),
                true,
            );
        }
    }

    pub(in crate::ui::studio) fn handle_copy_mcp_url(&mut self) {
        let st = self.mcp.status_json();
        let (url, is_public) = Self::effective_mcp_url(&st);
        if write_clipboard_text(&url) {
            let lbl = if is_public {
                self.tr("Đã copy Public HTTPS MCP URL!", "Copied Public HTTPS MCP URL!", "已复制公网 HTTPS MCP URL！")
            } else {
                self.tr("Đã copy Local MCP URL (http://127.0.0.1)!", "Copied Local MCP URL (http://127.0.0.1)!", "已复制本地 MCP URL (http://127.0.0.1)！")
            };
            self.set_banner(lbl, true);
        }
    }

    pub(in crate::ui::studio) fn handle_copy_mcp_config(&mut self) {
        let st = self.mcp.status_json();
        let (url, is_public) = Self::effective_mcp_url(&st);
        let tok = st.get("token").and_then(|v| v.as_str()).unwrap_or("");
        let cfg = serde_json::json!({
            "mcpServers": {
                "desktop-pet": {
                    "url": url,
                    "headers": {
                        "Authorization": format!("Bearer {tok}")
                    }
                }
            }
        });
        let text = serde_json::to_string_pretty(&cfg).unwrap_or_default();
        if !text.is_empty() && write_clipboard_text(&text) {
            let scope = if is_public { "Public HTTPS" } else { "Local" };
            let msg = match self.lang_code() {
                "en" => format!("Copied MCP Config JSON ({scope})!"),
                "zh" => format!("已复制 MCP 配置 JSON（{scope}）！"),
                _ => format!("Đã copy MCP Config JSON ({scope})!"),
            };
            self.set_banner(msg, true);
        }
    }

    pub(in crate::ui::studio) fn handle_rotate_mcp_token(&mut self) {
        let new_tok = self.mcp.rotate_token();
        if !new_tok.is_empty() {
            let _ = write_clipboard_text(&new_tok);
            self.set_banner(
                self.tr("Đã tạo Bearer Token mới & copy vào Clipboard!", "Generated new Bearer Token & copied to Clipboard!", "已生成新 Bearer Token 并复制到剪贴板！"),
                true,
            );
        } else {
            self.set_banner(
                self.tr("Không thể xoay Bearer Token.", "Failed to rotate Bearer Token.", "无法轮换 Bearer Token。"),
                false,
            );
        }
    }

    pub(in crate::ui::studio) fn handle_revoke_mcp_oauth(&mut self) {
        let n = self.mcp.revoke_oauth();
        let msg = match self.lang_code() {
            "en" => format!("Revoked {n} authorized OAuth sessions."),
            "zh" => format!("已撤销 {n} 个已授权的 OAuth 会话。"),
            _ => format!("Đã thu hồi {n} phiên OAuth đã cấp quyền."),
        };
        self.set_banner(msg, true);
    }

    pub(in crate::ui::studio) fn handle_select_tunnel_provider(&mut self, prov: &'static str) {
        self.mcp.set_tunnel_provider(prov);
        let lbl = match prov {
            "relay" => self.tr(
                "Đã chọn ArkPet Relay — URL cố định, không cần cài thêm phần mềm.",
                "Selected ArkPet Relay — fixed URL, zero external tools required.",
                "已选择 ArkPet Relay — 固定域名，无需安装外部工具。",
            ),
            "cloudflared" => self.tr(
                "Đã chọn Cloudflare Quick Tunnel (không cần tài khoản).",
                "Selected Cloudflare Quick Tunnel (no account required).",
                "已选择 Cloudflare Quick Tunnel（无需账号）。",
            ),
            _ => self.tr(
                "Đã chọn Tailscale Funnel (URL cố định).",
                "Selected Tailscale Funnel (fixed URL).",
                "已选择 Tailscale Funnel（固定域名）。",
            ),
        };
        self.set_banner(lbl, true);
    }

    pub(in crate::ui::studio) fn handle_paste_relay_url(&mut self) {
        let Some(txt) = crate::platform::sys::read_clipboard_text() else {
            self.set_banner(
                self.tr("Clipboard trống.", "Clipboard is empty.", "剪贴板为空。"),
                false,
            );
            return;
        };
        match self.assistant.set_relay_url(&txt) {
            Ok(url) => {
                let msg = if url.is_empty() {
                    self.tr("Đã đặt lại ArkPet Relay URL mặc định.", "Reset ArkPet Relay URL to default.", "已重置 ArkPet Relay URL 为默认值。").to_string()
                } else {
                    format!("ArkPet Relay URL: {url}")
                };
                self.set_banner(msg, true);
            }
            Err(e) => self.set_banner(e, false),
        }
    }

    pub(in crate::ui::studio) fn handle_reset_relay_url(&mut self) {
        let _ = self.assistant.set_relay_url("");
        self.set_banner(
            self.tr("Đã đặt lại ArkPet Relay URL về mặc định.", "Reset ArkPet Relay URL to default.", "已将 ArkPet Relay URL 重置为默认值。"),
            true,
        );
    }

    pub(in crate::ui::studio) fn handle_mcp_setup_cmd(&mut self, cmd: crate::ui::studio::tab_mcp::McpSetupCmd) {
        use crate::ui::studio::tab_mcp::{self, McpSetupCmd};
        use crate::core::assistant::mcp_setup::{install_ide_config, IdeSetupPayload, SetupMode};
        match cmd {
            McpSetupCmd::SetGuideTrack(t) => {
                self.layout_cache.set_mcp_guide_track(t);
                self.invalidate();
            }
            McpSetupCmd::InstallIde(target) => {
                let st = self.mcp.status_json();
                let (mcp_url, _) = Self::effective_mcp_url(&st);
                let app_root = if self.rig_data.file_name().and_then(|s| s.to_str()) == Some("rig-data") {
                    self.rig_data.parent().unwrap_or(&self.rig_data).to_path_buf()
                } else {
                    self.rig_data.clone()
                };
                let payload = IdeSetupPayload { app_root, mcp_url };
                match install_ide_config(target, SetupMode::Stdio, &payload) {
                    Ok(res) => {
                        self.mcp_sessions_ui.cached_ides = None;
                        let name = target.display_name();
                        let msg = match self.lang_code() {
                            "en" => format!("Installed MCP config for {name} ({})", res.path),
                            "zh" => format!("已为 {name} 安装 MCP 配置 ({})", res.path),
                            _ => format!("Đã cài cấu hình MCP cho {name} ({})", res.path),
                        };
                        self.set_banner(msg, true);
                    }
                    Err(e) => self.set_banner(e, false),
                }
            }
            McpSetupCmd::CopyAiSetupPrompt => {
                let exe = std::env::current_exe()
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "rust-pet.exe".to_string());
                let prompt = tab_mcp::build_ai_setup_prompt(&exe);
                if write_clipboard_text(&prompt) {
                    self.set_banner(
                        self.tr("Đã copy Prompt cài đặt tự động cho AI Agent!", "Copied AI Agent Auto-Setup Prompt!", "已复制 AI Agent 自动配置提示词！"),
                        true,
                    );
                }
            }
            McpSetupCmd::CopyPostConnectPrompt => {
                let prompt = tab_mcp::build_post_connect_prompt();
                if write_clipboard_text(&prompt) {
                    self.set_banner(
                        self.tr("Đã copy Prompt kiểm tra kết nối Web AI!", "Copied Web AI Post-Connect Prompt!", "已复制 Web AI 连接验证提示词！"),
                        true,
                    );
                }
            }
            McpSetupCmd::SetDetailSubtab(t) => {
                self.mcp_sessions_ui.detail_subtab = t.min(3);
                if t == 3 { self.refresh_mcp_sessions_cache(true); }
                self.invalidate();
            }
            McpSetupCmd::SetLogsSourceTab(t) => {
                self.mcp_sessions_ui.logs_source_tab = t.min(1);
                self.mcp_log_scroll = 0;
                if t == 1 {
                    self.mcp_sessions_ui.last_seen_diag_len = crate::core::diagnostic_logs().len();
                }
                self.invalidate();
            }
            McpSetupCmd::SetToolVerdictFilter(f) => {
                self.mcp_sessions_ui.tool_verdict_filter = f.min(4);
                self.mcp_log_scroll = 0;
                self.invalidate();
            }
            McpSetupCmd::SelectDiagIdx(idx) => {
                self.mcp_sessions_ui.selected_diag_idx = Some(idx);
                self.invalidate();
            }
            McpSetupCmd::StepDiag(delta) => {
                let all = crate::core::diagnostic_logs();
                let skip = self.mcp_sessions_ui.logs_cleared_before_len.min(all.len());
                let vis_len = all.len().saturating_sub(skip);
                self.mcp_sessions_ui.selected_diag_idx =
                    tab_mcp::diag_inspector::step_diag_index(self.mcp_sessions_ui.selected_diag_idx, vis_len, delta);
                self.invalidate();
            }
            McpSetupCmd::SelectToolLogIdx(idx) => {
                self.mcp_sessions_ui.selected_tool_log_idx = if self.mcp_sessions_ui.selected_tool_log_idx == Some(idx) {
                    None
                } else {
                    Some(idx)
                };
                self.invalidate();
            }
            McpSetupCmd::CopySelectedDiag => {
                let all = crate::core::diagnostic_logs();
                let skip = self.mcp_sessions_ui.logs_cleared_before_len.min(all.len());
                let vis = &all[skip..];
                if !vis.is_empty() {
                    let idx = self.mcp_sessions_ui.selected_diag_idx.unwrap_or(vis.len() - 1).min(vis.len() - 1);
                    if let Some(msg) = vis.get(idx) {
                        if write_clipboard_text(msg) {
                            self.mcp_sessions_ui.diag_copied_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
                            self.set_banner(self.tr("Đã copy lỗi chẩn đoán.", "Copied diagnostic error.", "已复制诊断错误。"), true);
                        }
                    }
                }
                self.invalidate();
            }
            McpSetupCmd::CopySelectedToolLog => {
                if let Some(idx) = self.mcp_sessions_ui.selected_tool_log_idx {
                    let logs = self.mcp.tool_logs();
                    if let Some(e) = logs.get(idx) {
                        let txt = format!("[{}] {} ({}, {}ms) {}", e.ts, e.tool, e.verdict, e.duration_ms, e.target);
                        if write_clipboard_text(&txt) {
                            self.set_banner(self.tr("Đã copy dòng Tool Call.", "Copied Tool Call entry.", "已复制工具调用记录。"), true);
                        }
                    }
                }
                self.invalidate();
            }
            McpSetupCmd::SetLogLevelFilter(f) => {
                self.mcp_sessions_ui.log_level_filter = f.min(3);
                self.invalidate();
            }
            McpSetupCmd::ClearLogsDisplay => {
                self.mcp_sessions_ui.logs_cleared_before_len = crate::core::diagnostic_logs().len();
                self.mcp_sessions_ui.selected_diag_idx = None;
                self.mcp_sessions_ui.selected_tool_log_idx = None;
                self.mcp_log_scroll = 0;
                self.invalidate();
            }
            McpSetupCmd::ToggleTokenReveal => {
                self.mcp_sessions_ui.reveal_token = !self.mcp_sessions_ui.reveal_token;
                self.invalidate();
            }
            McpSetupCmd::ToggleConfigExpanded => {
                self.mcp_sessions_ui.config_expanded = !self.mcp_sessions_ui.config_expanded;
                self.invalidate();
            }
            McpSetupCmd::SelectWizardPath(p) => {
                self.mcp_sessions_ui.wizard_path = p.min(2);
                self.invalidate();
            }
            McpSetupCmd::ApplyPolicyPreset(idx) => {
                let Some(ws) = self.assistant.active_workspace() else {
                    self.set_banner(
                        self.tr(
                            "Chưa có Workspace đang bật — hãy kích hoạt 1 Workspace trước.",
                            "No active Workspace — activate a Workspace first.",
                            "未激活工作区 — 请先启用一个工作区。",
                        ),
                        false,
                    );
                    return;
                };
                let (w, sh, dc, label) = match idx {
                    0 => (false, false, false, "Read-only"),
                    1 => (true, false, false, "Workspace Safe"),
                    2 => (true, true, true, "Full Dev"),
                    _ => return,
                };
                if !self.assistant.update_workspace_flags(&ws.id, Some(w), Some(sh)) {
                    self.set_banner(
                        self.tr("Không thể cập nhật chính sách Workspace.", "Failed to update Workspace policy.", "更新工作区策略失败。"),
                        false,
                    );
                    return;
                }
                self.settings.desktop_control_enabled = dc;
                self.patch_setting("desktopControlEnabled", serde_json::Value::from(dc));
                self.refresh_mcp_sessions_cache(true);
                self.set_banner(format!("MCP Policy: {label}"), true);
                self.invalidate();
            }
            McpSetupCmd::RequestDestructiveConfirm(kind) => {
                self.tab = crate::ui::studio::StudioTab::Mcp;
                self.mcp_sessions_ui.pending_destructive = Some(kind);
                self.invalidate();
            }
            McpSetupCmd::ConfirmDestructive => {
                if let Some(kind) = self.mcp_sessions_ui.pending_destructive.take() {
                    if kind == 1 {
                        self.dispatch_cmd(crate::ui::studio::HitCmd::RevokeMcpOauth);
                    } else if self.mcp.is_running() {
                        self.dispatch_cmd(crate::ui::studio::HitCmd::ToggleMcp);
                    }
                }
                self.invalidate();
            }
            McpSetupCmd::CancelDestructive => {
                self.mcp_sessions_ui.pending_destructive = None;
                self.invalidate();
            }
        }
    }

    pub(in crate::ui::studio) fn handle_create_workspace(&mut self) {
        let title = self.tr("Chọn thư mục gốc cho Project Workspace", "Select root folder for Project Workspace", "选择项目工作区根目录");
        let Some(folder) = pick_folder_dialog("", title) else {
            return;
        };
        let typed = self.read_edit(self.edit_ws_name);
        let name = if typed.is_empty() {
            std::path::Path::new(&folder)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Project")
                .to_string()
        } else {
            typed
        };
        match self.assistant.create_workspace(&name, Some(&folder)) {
            Ok(ws) => {
                self.clear_edit(self.edit_ws_name);
                self.ws_scroll = 0;
                let msg = match self.lang_code() {
                    "en" => format!("Created Project \"{}\"!", ws.name),
                    "zh" => format!("已创建项目“{}”！", ws.name),
                    _ => format!("Đã tạo Project \"{}\"!", ws.name),
                };
                self.set_banner(msg, true);
            }
            Err(e) => self.set_banner(e, false),
        }
    }

    pub(in crate::ui::studio) fn handle_add_workspace_root(&mut self, id: &str) {
        let title = self.tr("Chọn thư mục thêm vào Project", "Select folder to add to Project", "选择要添加到项目的文件夹");
        let Some(folder) = pick_folder_dialog("", title) else {
            return;
        };
        match self.assistant.add_workspace_root(id, &folder) {
            Ok(_) => self.set_banner(
                self.tr("Đã thêm thư mục vào Project!", "Added folder to Project!", "已添加文件夹到项目！"),
                true,
            ),
            Err(e) => self.set_banner(e, false),
        }
    }

    pub(in crate::ui::studio) fn build_workspace_starter_prompt(
        ws: &crate::core::assistant::WorkspaceProject,
        endpoint: Option<&str>,
    ) -> String {
        let roots_txt = if ws.roots.is_empty() {
            "(no root folders configured yet)".to_string()
        } else {
            ws.roots.join(", ")
        };
        let ep_line = endpoint
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("MCP Endpoint: {s}\n"))
            .unwrap_or_default();
        format!(
            "Project: {}\nWorkspace roots: {}\nPermissions: write={}, shell={}\n{ep_line}\nDesktop Pet MCP uses **Code Mode Only** (2 tools: `mcp_search` and `mcp_execute`):\n- Call `mcp_search({{ query, category }})` to discover APIs across `ws | jobs | desktop | pet | bridge | agy`.\n- Call `mcp_execute({{ code, timeout_secs }})` with **pure ES2023 JavaScript** (no TypeScript syntax) and a top-level `return <json>;`.\n- Primary APIs: `api.ws` (`projectInfo`, `glob`, `list`, `stat`, `read`, `readBatch`, `search`, `readSpill`, `edit`, `patch`, `write`, `writeBatch`, `gitInspect`, `undo`, `runCommand`), `api.jobs` (`start`, `poll`, `cancel`, `list`; prefer `auto_background: true` for commands > 10s), `api.desktop.sysHealth`, `api.pet`, `api.bridge`, `api.agy`.\n- If `mcp_execute` returns `APPROVAL_REQUIRED`, invoke the underlying tool once directly via `tools/call` to trigger the desktop approval card.",
            ws.name, roots_txt, ws.allow_workspace_write, ws.allow_workspace_shell
        )
    }

    pub(in crate::ui::studio) fn handle_copy_workspace_starter_prompt(&mut self) {
        let all = self.assistant.list_workspaces();
        let ws = (!self.selected_ws_id.is_empty())
            .then(|| all.iter().find(|w| w.id == self.selected_ws_id).cloned())
            .flatten()
            .or_else(|| self.assistant.active_workspace())
            .or_else(|| all.into_iter().next());
        let Some(ws) = ws else {
            self.set_banner(
                self.tr("Chưa có Project nào để tạo Prompt.", "No Project yet to create Prompt.", "暂无项目可生成提示词。"),
                false,
            );
            return;
        };
        let st = self.mcp.status_json();
        let ep = st
            .get("tunnel")
            .and_then(|t| t.get("publicUrl"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{}/mcp", s.trim_end_matches('/')))
            .or_else(|| {
                st.get("port")
                    .and_then(|v| v.as_u64())
                    .map(|p| format!("http://127.0.0.1:{p}/mcp"))
            });
        let prompt = Self::build_workspace_starter_prompt(&ws, ep.as_deref());
        if write_clipboard_text(&prompt) {
            let msg = match self.lang_code() {
                "en" => format!("Copied Starter Prompt for \"{}\"!", ws.name),
                "zh" => format!("已复制项目“{}”的启动提示词！", ws.name),
                _ => format!("Đã copy Starter Prompt cho \"{}\"!", ws.name),
            };
            self.set_banner(msg, true);
        }
    }


    pub(in crate::ui::studio) fn handle_toggle_mcp(&mut self) {
        if self.mcp.is_running() {
            self.mcp.stop();
            self.assistant.update_mcp_config(&serde_json::json!({"enabled": false}));
            self.set_banner(
                self.tr("Đã tắt MCP Server & dừng Public Tunnel.", "Stopped MCP Server & Public Tunnel.", "已停止 MCP 服务器与公网隧道。"),
                true,
            );
        } else {
            self.assistant.update_mcp_config(&serde_json::json!({"enabled": true}));
            if self.mcp.restart_listener() {
                self.set_banner(
                    self.tr("Đã bật MCP Server — sẵn sàng nhận kết nối AI!", "MCP Server started — ready for AI connections!", "MCP 服务器已启动 — 准备就绪！"),
                    true,
                );
            } else {
                self.set_banner(
                    self.tr("Không thể mở cổng MCP Server local.", "Failed to open local MCP Server port.", "无法打开本地 MCP 服务端口。"),
                    false,
                );
            }
        }
    }

    pub(in crate::ui::studio) fn handle_force_reconnect_mcp(&mut self) {
        let r = self.mcp.force_reconnect_async();
        let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let msg = if ok {
            let _ = self.action_tx.send(StudioAction::ForceReconnectMcp);
            self.tr(
                "Đang ép kết nối lại MCP & Tunnel...",
                "Force reconnecting MCP & Tunnel...",
                "正在强制重连 MCP 与隧道...",
            )
            .to_string()
        } else {
            r.get("error")
                .and_then(|v| v.as_str())
                .unwrap_or(self.tr(
                    "Đang có thao tác kết nối lại chạy nền.",
                    "Reconnect already in progress.",
                    "重连操作正在后台运行。",
                ))
                .to_string()
        };
        self.set_banner(msg, ok);
    }

    pub(in crate::ui::studio) fn handle_copy_mcp_diagnostics(&mut self) {
        let bundle = self.mcp.diagnostics_bundle_json();
        let ok = write_clipboard_text(&bundle);
        let msg = if ok {
            self.tr(
                "Đã sao chép gói chẩn đoán MCP (đã ẩn secret).",
                "Copied redacted MCP diagnostics bundle.",
                "已复制脱敏 MCP 诊断包。",
            )
        } else {
            self.tr("Không thể sao chép vào clipboard.", "Failed to copy to clipboard.", "无法复制到剪贴板。")
        };
        self.set_banner(msg, ok);
    }

    pub(in crate::ui::studio) fn handle_test_mcp(&mut self) {
        let r = self.mcp.run_self_test_async();
        let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let msg = if ok {
            self.tr(
                "Đang chạy kiểm tra MCP 3 chặng (Local -> Public -> Ping)...",
                "Running 3-stage MCP self-test (Local -> Public -> Ping)...",
                "正在运行三阶段 MCP 自检（本地 -> 公网 -> Ping）...",
            )
            .to_string()
        } else {
            r.get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("Self-test already in progress")
                .to_string()
        };
        self.set_banner(msg, ok);
        self.invalidate();
    }

    pub(in crate::ui::studio) fn handle_toggle_tunnel(&mut self) {
        let st = self.mcp.status_json();
        let active = matches!(
            st.get("tunnel").and_then(|t| t.get("state")).and_then(|v| v.as_str()),
            Some("running" | "starting" | "reconnecting")
        );
        if active {
            let r = self.mcp.toggle_tunnel_async(false, None);
            let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            let msg = if ok {
                self.tr("Đang dừng Public HTTPS Tunnel...", "Stopping Public HTTPS Tunnel...", "正在停止公网 HTTPS 隧道...").to_string()
            } else {
                r.get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Tunnel operation already in progress")
                    .to_string()
            };
            self.set_banner(msg, ok);
        } else {
            if !self.mcp.is_running() {
                self.assistant.update_mcp_config(&serde_json::json!({"enabled": true}));
                if !self.mcp.restart_listener() {
                    self.set_banner(
                        self.tr("Không thể bật MCP Server local để nối Tunnel.", "Cannot start local MCP Server for Tunnel.", "无法启动本地 MCP 服务以连接隧道。"),
                        false,
                    );
                    return;
                }
            }
            let r = self.mcp.toggle_tunnel_async(true, None);
            let ok = r.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            let msg = if ok {
                self.tr("Đang khởi chạy Public HTTPS Tunnel (vui lòng đợi vài giây)...", "Starting Public HTTPS Tunnel (please wait a few seconds)...", "正在启动公网 HTTPS 隧道（请稍候数秒）...").to_string()
            } else {
                r.get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or(self.tr("Không thể mở tunnel", "Failed to open tunnel", "无法开启隧道"))
                    .to_string()
            };
            self.set_banner(msg, ok);
        }
    }

    pub(in crate::ui::studio) fn handle_cancel_mcp_job(&mut self, job_id: &str) {
        let ok = crate::bridges::mcp_server::request_cancel_job(job_id);
        let msg = if ok {
            match self.lang_code() {
                "en" => format!("Requested cancel for MCP job {job_id}."), 
                "zh" => format!("已请求取消 MCP 任务 {job_id}。"),
                _ => format!("Đã gửi lệnh hủy tác vụ MCP {job_id}."), 
            }
        } else {
            match self.lang_code() {
                "en" => format!("MCP job {job_id} already finished or not found."),
                "zh" => format!("MCP 任务 {job_id} 已结束或不存在。"),
                _ => format!("Tác vụ MCP {job_id} đã kết thúc hoặc không tồn tại."),
            }
        };
        self.set_banner(msg, ok);
        self.invalidate();
    }
}
