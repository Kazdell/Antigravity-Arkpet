use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::{Map, Value};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE, WM_CLOSE};

use crate::app::{list_all_cached_models, AppState, HOTKEY_ID_QUICK_CHAT, WM_AGY_EVENT};
use crate::bridges::ipc::IpcEvent;
use crate::bridges::mcp_server::McpPetCommand;
use crate::bridges::pet_chat::{spawn_pet_chat, PetChatEvent, PetChatRequest};
use crate::core::settings::{
    is_windows_startup_pointing_here, load_settings, parse_snapshot_value_merged,
    patch_settings_atomic, set_windows_startup, PetSettings, SnapshotMetrics,
};
use crate::engine::catalog::load_catalog;
use crate::platform::sys::{
    handoff_prompt_to_gemini, open_or_focus_gemini_app, play_subtle_chime, read_clipboard_text,
    register_global_hotkey, unregister_global_hotkey, wake_or_focus_antigravity,
};
use crate::ui::approval::ApprovalDecision;
use crate::ui::quick_chat::{spawn_agy_stream, AgyStreamEvent, ChatTargetMode, QuickChatAction};
use crate::ui::studio::StudioAction;
use crate::ui::tray_menu::TrayAction;

impl AppState {
    pub(crate) fn flush_pet_count(&mut self) -> bool {
        if !self.pet_count_dirty {
            return false;
        }
        self.pet_count_dirty = false;
        self.patch_setting("petCount", Value::from(self.settings.pet_count));
        true
    }
    pub(crate) fn patch_setting(&self, key: &str, value: Value) {
        let mut m = Map::new();
        m.insert(key.into(), value);
        patch_settings_atomic(&self.rt_dir, m);
    }

    pub(crate) fn set_visible(&mut self, vis: bool) {
        self.user_visible = vis;
        unsafe {
            ShowWindow(self.hwnd, if vis { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if vis {
            self.apply_topmost();
        }
        self.sync_studio_shared();
    }

    fn toggle_favorite(&mut self, pid: String) {
        if let Some(pos) = self.settings.favorite_pets.iter().position(|x| x == &pid) {
            self.settings.favorite_pets.remove(pos);
        } else {
            self.settings.favorite_pets.push(pid);
        }
        let val = serde_json::to_value(&self.settings.favorite_pets).unwrap_or(Value::Array(vec![]));
        self.patch_setting("favoritePets", val);
    }

    fn toggle_current_favorite(&mut self) {
        let canonical_id = self
            .find_catalog_entry(&self.settings.pet_id)
            .map(|v| v.id.clone())
            .unwrap_or_else(|| self.settings.pet_id.clone());
        let target = if self.settings.favorite_pets.iter().any(|x| x == &self.settings.pet_id) {
            self.settings.pet_id.clone()
        } else {
            canonical_id
        };
        self.toggle_favorite(target);
    }

    pub(crate) fn apply_snapshot_result(&mut self, metrics: SnapshotMetrics, merged_st: PetSettings) {
        let prev_pet = self.metrics.pet_id.clone();
        let prev_top = self.settings.always_on_top;
        let prev_hud = self.settings.desktop_hud_style.clone();
        let prev_sz = self.pet_size;
        self.metrics = metrics;
        self.settings = merged_st;
        if self.settings.desktop_size != prev_sz || self.settings.desktop_hud_style != prev_hud {
            self.apply_size(self.settings.desktop_size, false);
        }
        if prev_top != self.settings.always_on_top {
            self.apply_topmost();
        }
        if !self.metrics.pet_id.is_empty()
            && self.metrics.pet_id != prev_pet
            && self.metrics.pet_id != self.settings.pet_id
        {
            let pid = self.metrics.pet_id.clone();
            let dname = self.metrics.pet_display_name.clone();
            self.switch_pet_by_id(&pid, &dname, false);
        }
        self.push_mcp_pet_status();
        self.broadcast_state_sync();
    }

    pub(crate) fn apply_hot_settings(&mut self) {
        let prev_top = self.settings.always_on_top;
        let prev_sz = self.pet_size;
        let prev_hud = self.settings.desktop_hud_style.clone();
        let prev_hk = self.registered_hotkey.clone();
        self.settings = load_settings(&self.rt_dir);
        if self.settings.desktop_size != prev_sz || self.settings.desktop_hud_style != prev_hud {
            self.apply_size(self.settings.desktop_size, false);
        }
        if self.settings.always_on_top != prev_top {
            self.apply_topmost();
        }
        if self.settings.global_hotkey != prev_hk {
            unregister_global_hotkey(self.hwnd, HOTKEY_ID_QUICK_CHAT);
            register_global_hotkey(self.hwnd, HOTKEY_ID_QUICK_CHAT, &self.settings.global_hotkey);
            self.registered_hotkey = self.settings.global_hotkey.clone();
        }
        self.broadcast_state_sync();
    }

    fn save_companions(&mut self) {
        let val = serde_json::to_value(&self.settings.companion_pets).unwrap_or(Value::Array(vec![]));
        self.patch_setting("companionPets", val);
        self.companions.sync_desired(
            &self.settings,
            &self.metrics,
            &self.catalog_entries,
            &self.settings.language,
        );
    }

    pub(crate) fn add_companion_pet(&mut self, opt_pid: Option<String>) {
        if self.settings.companion_pets.len() >= 3 {
            return;
        }
        let chosen = opt_pid
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let mut pool: Vec<String> = self
                    .all_models
                    .iter()
                    .map(|k| format!("ark:{k}"))
                    .filter(|pid| {
                        pid != &self.settings.pet_id && !self.settings.companion_pets.contains(pid)
                    })
                    .collect();
                if pool.is_empty() {
                    return None;
                }
                let idx = (self.phys.next_rand_f32() * pool.len() as f32) as usize % pool.len();
                Some(pool.swap_remove(idx))
            });
        if let Some(pid) = chosen.filter(|p| !self.settings.companion_pets.contains(p)) {
            self.settings.companion_pets.push(pid);
            self.save_companions();
        }
    }

    pub(crate) fn remove_companion_pet(&mut self, pid: &str) {
        self.settings.companion_pets.retain(|x| x != pid);
        self.save_companions();
    }

    pub(crate) fn clear_companion_pets(&mut self) {
        self.settings.companion_pets.clear();
        self.save_companions();
    }

    pub(crate) fn pet_anchor(&self) -> (i32, i32, i32, i32) {
        (
            self.phys.x.round() as i32,
            self.phys.y.round() as i32,
            self.win_w,
            self.win_h,
        )
    }

    pub(crate) fn open_quick_chat(&mut self, prefill: Option<&str>) {
        self.drain_quick_chat_and_agy();
        if prefill.is_none() && self.quick_chat.is_visible() {
            self.quick_chat.close();
            return;
        }
        let anchor = self.pet_anchor();
        self.quick_chat.open_near(
            anchor,
            &self.settings.language,
            &self.metrics,
            &self.settings,
            prefill,
        );
    }

    pub(crate) fn toggle_focus_timer(&mut self, mins: u64) {
        if self.focus_until.take().is_some() {
            self.local_bubble = Some((
                "Đã tắt bộ đếm tập trung.".into(),
                Instant::now() + std::time::Duration::from_secs_f32(3.0),
            ));
            return;
        }
        let eff = mins.clamp(1, 180);
        self.focus_mins = eff;
        self.focus_until = Some(Instant::now() + std::time::Duration::from_secs(eff * 60));
        self.local_bubble = Some((
            format!("Bắt đầu tập trung {eff} phút cùng nhau nhé!"),
            Instant::now() + std::time::Duration::from_secs_f32(4.0),
        ));
    }

    fn handle_local_chat_command(&mut self, raw: &str) {
        let mut parts = raw.trim().splitn(2, ' ');
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg = parts.next().unwrap_or("").trim();

        match cmd.as_str() {
            "/timer" => {
                let mins = arg.trim_end_matches('m').trim().parse::<u64>().unwrap_or(25);
                self.toggle_focus_timer(mins);
                let reply = if self.focus_until.is_some() {
                    format!("\nĐã bật hẹn giờ tập trung {mins} phút.")
                } else {
                    "\nĐã hủy hẹn giờ tập trung.".to_string()
                };
                self.quick_chat.push_message("assistant", &reply);
            }
            "/note" => self.cmd_add_note(arg),
            "/notes" => self.cmd_list_notes(),
            "/remind" => self.cmd_add_reminder(arg),
            "/reminders" => self.cmd_list_reminders(),
            "/gemini" => {
                let p = arg.to_string();
                std::thread::spawn(move || {
                    if p.is_empty() {
                        let _ = open_or_focus_gemini_app();
                    } else {
                        let _ = handoff_prompt_to_gemini(&p);
                    }
                });
                self.quick_chat
                    .push_message("assistant", "\nĐã chuyển sang Google Gemini App!");
            }
            _ => self.quick_chat.push_message(
                "assistant",
                "\nLệnh hỗ trợ: /timer, /note, /notes, /remind, /reminders, /gemini",
            ),
        }
    }

    fn cmd_add_note(&mut self, arg: &str) {
        if arg.is_empty() {
            self.quick_chat
                .push_message("assistant", "\nCú pháp: /note <nội dung ghi chú>");
            return;
        }
        let msg = match self.assistant.add_note(arg) {
            Ok(_) => format!("\nĐã lưu ghi chú: {arg}"),
            Err(e) => format!("\nLỗi lưu ghi chú: {e}"),
        };
        self.quick_chat.push_message("assistant", &msg);
    }

    fn cmd_list_notes(&mut self) {
        let items = self.assistant.list_notes(8);
        if items.is_empty() {
            self.quick_chat
                .push_message("assistant", "\nChưa có ghi chú nào.");
            return;
        }
        let lines: Vec<String> = items
            .iter()
            .filter_map(|v| v.get("text").and_then(|s| s.as_str()).map(|s| format!("• {s}")))
            .collect();
        self.quick_chat
            .push_message("assistant", &format!("\nGhi chú gần đây:\n{}", lines.join("\n")));
    }

    fn cmd_add_reminder(&mut self, arg: &str) {
        if arg.is_empty() {
            self.quick_chat.push_message(
                "assistant",
                "\nCú pháp: /remind 15m uống nước (hoặc 18:30 tập gym)",
            );
            return;
        }
        let msg = match self.assistant.add_reminder_from_spec(arg) {
            Ok(r) => {
                let due = r.get("dueIso").and_then(|v| v.as_str()).unwrap_or("");
                let txt = r.get("text").and_then(|v| v.as_str()).unwrap_or(arg);
                format!("\nĐã hẹn nhắc ({due}): {txt}")
            }
            Err(_) => "\nCú pháp chưa hợp lệ (vd: /remind 15m uống nước)".to_string(),
        };
        self.quick_chat.push_message("assistant", &msg);
    }

    fn cmd_list_reminders(&mut self) {
        let items = self.assistant.list_reminders(false, 8);
        if items.is_empty() {
            self.quick_chat
                .push_message("assistant", "\nKhông có nhắc nhở nào đang chờ.");
            return;
        }
        let lines: Vec<String> = items
            .iter()
            .map(|v| {
                let t = v.get("text").and_then(|s| s.as_str()).unwrap_or("");
                let d = v.get("dueIso").and_then(|s| s.as_str()).unwrap_or("");
                format!("• [{d}] {t}")
            })
            .collect();
        self.quick_chat
            .push_message("assistant", &format!("\nNhắc nhở đang chờ:\n{}", lines.join("\n")));
    }

    fn handle_agy_stream_event(&mut self, ev: AgyStreamEvent) {
        match ev {
            AgyStreamEvent::Chunk(txt) => self.quick_chat.push_agy_message("assistant", &txt),
            AgyStreamEvent::Tool(name) => self.quick_chat.set_busy(true, &format!("Tool: {name}")),
            AgyStreamEvent::Status(st) => self.quick_chat.set_busy(true, &st),
            AgyStreamEvent::Done(ok, msg) => {
                self.agy_cancel = None;
                self.quick_chat.set_busy(false, if ok { "Sẵn sàng" } else { &msg });
                if !ok && !msg.trim().is_empty() {
                    self.quick_chat.push_agy_message("assistant", &format!("\n{msg}"));
                }
            }
        }
    }

    fn handle_pet_chat_event(&mut self, ev: PetChatEvent) {
        match ev {
            PetChatEvent::Done { text, model_label } => {
                self.quick_chat.finish_pet_reply(&text, true);
                self.quick_chat
                    .set_busy(false, &format!("Pet Chat ({model_label}) · WinHTTP"));
                let preview: String = text.chars().take(90).collect();
                let bubble = if text.chars().count() > 90 { format!("{preview}...") } else { preview };
                self.local_bubble = Some((bubble, Instant::now() + std::time::Duration::from_secs_f32(4.5)));
            }
            PetChatEvent::Error(err) => {
                self.quick_chat.finish_pet_reply(&err, false);
                let short: String = err.chars().take(70).collect();
                self.local_bubble = Some((
                    format!("Pet Chat lỗi: {short}"),
                    Instant::now() + std::time::Duration::from_secs_f32(4.5),
                ));
            }
        }
    }

    pub(crate) fn drain_quick_chat_and_agy(&mut self) {
        for act in self.quick_chat.poll_actions() {
            self.handle_quick_chat_action(act);
        }
        while let Ok(ev) = self.agy_rx.try_recv() {
            self.handle_agy_stream_event(ev);
        }
        while let Ok(ev) = self.pet_chat_rx.try_recv() {
            self.handle_pet_chat_event(ev);
        }
    }

    fn send_pet_chat_prompt(&mut self, prompt: String) {
        let pet_name = if !self.metrics.pet_display_name.trim().is_empty() {
            self.metrics.pet_display_name.clone()
        } else if let Some(entry) = self.find_catalog_entry(&self.settings.pet_id) {
            entry.name.clone()
        } else {
            self.settings
                .pet_id
                .strip_prefix("ark:")
                .unwrap_or(&self.settings.pet_id)
                .to_string()
        };
        let pinned_notes: Vec<String> = self
            .assistant
            .list_notes(12)
            .into_iter()
            .filter(|v| v.get("pinned").and_then(|b| b.as_bool()).unwrap_or(false))
            .filter_map(|v| v.get("text").and_then(|s| s.as_str()).map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
        let history = self.quick_chat.pet_history_turns();
        match spawn_pet_chat(
            PetChatRequest {
                rt_dir: self.rt_dir.clone(),
                pet_name,
                pinned_notes,
                history,
                prompt,
            },
            self.pet_chat_tx.clone(),
            self.hwnd as isize,
            WM_AGY_EVENT,
        ) {
            Ok(model_label) => self.quick_chat.begin_pet_reply(&model_label),
            Err(msg) => self.quick_chat.finish_pet_reply(&msg, false),
        }
    }

    fn handle_quick_chat_action(&mut self, act: QuickChatAction) {
        match act {
            QuickChatAction::SendPrompt {
                mode: ChatTargetMode::PetChat,
                prompt,
            } => self.send_pet_chat_prompt(prompt),
            QuickChatAction::SendPrompt {
                mode: ChatTargetMode::AntigravityCode,
                prompt,
            } => {
                self.handle_quick_chat_action(QuickChatAction::SendToAgy {
                    prompt,
                    conversation_id: String::new(),
                });
            }
            QuickChatAction::SendPrompt {
                mode: ChatTargetMode::GeminiApp,
                prompt,
            } => {
                self.handle_quick_chat_action(QuickChatAction::HandoffGemini { prompt });
            }
            QuickChatAction::SendToAgy { prompt, conversation_id } => {
                if self.settings.wake_antigravity_on_chat && !self.antigravity_open {
                    let _ = wake_or_focus_antigravity();
                }
                if let Some(prev) = self.agy_cancel.take() {
                    prev.store(true, Ordering::Relaxed);
                }
                self.quick_chat.set_busy(true, "Đang gửi Antigravity...");
                let cancel = spawn_agy_stream(
                    prompt,
                    conversation_id,
                    self.metrics.cwd.clone(),
                    self.agy_tx.clone(),
                    self.hwnd,
                    WM_AGY_EVENT,
                );
                if cancel.is_some() {
                    self.agy_cancel = cancel;
                    return;
                }
                self.quick_chat.set_busy(false, "");
                self.quick_chat
                    .push_message("assistant", "\nKhông tìm thấy agy.exe — đang mở Antigravity IDE!");
                let _ = wake_or_focus_antigravity();
            }
            QuickChatAction::HandoffGemini { prompt } => {
                std::thread::spawn(move || {
                    let _ = handoff_prompt_to_gemini(&prompt);
                });
                self.quick_chat.push_message(
                    "assistant",
                    "\nĐã copy prompt & mở Google Gemini App.",
                );
            }
            QuickChatAction::LocalCommand { raw } => self.handle_local_chat_command(&raw),
            QuickChatAction::SaveLastNote(text) => {
                let clean = text.trim();
                if clean.is_empty() {
                    self.quick_chat
                        .set_busy(false, "Chưa có nội dung để lưu ghi chú.");
                    return;
                }
                match self.assistant.add_note(clean) {
                    Ok(_) => {
                        self.quick_chat.set_busy(false, "✓ Đã lưu vào Ghi chú");
                        self.local_bubble = Some((
                            "Đã lưu ghi chú từ Quick Chat!".into(),
                            Instant::now() + std::time::Duration::from_secs_f32(3.0),
                        ));
                    }
                    Err(e) => {
                        self.quick_chat
                            .set_busy(false, &format!("Lỗi lưu ghi chú: {e}"));
                    }
                }
            }
            QuickChatAction::PickAttachment => {
                let Some(clip) = read_clipboard_text() else {
                    return;
                };
                let clean = clip.trim();
                if clean.is_empty() {
                    return;
                }
                if Path::new(clean).exists() {
                    self.quick_chat.add_attachments(&[clean.to_string()]);
                } else {
                    self.quick_chat.push_message("user", &format!("[Clipboard] {clean}"));
                }
            }
            QuickChatAction::Moved { x, y } => {
                self.settings.quick_chat_x = Some(x);
                self.settings.quick_chat_y = Some(y);
                let mut patch = Map::new();
                patch.insert("quickChatX".into(), Value::from(x));
                patch.insert("quickChatY".into(), Value::from(y));
                patch_settings_atomic(&self.rt_dir, patch);
            }
            QuickChatAction::ResetPosition => {
                self.settings.quick_chat_x = None;
                self.settings.quick_chat_y = None;
                let mut patch = Map::new();
                patch.insert("quickChatX".into(), Value::Null);
                patch.insert("quickChatY".into(), Value::Null);
                patch_settings_atomic(&self.rt_dir, patch);
            }
            QuickChatAction::Closed => {}
        }
    }

    pub(crate) fn drain_ipc_events(&mut self) {
        while let Ok(ev) = self.ipc_rx.try_recv() {
            match ev {
                IpcEvent::SnapshotPush(v) => {
                    let (metrics, merged_st) = parse_snapshot_value_merged(&self.rt_dir, &v, &self.settings);
                    self.apply_snapshot_result(metrics, merged_st);
                }
                IpcEvent::HookEvent(v) => self.apply_hook_event(&v),
                IpcEvent::ApprovalRequest { payload, reply_tx } => {
                    self.approval_card.enqueue_ipc_request(payload, reply_tx);
                }
                IpcEvent::Command { cmd, args } => self.handle_ipc_command(&cmd, &args),
                IpcEvent::BridgeQuery {
                    cmd,
                    args,
                    reply_tx,
                } => self.handle_ipc_bridge_query(&cmd, &args, reply_tx),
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
                serde_json::json!({ "ok": true, "tasks": tasks })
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
                            Instant::now() + std::time::Duration::from_secs_f32(4.2),
                        ));
                        serde_json::json!({ "ok": true, "task": task })
                    }
                    Err(e) => serde_json::json!({ "ok": false, "error": e }),
                }
            }
            _ => serde_json::json!({ "ok": false, "error": format!("Unknown bridge command: {cmd}") }),
        };
        let _ = reply_tx.send(resp);
    }

    fn apply_hook_event(&mut self, v: &Value) {
        if let Some(ph) = v.get("phase").and_then(|x| x.as_str()) {
            self.metrics.phase = ph.to_ascii_lowercase();
        }
        if let Some(b) = v.get("bubble").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            self.metrics.bubble = b.to_string();
        }
        if let Some(ac) = v.get("arkClip").and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
            self.metrics.ark_clip = ac.to_ascii_lowercase();
        }
        self.metrics.source = "hook".to_string();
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
        let matched = self.catalog_entries.iter().find(|v| v.id.eq_ignore_ascii_case(q))
            .or_else(|| self.catalog_entries.iter().find(|v| v.name.eq_ignore_ascii_case(q)))
            .or_else(|| self.catalog_entries.iter().find(|v| {
                v.id.to_ascii_lowercase().contains(&q_lc)
                    || v.name.to_ascii_lowercase().contains(&q_lc)
            }));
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
                        Instant::now() + std::time::Duration::from_secs_f32(5.2),
                    ));
                    self.phys.oneshot_clip = Some("interact");
                    self.phys.oneshot_timer = 1.6;
                    if self.settings.sound_alert && kind != "silent" {
                        play_subtle_chime();
                    }
                }
                McpPetCommand::SwitchPet { pet_id, mode } => {
                    self.handle_mcp_switch_pet(&pet_id, &mode);
                }
                McpPetCommand::RequestApproval { payload, reply_tx } => {
                    self.approval_card.enqueue_ipc_request(payload, reply_tx);
                    self.phys.oneshot_clip = Some("work");
                    self.phys.oneshot_timer = 1.6;
                }
            }
        }
    }

    pub(crate) fn drain_tray_actions(&mut self) {
        let mut any = false;
        while let Ok(act) = self.tray_rx.try_recv() {
            any = true;
            if self.handle_tray_action(act) {
                return;
            }
        }
        if any && self.tray_menu.is_open() {
            let snap = self.build_tray_snapshot();
            self.tray_menu.refresh_if_open(snap);
        }
        self.sync_studio_shared();
    }

    fn handle_tray_action(&mut self, act: TrayAction) -> bool {
        match act {
            TrayAction::ToggleVisible => self.toggle_visibility_state(),
            TrayAction::OpenStudio => self.open_native_studio(),
            TrayAction::QuickChat => self.open_quick_chat(None),
            TrayAction::ToggleFocusTimer => self.toggle_focus_timer(25),
            TrayAction::OpenIde => {
                let _ = wake_or_focus_antigravity();
            }
            TrayAction::OpenGemini => {
                std::thread::spawn(|| {
                    let _ = open_or_focus_gemini_app();
                });
            }
            TrayAction::ToggleCurrentFavorite => self.toggle_current_favorite(),
            TrayAction::RandomModel => self.switch_random_model(),
            TrayAction::SelectPet(pid, lbl) => self.switch_pet_by_id(&pid, &lbl, true),
            TrayAction::AddRandomCompanion => self.add_companion_pet(None),
            TrayAction::GatherCompanions => {
                self.companions.gather_near(self.phys.x, self.phys.y, &self.scr);
            }
            TrayAction::ShuffleSwarmModels => self.shuffle_swarm_and_save(),
            TrayAction::ClearCompanions => self.clear_companion_pets(),
            TrayAction::RemoveCompanion(pid) => self.remove_companion_pet(&pid),
            TrayAction::ToggleRoam => {
                self.settings.free_roam = !self.settings.free_roam;
                self.patch_setting("freeRoam", Value::from(self.settings.free_roam));
            }
            TrayAction::TogglePhysics => {
                self.settings.window_physics = !self.settings.window_physics;
                self.patch_setting("windowPhysics", Value::from(self.settings.window_physics));
            }
            TrayAction::ToggleBubble => {
                self.settings.show_bubble = !self.settings.show_bubble;
                self.patch_setting("showBubble", Value::from(self.settings.show_bubble));
            }
            TrayAction::ToggleGhost => {
                self.settings.ghost_mode = !self.settings.ghost_mode;
                self.patch_setting("ghostMode", Value::from(self.settings.ghost_mode));
            }
            TrayAction::ToggleTopmost => {
                self.settings.always_on_top = !self.settings.always_on_top;
                self.apply_topmost();
                self.patch_setting("alwaysOnTop", Value::from(self.settings.always_on_top));
            }
            TrayAction::ToggleFullscreenHide => {
                self.settings.auto_hide_fullscreen = !self.settings.auto_hide_fullscreen;
                if !self.settings.auto_hide_fullscreen && self.hidden_by_fullscreen {
                    self.hidden_by_fullscreen = false;
                    if self.user_visible {
                        unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
                        self.apply_topmost();
                    }
                }
                self.patch_setting("autoHideFullscreen", Value::from(self.settings.auto_hide_fullscreen));
            }
            TrayAction::ToggleStartup => set_windows_startup(!is_windows_startup_pointing_here()),
            TrayAction::SetSize(sz) => self.apply_size(sz, true),
            TrayAction::SetHudStyle(st) => {
                self.settings.desktop_hud_style = st.clone();
                self.apply_size(self.pet_size, false);
                self.patch_setting("desktopHudStyle", Value::from(st));
            }
            TrayAction::Quit => {
                self.flush_pet_count();
                self.tray_menu.close();
                unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
                return true;
            }
        }
        false
    }

    fn toggle_visibility_state(&mut self) {
        if self.user_visible {
            self.set_visible(false);
        } else {
            self.bring_to_front();
        }
    }

    fn shuffle_swarm_and_save(&mut self) {
        let main_pid = self.settings.pet_id.clone();
        if self.companions.shuffle_swarm_models(
            &self.catalog_entries,
            &main_pid,
            &mut self.settings,
        ) {
            let val = serde_json::to_value(&self.settings.swarm_pet_models)
                .unwrap_or(Value::Array(vec![]));
            self.patch_setting("swarmPetModels", val);
        }
    }

    pub(crate) fn drain_studio_ui_actions(&mut self) {
        let mut any = false;
        while let Ok(act) = self.studio_ui_rx.try_recv() {
            any = true;
            match act {
                StudioAction::SelectPet(pid, name) => self.switch_pet_by_id(&pid, &name, true),
                StudioAction::ToggleFavorite(pid) => self.toggle_favorite(pid),
                StudioAction::AddCompanion(opt) => self.add_companion_pet(opt),
                StudioAction::GatherCompanions => {
                    self.companions.gather_near(self.phys.x, self.phys.y, &self.scr);
                }
                StudioAction::ShuffleSwarmModels => self.shuffle_swarm_and_save(),
                StudioAction::RemoveCompanion(pid) => self.remove_companion_pet(&pid),
                StudioAction::ClearCompanions => self.clear_companion_pets(),
                StudioAction::ToggleVisible => self.toggle_visibility_state(),
                StudioAction::OpenQuickChat => self.open_quick_chat(None),
                StudioAction::ApplySettingsPatch(patch) => {
                    patch_settings_atomic(&self.rt_dir, patch);
                    self.apply_hot_settings();
                }
                StudioAction::SetSize(sz) => self.apply_size(sz, true),
                StudioAction::SetLanguage(lc) => {
                    self.settings.language = lc.clone();
                    self.patch_setting("language", Value::from(lc.clone()));
                    let cat = load_catalog(&self.rig_data, &self.app_root, &lc);
                    self.catalog_entries = cat.by_id.values().cloned().collect();
                    self.companions.sync_desired(
                        &self.settings,
                        &self.metrics,
                        &self.catalog_entries,
                        &self.settings.language,
                    );
                    self.quick_chat.sync_snapshot(&self.metrics, &self.settings, &self.settings.language);
                }
                StudioAction::SetWindowsStartup(en) => set_windows_startup(en),
                StudioAction::CatalogReloaded => {
                    self.all_models = list_all_cached_models(&self.cache_root);
                    let cat = load_catalog(&self.rig_data, &self.app_root, &self.settings.language);
                    self.catalog_entries = cat.by_id.values().cloned().collect();
                }
            }
        }
        if any {
            self.sync_studio_shared();
            if self.tray_menu.is_open() {
                let snap = self.build_tray_snapshot();
                self.tray_menu.refresh_if_open(snap);
            }
        }
    }

    pub(crate) fn poll_approval_and_chat(&mut self) {
        let now = Instant::now();
        let interval = if self.approval_card.is_open() { 0.1 } else { 0.35 };
        if now.duration_since(self.last_card_check).as_secs_f32() < interval {
            return;
        }
        self.last_card_check = now;
        let anchor = self.pet_anchor();
        if let Some(outcome) = self.approval_card.poll_and_render(
            self.settings.pet_approval_enabled,
            &self.settings.pet_approval_mode,
            self.settings.pet_waiting_alert,
            self.settings.sound_alert,
            &self.settings.language,
            anchor,
        ) {
            if outcome.decision == ApprovalDecision::Ask {
                let _ = wake_or_focus_antigravity();
            }
        }
        self.drain_quick_chat_and_agy();
    }
}
