use crate::core::settings::{ChatFeedMsg, PetSettings, SnapshotMetrics};
use crate::platform::sys::{discover_skills, write_clipboard_text};

use super::{ChatTargetMode, QuickChatAction, QuickChatWindow};

impl QuickChatWindow {
    pub fn sync_snapshot(&mut self, snap: &SnapshotMetrics, _settings: &PetSettings, lang: &str) {
        let new_lang = if lang.is_empty() { "vi" } else { lang };
        let lang_changed = self.lang != new_lang;
        self.lang = new_lang.to_string();
        if lang_changed && !self.busy {
            self.status_text = self.idle_status_for(self.mode).to_string();
        }
        if !snap.cwd.is_empty() && snap.cwd != self.cwd {
            self.cwd = snap.cwd.clone();
            self.skills = discover_skills(&self.cwd);
        }
        if !snap.recent_conversations.is_empty() {
            self.recent_conversations = snap.recent_conversations.clone();
        }
        let live_id = if !snap.active_conv_id.is_empty() {
            snap.active_conv_id.clone()
        } else {
            snap.recent_conversations.first().map(|c| c.id.clone()).unwrap_or_default()
        };
        if !live_id.is_empty() {
            self.active_conv_id = live_id;
        }
        let sel = self.selected_conv_id.as_str();
        if sel != "__auto__" && sel != "__new__" && !self.recent_conversations.iter().any(|c| c.id == sel) {
            self.selected_conv_id = "__auto__".to_string();
        }
        if !self.busy
            && self.mode == ChatTargetMode::AntigravityCode
            && !self.has_local_feed
            && !snap.recent_messages.is_empty()
        {
            self.agy_messages = snap.recent_messages.clone();
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn active_messages(&self) -> &[ChatFeedMsg] {
        if self.mode == ChatTargetMode::PetChat {
            &self.pet_messages
        } else {
            &self.agy_messages
        }
    }

    pub(super) fn push_to_feed(feed: &mut Vec<ChatFeedMsg>, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if let Some(last) = feed.last_mut() {
            if last.role == role && role == "assistant" {
                last.text.push_str(text);
                return;
            }
        }
        feed.push(ChatFeedMsg {
            role: role.to_string(),
            text: text.to_string(),
            ts: 0.0,
        });
        if feed.len() > 24 {
            let excess = feed.len() - 24;
            feed.drain(0..excess);
        }
    }

    pub(super) fn should_flush_stream_repaint(elapsed_ms: Option<u128>, force_flush: bool) -> bool {
        force_flush || elapsed_ms.is_none_or(|ms| ms >= 24)
    }

    fn repaint_stream_paced(&mut self, force_flush: bool) {
        if !self.visible {
            return;
        }
        let now = std::time::Instant::now();
        let elapsed_ms = self.last_stream_paint.map(|t| now.duration_since(t).as_millis());
        if Self::should_flush_stream_repaint(elapsed_ms, force_flush) {
            self.last_stream_paint = Some(now);
            self.layout_and_repaint();
        }
    }

    pub fn push_message(&mut self, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let is_pet = self.mode == ChatTargetMode::PetChat;
        Self::push_to_feed(
            if is_pet { &mut self.pet_messages } else { &mut self.agy_messages },
            role,
            text,
        );
        let force_flush = role != "assistant" || !self.busy;
        self.repaint_stream_paced(force_flush);
    }

    pub fn push_agy_message(&mut self, role: &str, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        Self::push_to_feed(&mut self.agy_messages, role, text);
        let force_flush = role != "assistant" || !self.busy;
        self.repaint_stream_paced(force_flush);
    }

    pub(super) fn tr(&self, vi: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        crate::core::i18n::tr(&self.lang, vi, en, zh)
    }

    pub(super) fn idle_status_for(&self, mode: ChatTargetMode) -> &'static str {
        match mode {
            ChatTargetMode::PetChat => self.tr(
                "Trả lời trực tiếp · Gõ / để dùng lệnh",
                "Direct reply · Type / for commands",
                "直接回复 · 输入 / 查看命令",
            ),
            ChatTargetMode::AntigravityCode => self.tr(
                "Enter để gửi · Shift+Enter xuống dòng",
                "Enter to send · Shift+Enter newline",
                "Enter 发送 · Shift+Enter 换行",
            ),
        }
    }

    pub fn begin_pet_reply(&mut self, model_label: &str) {
        self.busy = true;
        self.pet_pending_reply = true;
        self.status_text = match crate::core::i18n::I18nStore::normalize_lang(&self.lang) {
            "en" => format!("Asking Pet Chat ({model_label})..."),
            "zh" => format!("正在询问 Pet Chat ({model_label})..."),
            _ => format!("Đang hỏi Pet Chat ({model_label})..."),
        };
        self.pet_messages.push(ChatFeedMsg {
            role: "assistant".to_string(),
            text: self.tr("Đang nghĩ…", "Thinking…", "思考中…").to_string(),
            ts: 0.0,
        });
        if self.pet_messages.len() > 24 {
            let excess = self.pet_messages.len() - 24;
            self.pet_messages.drain(0..excess);
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn finish_pet_reply(&mut self, text: &str, ok: bool) {
        self.busy = false;
        self.status_text = if ok {
            self.idle_status_for(ChatTargetMode::PetChat)
        } else {
            self.tr("Pet Chat chưa sẵn sàng", "Pet Chat not ready", "Pet Chat 尚未就绪")
        }
        .to_string();
        if self.pet_pending_reply {
            self.pet_pending_reply = false;
            if let Some(last) = self.pet_messages.last_mut() {
                if last.role == "assistant" {
                    last.text = text.to_string();
                    if self.visible {
                        self.layout_and_repaint();
                    }
                    return;
                }
            }
        }
        self.pet_messages.push(ChatFeedMsg {
            role: "assistant".to_string(),
            text: text.to_string(),
            ts: 0.0,
        });
        if self.pet_messages.len() > 24 {
            let excess = self.pet_messages.len() - 24;
            self.pet_messages.drain(0..excess);
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn pet_history_turns(&self) -> Vec<crate::bridges::pet_chat::PetChatTurn> {
        let len = if self.pet_messages.last().is_some_and(|m| m.role == "user") {
            self.pet_messages.len().saturating_sub(1)
        } else {
            self.pet_messages.len()
        };
        self.pet_messages[..len]
            .iter()
            .filter(|m| !m.text.trim().is_empty())
            .map(|m| crate::bridges::pet_chat::PetChatTurn {
                from_user: m.role == "user",
                text: m.text.clone(),
            })
            .collect()
    }

    pub fn clear_active_feed(&mut self) {
        if self.mode == ChatTargetMode::PetChat {
            self.pet_messages.clear();
            self.pet_pending_reply = false;
        } else {
            self.agy_messages.clear();
            self.has_local_feed = false;
        }
        self.feed_scroll = 0;
        self.status_text = self.tr("✓ Đã xóa hội thoại hiện tại", "✓ Cleared current conversation", "✓ 已清空当前对话").to_string();
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn switch_mode(&mut self, mode: ChatTargetMode) {
        self.mode = mode;
        self.mode_user_locked = true;
        self.feed_scroll = 0;
        if !self.busy {
            self.status_text = self.idle_status_for(mode).to_string();
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn set_busy(&mut self, busy: bool, status_text: &str) {
        self.busy = busy;
        if !status_text.is_empty() {
            self.status_text = status_text.to_string();
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub fn add_attachments(&mut self, paths: &[String]) {
        for p in paths {
            let clean = p.trim();
            if !clean.is_empty()
                && !self.attached_files.iter().any(|x| x == clean)
                && self.attached_files.len() < 5
            {
                self.attached_files.push(clean.to_string());
            }
        }
        if self.visible {
            self.layout_and_repaint();
        }
    }

    pub(super) fn copy_last_reply(&mut self) {
        let Some(last) = self.active_messages().iter().rev().find(|m| m.role != "user") else {
            return;
        };
        let text = last.text.clone();
        if write_clipboard_text(&text) {
            self.status_text = self.tr("✓ Đã copy trả lời gần nhất", "✓ Copied last reply", "✓ 已复制最新回复").to_string();
            self.layout_and_repaint();
        }
    }

    pub(super) fn emit_save_last_note(&mut self) {
        let reply = self
            .active_messages()
            .iter()
            .rev()
            .find(|m| m.role != "user" && !m.text.trim().is_empty())
            .map(|m| m.text.trim().to_string());
        let text = reply.unwrap_or_else(|| self.get_edit_text().trim().to_string());
        self.actions.push_back(QuickChatAction::SaveLastNote(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_stream_repaint_pacing_and_force_flush() {
        assert!(QuickChatWindow::should_flush_stream_repaint(None, false));
        assert!(!QuickChatWindow::should_flush_stream_repaint(Some(8), false));
        assert!(QuickChatWindow::should_flush_stream_repaint(Some(24), false));
        assert!(QuickChatWindow::should_flush_stream_repaint(Some(0), true));
    }

    #[test]
    fn test_sync_snapshot_respects_has_local_feed() {
        let mut win = QuickChatWindow::new(std::ptr::null_mut(), std::ptr::null_mut());
        win.mode = ChatTargetMode::AntigravityCode;
        win.mode_user_locked = true;
        win.has_local_feed = true;
        win.push_message("assistant", "Timer started 25m");

        let mut snap = SnapshotMetrics::default();
        snap.recent_messages.push(ChatFeedMsg {
            role: "user".to_string(),
            text: "from antigravity".to_string(),
            ts: 1.0,
        });

        win.sync_snapshot(&snap, &PetSettings::default(), "vi");
        assert_eq!(win.agy_messages.len(), 1);
        assert_eq!(win.agy_messages[0].text, "Timer started 25m");

        win.has_local_feed = false;
        win.sync_snapshot(&snap, &PetSettings::default(), "vi");
        assert_eq!(win.agy_messages.len(), 1);
        assert_eq!(win.agy_messages[0].text, "from antigravity");
        assert!(win.pet_messages.is_empty());
    }

    #[test]
    fn test_mode_buffers_isolated_and_clear_only_active() {
        let mut win = QuickChatWindow::new(std::ptr::null_mut(), std::ptr::null_mut());
        assert_eq!(win.mode, ChatTargetMode::PetChat);

        win.push_message("user", "Chào pet");
        win.begin_pet_reply("gemini-2.5-flash");
        win.finish_pet_reply("Chào bạn!", true);
        assert_eq!(win.pet_messages.len(), 2);
        assert!(win.agy_messages.is_empty());

        win.switch_mode(ChatTargetMode::AntigravityCode);
        win.push_message("user", "fix cargo clippy");
        win.push_agy_message("assistant", "Đã sửa xong.");
        assert_eq!(win.agy_messages.len(), 2);
        assert_eq!(win.pet_messages.len(), 2);

        assert_eq!(win.active_messages().len(), 2);
        win.clear_active_feed();
        assert!(win.agy_messages.is_empty());
        assert_eq!(win.pet_messages.len(), 2);

        win.switch_mode(ChatTargetMode::PetChat);
        assert_eq!(win.active_messages().len(), 2);
        assert_eq!(win.pet_history_turns().len(), 2);
    }
}
