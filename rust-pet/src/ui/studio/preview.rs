use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::mpsc;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, PostMessageW, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
};

use crate::bridges::pet_chat::{
    clear_gemini_api_key, load_pet_chat_config, refresh_available_models, resolve_gemini_api_key,
    save_pet_chat_config, set_gemini_api_key, PetChatProvider,
};
use crate::core::assistant::now_epoch_f64;
use crate::core::persona::{PersonaArchetype, PersonaStore};
use crate::core::spine_import::import_custom_spine_folder;
use crate::engine::catalog::CatalogGroup;
use crate::engine::PetPlayer;
use crate::platform::gfx::{DibSurface, RectI};
use crate::core::desktop_control::semantic::handoff_prompt_to_gemini_opts;
use crate::platform::sys::{pick_folder_dialog, read_clipboard_text, write_clipboard_text};

use super::{StudioAction, StudioTab, StudioWindow, TIMER_PREVIEW, WM_APP_MODELS_READY};

use super::CatFilter;

impl StudioWindow {
    pub(in crate::ui::studio) fn preview_box_rect(insp: RectI, sc: crate::ui::theme::DpiScale) -> (RectI, i32) {
        let h = (insp.h - sc.dp(192)).clamp(sc.dp(188), sc.dp(374));
        let w = (insp.w - sc.dp(24)).max(sc.dp(120));
        (RectI::new(insp.x + sc.dp(12), insp.y + sc.dp(12), w, h), h)
    }

    pub(super) fn invalidate_preview_only(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let l = self.layouts().catalog;
        let (box_r, _) = Self::preview_box_rect(l.inspector, self.dpi_scale);
        let rc = RECT {
            left: box_r.x,
            top: box_r.y,
            right: box_r.x + box_r.w,
            bottom: box_r.y + box_r.h,
        };
        self.preview_dirty = true;
        unsafe { InvalidateRect(self.hwnd, &rc, 0) };
    }

    pub(super) fn inspect_current_pet(&mut self) {
        let cur_id = &self.settings.pet_id;
        if let Some(idx) = self
            .filtered_groups
            .iter()
            .position(|g| g.variants.iter().any(|v| &v.id == cur_id))
        {
            self.selected_group_idx = idx;
            self.selected_variant_id = cur_id.clone();
            self.ensure_preview_loaded();
        } else if let Some(first) = self.filtered_groups.first() {
            self.selected_group_idx = 0;
            self.selected_variant_id = first.variants.first().map(|v| v.id.clone()).unwrap_or_default();
            self.ensure_preview_loaded();
        }
    }

    /// Selects a variant (e.g. from "Gần đây") in the Catalog grid + Inspector, switching tabs/filters if needed.
    pub(super) fn select_pet_in_studio(&mut self, pid: &str) {
        self.settings.pet_id = pid.to_string();
        let in_filtered = self
            .filtered_groups
            .iter()
            .position(|g| g.variants.iter().any(|v| v.id == pid));
        let idx = if let Some(i) = in_filtered {
            Some(i)
        } else {
            let target_cat = self.catalog.as_ref().and_then(|c| {
                if c.operator_groups.iter().any(|g| g.variants.iter().any(|v| v.id == pid)) {
                    Some(CatFilter::Arknights)
                } else if c.boss_groups.iter().any(|g| g.variants.iter().any(|v| v.id == pid)) {
                    Some(CatFilter::Bosses)
                } else {
                    None
                }
            });
            if let Some(cf) = target_cat {
                self.cat_filter = cf;
                self.rarity_filter = 0;
                self.persona_filter = None;
                self.search_query.clear();
                self.clear_edit(self.edit_search);
                self.rebuild_filtered_groups();
                self.filtered_groups
                    .iter()
                    .position(|g| g.variants.iter().any(|v| v.id == pid))
            } else {
                None
            }
        };
        if let Some(i) = idx {
            self.selected_group_idx = i;
            self.selected_variant_id = pid.to_string();
            let l = self.layouts().catalog;
            let top_h = self.catalog_top_strip_height();
            let cards_area = crate::platform::gfx::RectI::new(
                l.grid_area.x,
                l.grid_area.y + top_h,
                l.grid_area.w,
                (l.grid_area.h - top_h).max(40),
            );
            let (cols, card_h, _, _) = self.catalog_grid_metrics(cards_area);
            let gap = self.dpi_scale.dp(10);
            let row_y = (i / cols) as i32 * (card_h + gap);
            if row_y < self.grid_scroll || row_y + card_h > self.grid_scroll + cards_area.h {
                self.grid_scroll = (row_y - gap).max(0);
            }
            self.flash_card_until = Some((i, std::time::Instant::now() + std::time::Duration::from_millis(550)));
            self.ensure_preview_loaded();
        }
        self.invalidate();
    }

    pub(super) fn rebuild_filtered_groups(&mut self) {
        let Some(cat) = &self.catalog else {
            self.filtered_groups.clear();
            return;
        };
        let favs: HashSet<&str> = self.settings.favorite_pets.iter().map(|s| s.as_str()).collect();
        let q = self.search_query.trim().to_ascii_lowercase();
        let all_it = || cat.operator_groups.iter().chain(cat.boss_groups.iter());
        let source: Vec<&CatalogGroup> = match self.cat_filter {
            CatFilter::Arknights => cat.operator_groups.iter().collect(),
            CatFilter::Bosses => cat.boss_groups.iter().collect(),
            CatFilter::Favorites => all_it()
                .filter(|g| g.variants.iter().any(|v| favs.contains(v.id.as_str())))
                .collect(),
            CatFilter::Ready => all_it().filter(|g| g.any_baked).collect(),
        };
        self.filtered_groups = filter_catalog_groups_with_persona(
            &source,
            &q,
            self.rarity_filter,
            self.persona_filter,
            &self.personas,
        );
        if self.selected_group_idx >= self.filtered_groups.len() {
            self.selected_group_idx = 0;
        }
        if let Some(g) = self.filtered_groups.get(self.selected_group_idx) {
            if !g.variants.iter().any(|v| v.id == self.selected_variant_id) {
                self.selected_variant_id = g.variants.first().map(|v| v.id.clone()).unwrap_or_default();
            }
        }
        self.grid_scroll = 0;
    }

    pub(in crate::ui::studio) fn ensure_preview_loaded_for(&mut self, id: &str) {
        let Some(cat) = &self.catalog else { return };
        let Some(v) = cat.by_id.get(id).cloned() else {
            self.preview_player = None;
            self.preview_key.clear();
            return;
        };
        if self.preview_key == v.id && self.preview_player.is_some() {
            return;
        }
        self.preview_key = v.id.clone();
        let p = PetPlayer::load_by_id(&v.id, &self.cache_root, &self.poses);
        self.preview_player = (!matches!(p, PetPlayer::None)).then_some(p);
        if self
            .preview_player
            .as_ref()
            .is_some_and(|pl| !pl.has_clip(self.preview_clip))
        {
            self.preview_clip = "idle";
        }
    }

    pub(super) fn ensure_preview_loaded(&mut self) {
        let id = self.selected_variant_id.clone();
        self.ensure_preview_loaded_for(&id);
    }

    pub(super) fn handle_select_group(&mut self, idx: usize) {
        let Some(g) = self.filtered_groups.get(idx) else { return };
        self.selected_group_idx = idx;
        self.hover_outfit_idx = None;
        self.selected_variant_id = g.variants.first().map(|v| v.id.clone()).unwrap_or_default();
        self.ensure_preview_loaded();
        self.invalidate();
    }

    pub(super) fn handle_import_spine(&mut self) {
        let title = self.tr(
            "Chọn thư mục Spine 3.8 (.atlas + .skel/.json + .png)",
            "Select Spine 3.8 folder (.atlas + .skel/.json + .png)",
            "选择 Spine 3.8 文件夹 (.atlas + .skel/.json + .png)",
        );
        let Some(folder) = pick_folder_dialog(&self.rig_data.display().to_string(), title) else {
            return;
        };
        let res = import_custom_spine_folder(&self.rig_data, &folder, "");
        if res.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
            let pid = res.get("petId").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let nm = res.get("name").and_then(|v| v.as_str()).unwrap_or("Custom").to_string();
            let _ = self.action_tx.send(StudioAction::CatalogReloaded);
            let _ = self.action_tx.send(StudioAction::SelectPet(pid, nm.clone()));
            let msg = match self.lang_code() {
                "en" => format!("Imported Spine: {nm}!"),
                "zh" => format!("已导入 Spine：{nm}！"),
                _ => format!("Đã import Spine: {nm}!"),
            };
            self.set_banner(msg, true);
        } else {
            let fallback = self.tr("Import thất bại", "Import failed", "导入失败");
            self.set_banner(res.get("error").and_then(|v| v.as_str()).unwrap_or(fallback), false);
        }
    }

    pub(super) fn handle_preview_timer(&mut self, wparam: WPARAM) {
        if wparam != TIMER_PREVIEW || !self.visible {
            return;
        }
        let now = std::time::Instant::now();
        let mut need_full = false;
        let mut need_preview = false;
        if self.flash_card_until.is_some_and(|(_, until)| now >= until) {
            self.flash_card_until = None;
            need_full = true;
        }
        if self.inspector_reaction_msg.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.inspector_reaction_msg = None;
            need_preview = true;
        }
        if !self.inspector_particles.is_empty() {
            for p in &mut self.inspector_particles {
                p.y -= 0.75;
                p.alpha -= 0.025;
            }
            self.inspector_particles.retain(|p| p.alpha > 0.02);
            need_preview = true;
        }
        if self.poll_sys_tab_events() {
            need_full = true;
        }
        if need_full {
            self.invalidate();
        }
        if self.tab == StudioTab::Catalog
            && (self.preview_player.is_some() || need_preview)
            && !self.has_active_overlay_popover()
        {
            self.invalidate_preview_only();
        } else if matches!(self.tab, StudioTab::Assistant | StudioTab::Mcp | StudioTab::Workspaces) {
            self.assist_tick = self.assist_tick.wrapping_add(1);
            if self.assist_tick.is_multiple_of(16) {
                let fp = self.compute_assist_ui_fp();
                if fp != self.last_assist_fp {
                    self.last_assist_fp = fp;
                    self.invalidate();
                }
            }
        }
    }

    pub(super) fn toggle_maximize(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            if !self.maximized {
                GetWindowRect(self.hwnd, &mut self.restore_rc);
                let hmon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                    let w = mi.rcWork;
                    self.maximized = true;
                    SetWindowPos(
                        self.hwnd,
                        std::ptr::null_mut(),
                        w.left,
                        w.top,
                        (w.right - w.left).max(860),
                        (w.bottom - w.top).max(580),
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
            } else {
                self.maximized = false;
                let r = self.restore_rc;
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    r.left,
                    r.top,
                    (r.right - r.left).max(860),
                    (r.bottom - r.top).max(580),
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        }
    }

    pub(super) fn ensure_surface_buffers(&mut self) {
        let w = self.win_w.max(640);
        let h = self.win_h.max(480);
        self.win_w = w;
        self.win_h = h;
        let (bw, bh) = self.layout_cache.ensure_buf_size(w, h);
        let need_len = (bw as usize) * (bh as usize) * 4;
        if self.surf.w <= 0 || self.surf.h <= 0 || self.surf.w != bw || self.surf.h != bh {
            self.surf = DibSurface::new(bw, bh);
        }
        if self.canvas.len() != need_len {
            self.canvas.resize(need_len, 0);
        }
    }

    pub(super) fn ensure_exact_surface_buffers(&mut self) {
        self.layout_cache.reset_buf_size();
        self.ensure_surface_buffers();
    }

    pub(super) fn resize_buffers(&mut self, w: i32, h: i32) {
        let (nw, nh) = (w.max(640), h.max(480));
        if nw == self.win_w && nh == self.win_h && self.surf.w >= nw && self.surf.h >= nh {
            return;
        }
        self.win_w = nw;
        self.win_h = nh;
        self.layout_cache.grow_buf_stepped(nw, nh);
        self.has_full_frame = false;
        if self.visible {
            self.ensure_surface_buffers();
        }
        self.sync_child_edits();
        self.invalidate();
    }

    pub(in crate::ui::studio) fn shrink_buffers_if_excess(&mut self) {
        if self.layout_cache.shrink_buf_if_excess(self.win_w, self.win_h) {
            self.has_full_frame = false;
            if self.visible {
                self.ensure_surface_buffers();
            }
            self.invalidate();
        }
    }

    pub(in crate::ui::studio) fn invalidate_rect_tracked(&mut self, r: RectI) {
        if !self.has_full_frame || r.w <= 0 || r.h <= 0 {
            self.invalidate();
            return;
        }
        let pad = self.dpi_scale.dp(4).max(4);
        let left = (r.x - pad).max(0);
        let top = (r.y - pad).max(0);
        let right = (r.x + r.w + pad).min(self.win_w.max(1));
        let bottom = (r.y + r.h + pad).min(self.win_h.max(1));
        let padded = RectI::new(left, top, (right - left).max(0), (bottom - top).max(0));
        if !self.full_dirty {
            self.layout_cache.add_dirty_rect(padded);
        }
        if !self.hwnd.is_null() {
            let wr = RECT { left, top, right, bottom };
            unsafe { InvalidateRect(self.hwnd, &wr, 0) };
        }
    }

    pub(super) fn trigger_check_pet_chat_models(&mut self) {
        if self.checking_pet_chat_models {
            return;
        }
        let rt_dir = self.assistant.rt_dir();
        let cfg = load_pet_chat_config(&rt_dir);
        if cfg.provider == PetChatProvider::GeminiApi && resolve_gemini_api_key(&cfg).is_none() {
            self.set_banner(self.tr("Vui lòng dán Gemini API Key trước khi kiểm tra model.", "Please paste your Gemini API Key before checking models.", "请先粘贴 Gemini API 密钥再检测模型。"), false);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pet_chat_models_rx = Some(rx);
        self.checking_pet_chat_models = true;
        let hwnd_raw = self.hwnd as usize;
        self.set_banner(self.tr("Đang kiểm tra danh sách model khả dụng...", "Checking available models...", "正在检测可用模型列表..."), true);
        std::thread::spawn(move || {
            let res = refresh_available_models(&rt_dir);
            let _ = tx.send(res);
            if hwnd_raw != 0 {
                unsafe { PostMessageW(hwnd_raw as HWND, WM_APP_MODELS_READY, 0, 0); }
            }
        });
    }

    pub(super) fn handle_models_ready(&mut self) {
        self.checking_pet_chat_models = false;
        let Some(rx) = self.pet_chat_models_rx.take() else {
            self.invalidate();
            return;
        };
        match rx.try_recv() {
            Ok(Ok((provider, models))) => {
                let pname = match provider {
                    PetChatProvider::GeminiApi => "Gemini API",
                    PetChatProvider::Ollama => "Ollama Local",
                };
                let picked = models.first().map(String::as_str).unwrap_or("");
                let msg = match self.lang_code() {
                    "en" => format!("{pname}: found {} models (selected: {picked})", models.len()),
                    "zh" => format!("{pname}: 找到 {} 个模型（当前: {picked}）", models.len()),
                    _ => format!("{pname}: tìm thấy {} model (đang chọn: {picked})", models.len()),
                };
                self.set_banner(msg, true);
            }
            Ok(Err(err)) => self.set_banner(err, false),
            Err(_) => self.invalidate(),
        }
    }

    pub(super) fn handle_set_pet_chat_provider(&mut self, provider: PetChatProvider) {
        let rt_dir = self.assistant.rt_dir();
        let mut cfg = load_pet_chat_config(&rt_dir);
        cfg.provider = provider;
        if save_pet_chat_config(&rt_dir, &cfg) {
            let label = match provider {
                PetChatProvider::GeminiApi => "Gemini API",
                PetChatProvider::Ollama => "Ollama Local",
            };
            self.set_banner(format!("Pet Chat Backend: {label}"), true);
            let need_check = match provider {
                PetChatProvider::GeminiApi => resolve_gemini_api_key(&cfg).is_some() && cfg.gemini_models.is_empty(),
                PetChatProvider::Ollama => cfg.ollama_models.is_empty(),
            };
            if need_check {
                self.trigger_check_pet_chat_models();
            }
        } else {
            self.set_banner(self.tr("Không thể lưu cấu hình Pet Chat.", "Failed to save Pet Chat settings.", "无法保存 Pet Chat 配置。"), false);
        }
    }

    pub(super) fn handle_paste_pet_chat_key(&mut self) {
        let Some(txt) = read_clipboard_text() else {
            self.set_banner(self.tr("Clipboard trống hoặc không có văn bản.", "Clipboard is empty or has no text.", "剪贴板为空或无文本。"), false);
            return;
        };
        let rt_dir = self.assistant.rt_dir();
        match set_gemini_api_key(&rt_dir, &txt) {
            Ok(_) => {
                self.set_banner(self.tr("Đã lưu API Key! Đang kiểm tra các model khả dụng...", "Saved API Key! Checking available models...", "已保存 API 密钥！正在检测可用模型..."), true);
                self.trigger_check_pet_chat_models();
            }
            Err(err) => self.set_banner(err, false),
        }
    }

    pub(super) fn handle_clear_pet_chat_key(&mut self) {
        let rt_dir = self.assistant.rt_dir();
        if clear_gemini_api_key(&rt_dir) {
            self.set_banner(self.tr("Đã xóa Gemini API Key đã lưu.", "Cleared saved Gemini API Key.", "已清除保存的 Gemini API 密钥。"), true);
        } else {
            self.set_banner(self.tr("Không thể xóa Gemini API Key.", "Failed to clear Gemini API Key.", "无法清除 Gemini API 密钥。"), false);
        }
    }

    pub(super) fn handle_toggle_pet_chat_notes(&mut self) {
        let rt_dir = self.assistant.rt_dir();
        let mut cfg = load_pet_chat_config(&rt_dir);
        cfg.include_notes = !cfg.include_notes;
        if save_pet_chat_config(&rt_dir, &cfg) {
            self.invalidate();
        } else {
            self.set_banner(self.tr("Không thể lưu cấu hình Pet Chat.", "Failed to save Pet Chat settings.", "无法保存 Pet Chat 配置。"), false);
        }
    }

    pub(super) fn handle_gemini_handoff(&mut self) {
        let txt = self.read_edit(self.edit_gemini);
        if txt.is_empty() {
            return;
        }
        let (ok, detail) =
            handoff_prompt_to_gemini_opts(&txt, self.settings.gemini_auto_paste, self.settings.gemini_auto_submit);
        if ok {
            self.clear_edit(self.edit_gemini);
            let pasted = self.settings.gemini_auto_paste && !detail.starts_with("NOT_PASTED");
            let msg = if pasted {
                self.tr("Đã dán thẳng sang Gemini!", "Pasted straight into Gemini!", "已直接粘贴到 Gemini！")
            } else if self.settings.gemini_auto_paste {
                self.tr("Chưa dán được — đã copy vào clipboard, nhấn Ctrl+V trong Gemini!", "Couldn't paste — copied to clipboard, press Ctrl+V in Gemini!", "无法自动粘贴 — 已复制到剪贴板，请在 Gemini 中按 Ctrl+V！")
            } else {
                self.tr("Đã copy câu hỏi & mở Gemini App — nhấn Ctrl+V!", "Copied prompt & opened Gemini App — press Ctrl+V!", "已复制问题并打开 Gemini App — 请按 Ctrl+V！")
            };
            self.set_banner(msg, pasted || !self.settings.gemini_auto_paste);
        } else {
            self.set_banner(self.tr("Không tìm thấy Google Gemini App.", "Google Gemini App not found.", "未找到 Google Gemini App。"), false);
        }
    }

    pub(super) fn handle_add_note(&mut self) {
        let txt = self.read_edit(self.edit_note);
        if !txt.is_empty() && self.assistant.add_note(&txt).is_ok() {
            self.clear_edit(self.edit_note);
            self.set_banner(self.tr("Đã lưu ghi chú!", "Saved note!", "已保存笔记！"), true);
        }
    }

    pub(super) fn handle_add_reminder(&mut self) {
        let txt = self.read_edit(self.edit_note);
        if txt.is_empty() {
            return;
        }
        if self.assistant.add_reminder_from_spec(&txt).is_ok() {
            self.clear_edit(self.edit_note);
            self.set_banner(self.tr("Đã đặt nhắc nhở!", "Reminder set!", "已设置提醒！"), true);
        } else if self.assistant.add_reminder(&txt, now_epoch_f64() + 900.0).is_ok() {
            self.clear_edit(self.edit_note);
            self.set_banner(self.tr("Đã hẹn nhắc sau 15 phút!", "Reminder set for 15 minutes!", "已设置 15 分钟后提醒！"), true);
        }
    }

    pub(super) fn handle_copy_bridge_task(&mut self, id: &str) {
        let Some(task) = self.assistant.list_bridge_tasks(None, None, 50).into_iter().find(|t| t.id == id) else {
            return;
        };
        let mut text = format!("[Bridge Task {}] ({} -> {})\nTitle: {}\n", task.id, task.from, task.to, task.title);
        if !task.cwd.is_empty() {
            text.push_str(&format!("CWD: {}\n", task.cwd));
        }
        if !task.conv_id.is_empty() {
            text.push_str(&format!("ConvID: {}\n", task.conv_id));
        }
        text.push_str(&format!(
            "\n{}\n\n---\nKhi trả lời xong, gọi MCP tool: bridge_reply_task(id=\"{}\", reply=\"...\")",
            task.body, task.id
        ));
        if write_clipboard_text(&text) {
            self.set_banner(self.tr("Đã copy Bridge Task cho Gemini Web!", "Copied Bridge Task for Gemini Web!", "已复制 Bridge 任务到剪贴板！"), true);
        }
    }
}

#[cfg(test)]
pub(super) fn filter_catalog_groups(
    source: &[&CatalogGroup],
    query_lc: &str,
    rarity: i32,
) -> Vec<CatalogGroup> {
    source
        .iter()
        .filter(|g| {
            (rarity <= 0 || ((rarity == 3 && g.rarity <= 3) || (rarity != 3 && g.rarity == rarity)))
                && (query_lc.is_empty() || g.search_text.contains(query_lc))
        })
        .map(|g| (*g).clone())
        .collect()
}

pub(super) fn filter_catalog_groups_with_persona(
    source: &[&CatalogGroup],
    query_lc: &str,
    rarity: i32,
    persona: Option<PersonaArchetype>,
    personas: &PersonaStore,
) -> Vec<CatalogGroup> {
    source
        .iter()
        .filter(|g| {
            let rarity_ok =
                rarity <= 0 || ((rarity == 3 && g.rarity <= 3) || (rarity != 3 && g.rarity == rarity));
            let query_ok = query_lc.is_empty() || g.search_text.contains(query_lc);
            let persona_ok = match persona {
                None => true,
                Some(arch) => {
                    let resolved = if let Some(v0) = g.variants.first() {
                        personas.resolve(&v0.id, &v0.name, &g.series, g.rarity)
                    } else {
                        personas.resolve(&g.group_id, &g.name, &g.series, g.rarity)
                    };
                    resolved.archetype == arch
                }
            };
            rarity_ok && query_ok && persona_ok
        })
        .map(|g| (*g).clone())
        .collect()
}

impl StudioWindow {
    pub(in crate::ui::studio) fn compute_assist_ui_fp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.mcp.is_running().hash(&mut h);
        self.mcp.status_seq().hash(&mut h);
        crate::core::diagnostic_seq().hash(&mut h);
        self.assistant.oauth_connected_count().hash(&mut h);
        let ws = self.assistant.active_workspace();
        ws.as_ref().map(|w| w.id.as_str()).unwrap_or("").hash(&mut h);
        ws.as_ref().map(|w| (w.allow_workspace_write, w.allow_workspace_shell)).hash(&mut h);
        let now = Instant::now();
        let toast_alive = self.overlay.toasts.iter().any(|t| now < t.expires_at);
        toast_alive.hash(&mut h);
        self.desktop_ctl
            .as_ref()
            .map(|c| {
                let s = c.status();
                (s.state as u8, s.remote_enabled, s.actions_done)
            })
            .hash(&mut h);
        h.finish()
    }
    pub(in crate::ui::studio) fn active_swarm_workers(&self) -> Vec<(String, String, String)> {
        merge_active_swarm_workers(&self.metrics)
    }
}

pub(in crate::ui::studio) fn merge_active_swarm_workers(metrics: &super::SnapshotMetrics) -> Vec<(String, String, String)> {
    let mut out = Vec::with_capacity(metrics.active_swarms.len() + metrics.active_agents.len());
    let mut seen = HashSet::new();
    for (id, lbl, st) in &metrics.active_swarms {
        if seen.insert(id.clone()) {
            out.push((id.clone(), lbl.clone(), st.clone()));
        }
    }
    for ag in &metrics.active_agents {
        if ag.is_subagent
            && matches!(
                ag.status.as_str(),
                "thinking" | "coding" | "running" | "waiting" | "working"
            )
            && seen.insert(ag.id.clone())
        {
            let lbl = if ag.title.trim().is_empty() {
                ag.id.clone()
            } else {
                ag.title.clone()
            };
            out.push((ag.id.clone(), lbl, ag.status.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::catalog::CatalogVariant;

    #[test]
    fn test_filter_catalog_groups_with_persona_filter() {
        let g_boss = CatalogGroup {
            group_id: "b1".into(),
            series: "ark-boss".into(),
            name: "Patriot".into(),
            rarity: 6,
            is_custom: false,
            any_baked: true,
            search_text: "patriot boss".into(),
            variants: vec![std::sync::Arc::new(CatalogVariant {
                id: "ark:enemy_1506_patriot".into(),
                ark_key: "enemy_1506_patriot".into(),
                safe_key: "enemy_1506_patriot".into(),
                kind: "boss".into(),
                series: "ark-boss".into(),
                name: "Patriot".into(),
                skin_label: "Default".into(),
                rarity: 6,
                is_default: true,
                is_custom: false,
                is_baked: true,
                has_thumb: false,
                avatar_path: None,
                portrait_path: None,
                search_text: "patriot".into(),
            })],
        };
        let g_op = CatalogGroup {
            group_id: "o1".into(),
            series: "arknights".into(),
            name: "SilverAsh".into(),
            rarity: 6,
            is_custom: false,
            any_baked: true,
            search_text: "silverash".into(),
            variants: vec![],
        };
        let personas = PersonaStore::empty();
        let src = vec![&g_boss, &g_op];
        assert_eq!(
            filter_catalog_groups_with_persona(&src, "", 0, None, &personas).len(),
            2
        );
        let bosses = filter_catalog_groups_with_persona(
            &src,
            "",
            0,
            Some(PersonaArchetype::BossImposing),
            &personas,
        );
        assert_eq!(bosses.len(), 1);
        assert_eq!(bosses[0].name, "Patriot");
    }
}

#[cfg(test)]
mod studio_filter_tests {
    use super::*;

    #[test]
    fn test_filter_catalog_groups_rarity_and_search() {
        let g1 = CatalogGroup { group_id: "g1".into(), series: "arknights".into(), name: "Ceobe".into(), rarity: 6, is_custom: false, any_baked: true, search_text: "ceobe honey biscuit 6".into(), variants: vec![] };
        let g2 = CatalogGroup { group_id: "g2".into(), series: "arknights".into(), name: "Fang".into(), rarity: 3, is_custom: false, any_baked: true, search_text: "fang 3".into(), variants: vec![] };
        let src = vec![&g1, &g2];
        assert_eq!(filter_catalog_groups(&src, "", 0).len(), 2);
        assert_eq!(filter_catalog_groups(&src, "ceobe", 6).len(), 1);
        assert_eq!(filter_catalog_groups(&src, "", 3).len(), 1);
        assert_eq!(filter_catalog_groups(&src, "ceobe", 3).len(), 0);
    }
}
