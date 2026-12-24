use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

use crate::app::AppState;
use crate::bridges::ipc::IpcEvent;
use crate::bridges::mcp_server::McpPetCommand;
use crate::core::settings::parse_snapshot_value_merged;
use crate::platform::sys::play_subtle_chime;

impl AppState {
    pub(crate) fn drain_ipc_events(&mut self) {
        while let Ok(ev) = self.ipc_rx.try_recv() {
            match ev {
                IpcEvent::SnapshotPush(v) => {
                    let (metrics, merged_st) =
                        parse_snapshot_value_merged(&self.rt_dir, &v, &self.settings);
                    self.apply_snapshot_result(metrics, merged_st);
                }
                IpcEvent::HookEvent(v) => self.apply_hook_event(&v),
                IpcEvent::ApprovalRequest { payload, reply_tx } => {
                    let loud = payload.get("tool").and_then(|v| v.as_str()) == Some("desktop_control")
                        || payload.get("kind").and_then(|v| v.as_str()) == Some("risky");
                    if loud && self.settings.sound_alert {
                        play_subtle_chime();
                    }
                    self.approval_card.enqueue_ipc_request(payload, reply_tx);
                }
                IpcEvent::Command { cmd, args } => self.handle_ipc_command(&cmd, &args),
                IpcEvent::BridgeQuery { cmd, args, reply_tx } => {
                    self.handle_ipc_bridge_query(&cmd, &args, reply_tx);
                }
            }
        }
    }

    fn handle_ipc_bridge_query(
        &mut self,
        cmd: &str,
        args: &Value,
        reply_tx: std::sync::mpsc::Sender<Value>,
    ) {
        let resp = match cmd {
            "bridge_list" => {
                let to = args.get("to").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty());
                let status = args
                    .get("status")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize)
                    .unwrap_or(20);
                let tasks = self.assistant.list_bridge_tasks(to, status, limit);
                json!({ "ok": true, "tasks": tasks })
            }
            "bridge_send" => {
                let to = args
                    .get("to")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("gemini_web");
                let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("");
                let conv_id = args
                    .get("convId")
                    .or_else(|| args.get("conv_id"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let cwd = args.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
                match self
                    .assistant
                    .create_bridge_task("antigravity", to, title, body, cwd, conv_id)
                {
                    Ok(task) => {
                        self.local_bubble = Some((
                            format!("Bridge -> {to}: {}", task.title),
                            Instant::now() + Duration::from_secs_f32(4.2),
                        ));
                        json!({ "ok": true, "task": task })
                    }
                    Err(e) => json!({ "ok": false, "error": e }),
                }
            }
            "mcp_status" => {
                let cfg = self.assistant.get_mcp_config();
                let running = self.mcp.is_running();
                let bound = self.mcp.bound_port();
                let pref_port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(37918) as u16;
                let port = if running && bound > 0 { bound } else { pref_port };
                let remote = self.desktop_ctl.status().remote_enabled;
                json!({
                    "ok": true,
                    "running": running,
                    "enabled": cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
                    "port": port,
                    "compactTools": cfg.get("mcpCompactTools").and_then(|v| v.as_bool()).unwrap_or(false),
                    "remoteEnabled": remote,
                })
            }
            _ => json!({ "ok": false, "error": format!("Unknown bridge command: {cmd}") }),
        };
        let _ = reply_tx.send(resp);
    }

    fn apply_hook_event(&mut self, v: &Value) {
        if let Some(ph) = v.get("phase").and_then(|x| x.as_str()) {
            self.metrics.phase = ph.to_ascii_lowercase();
        }
        if let Some(b) = v.get("bubble").and_then(|x| x.as_str()) {
            self.metrics.bubble = b.to_string();
        }
        if let Some(ac) = v.get("arkClip").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            self.metrics.ark_clip = ac.to_ascii_lowercase();
        }
        self.metrics.source = "hook".to_string();
        if self.metrics.phase != self.last_hook_phase {
            let ph = self.metrics.phase.clone();
            self.last_hook_phase = ph.clone();
            if self.metrics.bubble.is_empty()
                && matches!(ph.as_str(), "thinking" | "editing" | "running" | "done" | "error")
            {
                let q = self.pick_pet_quote(&ph, 0, None);
                if !q.is_empty() {
                    self.local_bubble =
                        Some((q, Instant::now() + Duration::from_secs_f32(3.8)));
                }
            }
        }
        self.push_mcp_pet_status();
    }

    fn handle_ipc_command(&mut self, cmd: &str, args: &Value) {
        match cmd {
            "show" => self.bring_to_front(),
            "quick_chat" => self.open_quick_chat(None),
            "open_studio" => self.open_native_studio(),
            "set_visible" => {
                let vis = args.get("visible").and_then(|x| x.as_bool()).unwrap_or(true);
                self.set_visible(vis);
            }
            "select_pet" => {
                if let Some(pid) = args.get("petId").and_then(|x| x.as_str()) {
                    let name = args.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    self.switch_pet_by_id(pid, name, true);
                }
            }
            "quit" => {
                self.flush_pet_count();
                unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
            }
            _ => {}
        }
    }

    fn handle_mcp_switch_pet(&mut self, pet_id: &str, mode: &str) {
        let q = pet_id.trim();
        let q_lc = q.to_ascii_lowercase();
        let matched = self.catalog.find_variant(q).or_else(|| {
            let by_id = &self.catalog.by_id;
            by_id
                .values()
                .find(|v| v.id.eq_ignore_ascii_case(q))
                .or_else(|| by_id.values().find(|v| v.name.eq_ignore_ascii_case(q)))
                .or_else(|| {
                    by_id.values().find(|v| {
                        v.id.to_ascii_lowercase().contains(&q_lc)
                            || v.name.to_ascii_lowercase().contains(&q_lc)
                    })
                })
        });
        let (resolved_id, resolved_name) = match matched {
            Some(v) => (v.id.clone(), self.resolve_pet_display(&v.id)),
            None => (q.to_string(), self.resolve_pet_display(q)),
        };
        if mode == "companion" {
            self.add_companion_pet(Some(resolved_id));
        } else {
            self.switch_pet_by_id(&resolved_id, &resolved_name, true);
        }
    }

    pub(crate) fn drain_mcp_commands(&mut self) {
        while let Ok(cmd) = self.mcp_rx.try_recv() {
            match cmd {
                McpPetCommand::Notify { message, kind } => {
                    let clean = message.trim();
                    if clean.is_empty() {
                        continue;
                    }
                    self.local_bubble = Some((
                        clean.to_string(),
                        Instant::now() + Duration::from_secs_f32(5.2),
                    ));
                    let dur = self.player.clip_duration("interact");
                    self.phys.set_oneshot("interact", dur);
                    if self.settings.sound_alert && kind != "silent" {
                        play_subtle_chime();
                    }
                }
                McpPetCommand::SwitchPet { pet_id, mode } => {
                    self.handle_mcp_switch_pet(&pet_id, &mode);
                }
                McpPetCommand::RequestApproval { payload, reply_tx } => {
                    if self.settings.pet_approval_mode.eq_ignore_ascii_case("off") {
                        let _ = reply_tx.send("allow".to_string());
                        continue;
                    }
                    let loud = payload.get("tool").and_then(|v| v.as_str()) == Some("desktop_control")
                        || payload.get("kind").and_then(|v| v.as_str()) == Some("risky");
                    if loud && self.settings.sound_alert {
                        play_subtle_chime();
                    }
                    self.approval_card.enqueue_ipc_request(payload, reply_tx);
                    let dur = self.player.clip_duration("work");
                    self.phys.set_oneshot("work", dur);
                }
            }
        }
    }
}
