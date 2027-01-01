//! Split helpers for System tab background event polling & cache/temp selection totals.

use crate::ui::studio::StudioWindow;

use super::CONFIRM_KILL_TIMEOUT_SECS;

impl StudioWindow {
    pub(in crate::ui::studio) fn poll_sys_tab_events(&mut self) -> bool {
        let mut changed = false;

        if self
            .sys_tab
            .confirm_kill_exe
            .as_ref()
            .is_some_and(|(_, armed_at)| armed_at.elapsed().as_secs() >= CONFIRM_KILL_TIMEOUT_SECS)
        {
            self.sys_tab.confirm_kill_exe = None;
            changed = true;
        }

        let batch = self.sys_tab.drain_async();
        if batch.scan_updated {
            changed = true;
        }

        if let Some(rep) = batch.flush_report {
            let msg = if rep.cancelled {
                self.tr("Đã hủy cấp quyền UAC.", "UAC elevation cancelled.", "已取消 UAC 授权。")
                    .to_string()
            } else if rep.ok {
                let freed = rep.after_avail_mb.saturating_sub(rep.before_avail_mb) as f64 / 1024.0;
                let avail = rep.after_avail_mb as f64 / 1024.0;
                match self.lang_code() {
                    "en" => format!("Freed +{freed:.1} GB · Avail {avail:.1} GB"),
                    "zh" => format!("已释放 +{freed:.1} GB · 可用 {avail:.1} GB"),
                    _ => format!("Đã giải phóng +{freed:.1} GB · Trống {avail:.1} GB"),
                }
            } else {
                rep.error.unwrap_or_else(|| "Flush error".into())
            };
            self.set_banner(msg, rep.ok || rep.cancelled);
            self.sys_tab.request_refresh(true);
            changed = true;
        }

        if let Some(prev) = batch.temp_preview {
            let mb = prev.total_bytes as f64 / (1024.0 * 1024.0);
            let msg = match self.lang_code() {
                "en" => format!(
                    "Dry-Run: {} files, {} dirs ({mb:.1} MB > 24h)",
                    prev.file_count, prev.dir_count
                ),
                "zh" => format!(
                    "预扫结果: {} 文件, {} 目录 ({mb:.1} MB > 24h)",
                    prev.file_count, prev.dir_count
                ),
                _ => format!(
                    "Quét thử: {} file, {} thư mục ({mb:.1} MB > 24h)",
                    prev.file_count, prev.dir_count
                ),
            };
            self.sys_tab.selected_temp_cats = [true, true, true];
            self.recompute_temp_totals(&prev);
            self.sys_tab.temp_preview = Some(prev);
            self.set_banner(msg, true);
            changed = true;
        }

        if let Some(rep) = batch.temp_report {
            let mb = rep.freed_bytes as f64 / (1024.0 * 1024.0);
            let msg = match self.lang_code() {
                "en" => format!(
                    "Cleaned {} files, {} dirs · freed {mb:.1} MB (skipped {})",
                    rep.removed_files, rep.removed_dirs, rep.skipped_locked
                ),
                "zh" => format!(
                    "已清理 {} 文件, {} 目录 · 释放 {mb:.1} MB (跳过 {})",
                    rep.removed_files, rep.removed_dirs, rep.skipped_locked
                ),
                _ => format!(
                    "Đã dọn {} file, {} thư mục · trống thêm {mb:.1} MB (bỏ qua {})",
                    rep.removed_files, rep.removed_dirs, rep.skipped_locked
                ),
            };
            self.sys_tab.last_temp_report = Some(rep);
            self.sys_tab.temp_preview = None;
            self.reset_temp_totals();
            self.set_banner(msg, true);
            changed = true;
        }

        if let Some(prev) = batch.app_cache_preview {
            let mb = prev.total_bytes as f64 / (1024.0 * 1024.0);
            let msg = match self.lang_code() {
                "en" => format!(
                    "App Cache Dry-Run: {} apps, {} files ({mb:.1} MB)",
                    prev.groups.len(), prev.file_count
                ),
                "zh" => format!(
                    "应用缓存预扫: {} 个应用, {} 文件 ({mb:.1} MB)",
                    prev.groups.len(), prev.file_count
                ),
                _ => format!(
                    "Quét thử App Cache: {} ứng dụng, {} file ({mb:.1} MB)",
                    prev.groups.len(), prev.file_count
                ),
            };
            self.sys_tab.selected_app_caches = prev
                .groups
                .iter()
                .map(|g| g.app_name.clone())
                .collect();
            self.recompute_app_cache_totals(&prev);
            self.sys_tab.app_cache_preview = Some(prev);
            self.set_banner(msg, true);
            changed = true;
        }

        if let Some(rep) = batch.app_cache_report {
            let mb = rep.freed_bytes as f64 / (1024.0 * 1024.0);
            let msg = match self.lang_code() {
                "en" => format!(
                    "App Cache cleaned: {} files · freed {mb:.1} MB (skipped {})",
                    rep.removed_files, rep.skipped_locked
                ),
                "zh" => format!(
                    "应用缓存已清理: {} 文件 · 释放 {mb:.1} MB (跳过 {})",
                    rep.removed_files, rep.skipped_locked
                ),
                _ => format!(
                    "Đã dọn App Cache: {} file · trống thêm {mb:.1} MB (bỏ qua {})",
                    rep.removed_files, rep.skipped_locked
                ),
            };
            self.sys_tab.last_app_cache_report = Some(rep);
            self.sys_tab.app_cache_preview = None;
            self.reset_app_cache_totals();
            self.set_banner(msg, true);
            changed = true;
        }

        changed
    }


    pub(super) fn reset_app_cache_totals(&mut self) {
        self.sys_tab.app_sel_count = 0;
        self.sys_tab.app_sel_bytes = 0;
    }

    pub(super) fn recompute_app_cache_totals(&mut self, prev: &crate::platform::sys::cleanup::AppCachePreview) {
        let mut count = 0usize;
        let mut bytes = 0u64;
        for g in &prev.groups {
            if self.sys_tab.selected_app_caches.contains(&g.app_name) {
                count += 1;
                bytes = bytes.saturating_add(g.bytes);
            }
        }
        self.sys_tab.app_sel_count = count;
        self.sys_tab.app_sel_bytes = bytes;
    }

    pub(super) fn toggle_app_cache_totals(&mut self, bytes: u64, now_selected: bool) {
        if now_selected {
            self.sys_tab.app_sel_count = self.sys_tab.app_sel_count.saturating_add(1);
            self.sys_tab.app_sel_bytes = self.sys_tab.app_sel_bytes.saturating_add(bytes);
        } else {
            self.sys_tab.app_sel_count = self.sys_tab.app_sel_count.saturating_sub(1);
            self.sys_tab.app_sel_bytes = self.sys_tab.app_sel_bytes.saturating_sub(bytes);
        }
    }

    pub(super) fn set_all_app_cache_totals(&mut self, count: usize, total_bytes: u64, all: bool) {
        if all {
            self.sys_tab.app_sel_count = count;
            self.sys_tab.app_sel_bytes = total_bytes;
        } else {
            self.reset_app_cache_totals();
        }
    }

    pub(super) fn reset_temp_totals(&mut self) {
        self.sys_tab.temp_cat_counts = [0; 3];
        self.sys_tab.temp_cat_bytes = [0; 3];
        self.sys_tab.temp_active_cats = 0;
        self.sys_tab.temp_sel_items = 0;
        self.sys_tab.temp_sel_bytes = 0;
    }

    pub(super) fn recompute_temp_totals(&mut self, prev: &crate::platform::sys::cleanup::TempCleanupPreview) {
        let mut counts = [0usize; 3];
        let mut bytes = [0u64; 3];
        for item in &prev.items {
            let c = super::temp_item_category(item);
            counts[c] += 1;
            bytes[c] = bytes[c].saturating_add(item.bytes);
        }
        self.sys_tab.temp_cat_counts = counts;
        self.sys_tab.temp_cat_bytes = bytes;
        self.sys_tab.temp_active_cats = counts.iter().filter(|&&n| n > 0).count() as i32;
        self.recompute_temp_selected_totals();
    }

    pub(super) fn recompute_temp_selected_totals(&mut self) {
        let mut items = 0usize;
        let mut bytes = 0u64;
        for i in 0..3 {
            if self.sys_tab.selected_temp_cats[i] {
                items = items.saturating_add(self.sys_tab.temp_cat_counts[i]);
                bytes = bytes.saturating_add(self.sys_tab.temp_cat_bytes[i]);
            }
        }
        self.sys_tab.temp_sel_items = items;
        self.sys_tab.temp_sel_bytes = bytes;
    }

}
