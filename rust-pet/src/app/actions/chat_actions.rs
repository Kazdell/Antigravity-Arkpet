use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::app::{AppState, WM_AGY_EVENT};
use crate::bridges::pet_chat::{spawn_pet_chat, PetChatEvent, PetChatRequest};
use crate::core::settings::patch_settings_atomic;
use crate::platform::sys::{
    handoff_prompt_to_gemini, open_or_focus_gemini_app, read_clipboard_text,
    wake_or_focus_antigravity,
};
use crate::ui::approval::ApprovalDecision;
use crate::ui::quick_chat::{spawn_agy_stream, AgyStreamEvent, ChatTargetMode, QuickChatAction};

impl AppState {
    pub(crate) fn open_quick_chat(&mut self, prefill: Option<&str>) {
        self.drain_quick_chat_and_agy();
        if prefill.is_none() && self.quick_chat.is_visible() {
            self.quick_chat.close();
            return;
        }
        let anchor = self.pet_anchor();
        self.quick_chat.open_near(anchor, &self.settings.language, &self.metrics, &self.settings, prefill);
    }

    pub(crate) fn toggle_focus_timer(&mut self, mins: u64) {
        if self.focus_until.take().is_some() {
            self.local_bubble = Some((
                "Đã tắt bộ đếm tập trung.".into(),
                Instant::now() + Duration::from_secs_f32(3.0),
            ));
            return;
        }
        let eff = mins.clamp(1, 180);
        self.focus_mins = eff;
        self.focus_until = Some(Instant::now() + Duration::from_secs(eff * 60));
        self.local_bubble = Some((
            format!("Bắt đầu tập trung {eff} phút cùng nhau nhé!"),
            Instant::now() + Duration::from_secs_f32(4.0),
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
                    let _ = if p.is_empty() { open_or_focus_gemini_app() } else { handoff_prompt_to_gemini(&p) };
                });
                self.quick_chat.push_message("assistant", "\nĐã chuyển sang Google Gemini App!");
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
            self.quick_chat.push_message("assistant", "\nChưa có ghi chú nào.");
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
                self.local_bubble = Some((bubble, Instant::now() + Duration::from_secs_f32(4.5)));
            }
            PetChatEvent::Error(err) => {
                self.quick_chat.finish_pet_reply(&err, false);
                let short: String = err.chars().take(70).collect();
                self.local_bubble = Some((
                    format!("Pet Chat lỗi: {short}"),
                    Instant::now() + Duration::from_secs_f32(4.5),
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
            PetChatRequest { rt_dir: self.rt_dir.clone(), pet_name, pinned_notes, history, prompt },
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
            QuickChatAction::SendPrompt { mode: ChatTargetMode::PetChat, prompt } => {
                self.send_pet_chat_prompt(prompt);
            }
            QuickChatAction::SendPrompt { mode: ChatTargetMode::AntigravityCode, prompt } => {
                self.handle_quick_chat_action(QuickChatAction::SendToAgy {
                    prompt,
                    conversation_id: String::new(),
                });
            }
            QuickChatAction::SendPrompt { mode: ChatTargetMode::GeminiApp, prompt } => {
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
                    prompt, conversation_id, self.metrics.cwd.clone(), self.agy_tx.clone(), self.hwnd, WM_AGY_EVENT,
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
                std::thread::spawn(move || { let _ = handoff_prompt_to_gemini(&prompt); });
                self.quick_chat
                    .push_message("assistant", "\nĐã copy prompt & mở Google Gemini App.");
            }
            QuickChatAction::LocalCommand { raw } => self.handle_local_chat_command(&raw),
            QuickChatAction::SaveLastNote(text) => {
                let clean = text.trim();
                if clean.is_empty() {
                    self.quick_chat.set_busy(false, "Chưa có nội dung để lưu ghi chú.");
                    return;
                }
                match self.assistant.add_note(clean) {
                    Ok(_) => {
                        self.quick_chat.set_busy(false, "✓ Đã lưu vào Ghi chú");
                        self.local_bubble = Some((
                            "Đã lưu ghi chú từ Quick Chat!".into(),
                            Instant::now() + Duration::from_secs_f32(3.0),
                        ));
                    }
                    Err(e) => self.quick_chat.set_busy(false, &format!("Lỗi lưu ghi chú: {e}")),
                }
            }
            QuickChatAction::PickAttachment => {
                let Some(clean) = read_clipboard_text().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
                    return;
                };
                if Path::new(&clean).exists() {
                    self.quick_chat.add_attachments(&[clean]);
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
