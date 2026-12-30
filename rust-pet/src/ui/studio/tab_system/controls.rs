use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::{Map, Value};

use crate::core::settings::PetSettings;
use crate::platform::sys::cleanup::{
    set_hkcu_startup_enabled, terminate_user_process_group,
};
use crate::platform::sys::memory::{request_elevated_flush_async, FlushMode};
use crate::ui::studio::{StudioAction, StudioWindow};

use super::{
    filter_app_cache_preview, filter_temp_preview, SysNumericField, CONFIRM_KILL_TIMEOUT_SECS,
};

#[derive(Debug, Clone)]
pub(in crate::ui::studio) enum SysCmd {
    Refresh,
    FlushRam(FlushMode),
    ToggleAlertEnabled,
    SetAlertMode(&'static str),
    StepUsedPct(i32),
    StepStandbyPct(i32),
    StepAvailGb(i32),
    StepStandbyGb(i32),
    StepCommitPct(i32),
    StepCooldownMin(i32),
    FocusNumericField(SysNumericField),
    ToggleWhitelistApp(String),
    ArmKillProc(String),
    ConfirmKillProc(String),
    ToggleStartup(String, bool),
    SetCleanMode(bool),
    ToggleAppCacheItem(String),
    SetAllAppCacheItems(bool),
    ToggleTempCat(usize),
    SetAllTempCats(bool),
    ScanTemp,
    CleanTemp,
    ScanAppCache,
    CleanAppCache,
    ToggleDevAdmin(bool),
}

/// Parses and clamps direct numeric input for a System & RAM alert threshold field.
pub(super) fn apply_numeric_input(
    settings: &mut PetSettings,
    field: SysNumericField,
    raw: &str,
) -> Option<(&'static str, Value)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match field {
        SysNumericField::UsedPct => {
            let v = trimmed.parse::<f32>().ok()?;
            if !v.is_finite() { return None; }
            let clamped = v.round().clamp(50.0, 95.0) as u8;
            settings.ram_alert_used_pct = clamped;
            Some(("ramAlertUsedPct", Value::from(clamped)))
        }
        SysNumericField::StandbyPct => {
            let v = trimmed.parse::<f32>().ok()?;
            if !v.is_finite() { return None; }
            let clamped = v.round().clamp(15.0, 80.0) as u8;
            settings.ram_alert_standby_pct = clamped;
            Some(("ramAlertStandbyPct", Value::from(clamped)))
        }
        SysNumericField::AvailGb => {
            let v = trimmed.parse::<f32>().ok()?;
            if !v.is_finite() { return None; }
            let rounded = (v * 2.0).round() / 2.0;
            let clamped = rounded.clamp(0.5, 64.0);
            settings.ram_alert_avail_gb = clamped;
            Some(("ramAlertAvailGb", Value::from(clamped)))
        }
        SysNumericField::StandbyGb => {
            let v = trimmed.parse::<f32>().ok()?;
            if !v.is_finite() { return None; }
            let clamped = v.round().clamp(1.0, 128.0);
            settings.ram_alert_standby_gb = clamped;
            Some(("ramAlertStandbyGb", Value::from(clamped)))
        }
        SysNumericField::CommitPct => {
            let v = trimmed.parse::<f32>().ok()?;
            if !v.is_finite() { return None; }
            let clamped = v.round().clamp(60.0, 98.0) as u8;
            settings.ram_alert_commit_pct = clamped;
            Some(("ramAlertCommitPct", Value::from(clamped)))
        }
        SysNumericField::CooldownMin => {
            let v = trimmed.parse::<f32>().ok()?;
            if !v.is_finite() { return None; }
            let clamped = v.round().clamp(1.0, 120.0) as u32;
            settings.ram_alert_cooldown_min = clamped;
            Some(("ramAlertCooldownMin", Value::from(clamped)))
        }
    }
}

pub(super) fn format_numeric_field_value(settings: &PetSettings, field: SysNumericField) -> String {
    match field {
        SysNumericField::UsedPct => settings.ram_alert_used_pct.to_string(),
        SysNumericField::StandbyPct => settings.ram_alert_standby_pct.to_string(),
        SysNumericField::AvailGb => {
            let v = settings.ram_alert_avail_gb;
            if (v.fract()).abs() < 0.01 {
                format!("{:.0}", v)
            } else {
                format!("{:.1}", v)
            }
        }
        SysNumericField::StandbyGb => format!("{:.0}", settings.ram_alert_standby_gb),
        SysNumericField::CommitPct => settings.ram_alert_commit_pct.to_string(),
        SysNumericField::CooldownMin => settings.ram_alert_cooldown_min.to_string(),
    }
}

fn next_numeric_field(field: SysNumericField, is_fixed: bool) -> SysNumericField {
    let order = if is_fixed {
        [
            SysNumericField::AvailGb,
            SysNumericField::StandbyGb,
            SysNumericField::CommitPct,
            SysNumericField::CooldownMin,
        ]
    } else {
        [
            SysNumericField::UsedPct,
            SysNumericField::StandbyPct,
            SysNumericField::CommitPct,
            SysNumericField::CooldownMin,
        ]
    };
    let pos = order.iter().position(|f| *f == field).unwrap_or(0);
    order[(pos + 1) % order.len()]
}

/// Applies stepper/toggle RAM alert commands to `PetSettings` with strict clamping.
pub(super) fn apply_sys_setting_cmd(
    settings: &mut PetSettings,
    cmd: &SysCmd,
) -> Option<(&'static str, Value)> {
    match cmd {
        SysCmd::ToggleAlertEnabled => {
            settings.ram_alert_enabled = !settings.ram_alert_enabled;
            Some(("ramAlertEnabled", Value::from(settings.ram_alert_enabled)))
        }
        SysCmd::SetAlertMode(mode) => {
            settings.ram_alert_mode = (*mode).to_string();
            Some(("ramAlertMode", Value::from(*mode)))
        }
        SysCmd::StepUsedPct(delta) => {
            let next = (settings.ram_alert_used_pct as i32 + delta).clamp(50, 95) as u8;
            settings.ram_alert_used_pct = next;
            Some(("ramAlertUsedPct", Value::from(next)))
        }
        SysCmd::StepStandbyPct(delta) => {
            let next = (settings.ram_alert_standby_pct as i32 + delta).clamp(15, 80) as u8;
            settings.ram_alert_standby_pct = next;
            Some(("ramAlertStandbyPct", Value::from(next)))
        }
        SysCmd::StepAvailGb(half_steps) => {
            let next = ((settings.ram_alert_avail_gb + (*half_steps as f32) * 0.5) * 2.0).round()
                / 2.0;
            let clamped = next.clamp(0.5, 64.0);
            settings.ram_alert_avail_gb = clamped;
            Some(("ramAlertAvailGb", Value::from(clamped)))
        }
        SysCmd::StepStandbyGb(delta) => {
            let next = (settings.ram_alert_standby_gb + *delta as f32)
                .round()
                .clamp(1.0, 128.0);
            settings.ram_alert_standby_gb = next;
            Some(("ramAlertStandbyGb", Value::from(next)))
        }
        SysCmd::StepCommitPct(delta) => {
            let next = (settings.ram_alert_commit_pct as i32 + delta).clamp(60, 98) as u8;
            settings.ram_alert_commit_pct = next;
            Some(("ramAlertCommitPct", Value::from(next)))
        }
        SysCmd::StepCooldownMin(delta) => {
            let next = (settings.ram_alert_cooldown_min as i32 + delta).clamp(1, 120) as u32;
            settings.ram_alert_cooldown_min = next;
            Some(("ramAlertCooldownMin", Value::from(next)))
        }
        SysCmd::ToggleWhitelistApp(exe) => {
            let norm = exe.trim().to_ascii_lowercase();
            if norm.is_empty() {
                return None;
            }
            let had = settings
                .ram_whitelist_apps
                .iter()
                .any(|e| e.trim().eq_ignore_ascii_case(&norm));
            if had {
                settings
                    .ram_whitelist_apps
                    .retain(|e| !e.trim().eq_ignore_ascii_case(&norm));
            } else if settings.ram_whitelist_apps.len() < 64 {
                settings.ram_whitelist_apps.push(norm);
            }
            let arr = settings
                .ram_whitelist_apps
                .iter()
                .cloned()
                .map(Value::String)
                .collect();
            Some(("ramWhitelistApps", Value::Array(arr)))
        }
        _ => None,
    }
}

impl StudioWindow {
    /// Verifies that a `ConfirmKillProc` command matches the armed executable and is still within timeout.
    pub(super) fn is_confirm_kill_match(
        armed_exe: Option<&str>,
        target_exe: &str,
        elapsed_secs: u64,
        timeout_secs: u64,
    ) -> bool {
        armed_exe.is_some_and(|a| a.eq_ignore_ascii_case(target_exe) && elapsed_secs < timeout_secs)
    }

    fn patch_sys_setting(&mut self, key: &str, val: Value) {
        let mut m = Map::new();
        m.insert(key.into(), val);
        let _ = self.action_tx.send(StudioAction::ApplySettingsPatch(m));
    }

    pub(in crate::ui::studio) fn focus_sys_numeric_field(&mut self, field: SysNumericField) {
        if self.sys_tab.editing_field.is_some_and(|f| f != field) {
            self.commit_sys_numeric_edit();
        }
        self.sys_tab.editing_field = Some(field);
        self.sys_tab.edit_buf = format_numeric_field_value(&self.settings, field);
        self.sys_tab.edit_replace_on_type = true;
    }

    pub(in crate::ui::studio) fn commit_sys_numeric_edit(&mut self) {
        let Some(field) = self.sys_tab.editing_field.take() else {
            return;
        };
        let buf = std::mem::take(&mut self.sys_tab.edit_buf);
        self.sys_tab.edit_replace_on_type = false;
        if let Some((k, v)) = apply_numeric_input(&mut self.settings, field, &buf) {
            self.patch_sys_setting(k, v);
        }
    }

    pub(in crate::ui::studio) fn handle_sys_numeric_char(&mut self, ch: u32) -> bool {
        let Some(field) = self.sys_tab.editing_field else {
            return false;
        };
        let Some(c) = char::from_u32(ch) else {
            return false;
        };
        let allow_dot = field == SysNumericField::AvailGb;
        let ok = c.is_ascii_digit() || (allow_dot && c == '.');
        if !ok {
            return false;
        }
        if self.sys_tab.edit_replace_on_type {
            self.sys_tab.edit_buf.clear();
            self.sys_tab.edit_replace_on_type = false;
        }
        if c == '.' && self.sys_tab.edit_buf.contains('.') {
            return true;
        }
        if self.sys_tab.edit_buf.len() < 5 {
            self.sys_tab.edit_buf.push(c);
            self.invalidate();
        }
        true
    }

    pub(in crate::ui::studio) fn handle_sys_numeric_keydown(&mut self, vk: usize) -> bool {
        let Some(field) = self.sys_tab.editing_field else {
            return false;
        };
        match vk {
            0x08 => {
                if self.sys_tab.edit_replace_on_type {
                    self.sys_tab.edit_buf.clear();
                    self.sys_tab.edit_replace_on_type = false;
                } else {
                    self.sys_tab.edit_buf.pop();
                }
                self.invalidate();
                true
            }
            0x0D => {
                self.commit_sys_numeric_edit();
                self.invalidate();
                true
            }
            0x09 => {
                self.commit_sys_numeric_edit();
                let is_fixed = self.settings.ram_alert_mode.eq_ignore_ascii_case("fixed");
                self.focus_sys_numeric_field(next_numeric_field(field, is_fixed));
                self.invalidate();
                true
            }
            0x26 | 0x28 => {
                let up = vk == 0x26;
                let step_cmd = match field {
                    SysNumericField::UsedPct => SysCmd::StepUsedPct(if up { 1 } else { -1 }),
                    SysNumericField::StandbyPct => SysCmd::StepStandbyPct(if up { 1 } else { -1 }),
                    SysNumericField::AvailGb => SysCmd::StepAvailGb(if up { 1 } else { -1 }),
                    SysNumericField::StandbyGb => SysCmd::StepStandbyGb(if up { 1 } else { -1 }),
                    SysNumericField::CommitPct => SysCmd::StepCommitPct(if up { 1 } else { -1 }),
                    SysNumericField::CooldownMin => SysCmd::StepCooldownMin(if up { 1 } else { -1 }),
                };
                if let Some((k, v)) = apply_sys_setting_cmd(&mut self.settings, &step_cmd) {
                    self.patch_sys_setting(k, v);
                }
                self.sys_tab.edit_buf = format_numeric_field_value(&self.settings, field);
                self.sys_tab.edit_replace_on_type = true;
                self.invalidate();
                true
            }
            0x1B => {
                self.sys_tab.editing_field = None;
                self.sys_tab.edit_buf.clear();
                self.sys_tab.edit_replace_on_type = false;
                self.invalidate();
                true
            }
            _ => false,
        }
    }

    /// Single timer-driven consumer for all System tab background tasks & expiry timers.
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


    fn reset_app_cache_totals(&mut self) {
        self.sys_tab.app_sel_count = 0;
        self.sys_tab.app_sel_bytes = 0;
    }

    fn recompute_app_cache_totals(&mut self, prev: &crate::platform::sys::cleanup::AppCachePreview) {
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

    fn toggle_app_cache_totals(&mut self, bytes: u64, now_selected: bool) {
        if now_selected {
            self.sys_tab.app_sel_count = self.sys_tab.app_sel_count.saturating_add(1);
            self.sys_tab.app_sel_bytes = self.sys_tab.app_sel_bytes.saturating_add(bytes);
        } else {
            self.sys_tab.app_sel_count = self.sys_tab.app_sel_count.saturating_sub(1);
            self.sys_tab.app_sel_bytes = self.sys_tab.app_sel_bytes.saturating_sub(bytes);
        }
    }

    fn set_all_app_cache_totals(&mut self, count: usize, total_bytes: u64, all: bool) {
        if all {
            self.sys_tab.app_sel_count = count;
            self.sys_tab.app_sel_bytes = total_bytes;
        } else {
            self.reset_app_cache_totals();
        }
    }

    fn reset_temp_totals(&mut self) {
        self.sys_tab.temp_cat_counts = [0; 3];
        self.sys_tab.temp_cat_bytes = [0; 3];
        self.sys_tab.temp_active_cats = 0;
        self.sys_tab.temp_sel_items = 0;
        self.sys_tab.temp_sel_bytes = 0;
    }

    fn recompute_temp_totals(&mut self, prev: &crate::platform::sys::cleanup::TempCleanupPreview) {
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

    fn recompute_temp_selected_totals(&mut self) {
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

    pub(in crate::ui::studio) fn handle_sys_cmd(&mut self, cmd: SysCmd) {
        if !matches!(cmd, SysCmd::ArmKillProc(_) | SysCmd::ConfirmKillProc(_)) {
            self.sys_tab.confirm_kill_exe = None;
        }
        if let Some((key, val)) = apply_sys_setting_cmd(&mut self.settings, &cmd) {
            self.patch_sys_setting(key, val);
            self.invalidate();
            return;
        }
        if let SysCmd::ToggleWhitelistApp(_) = cmd {
            let msg = self
                .tr(
                    "Danh sách bảo vệ đã đạt tối đa 64 ứng dụng.",
                    "Whitelist reached the maximum of 64 apps.",
                    "白名单已达 64 个应用上限。",
                )
                .to_string();
            self.set_banner(msg, false);
            self.invalidate();
            return;
        }
        match cmd {
            SysCmd::FocusNumericField(field) => {
                self.focus_sys_numeric_field(field);
            }
            SysCmd::ToggleAppCacheItem(app_name) => {
                let bytes = self
                    .sys_tab
                    .app_cache_preview
                    .as_ref()
                    .and_then(|p| p.groups.iter().find(|g| g.app_name == app_name))
                    .map(|g| g.bytes)
                    .unwrap_or(0);
                let now_selected = if self.sys_tab.selected_app_caches.remove(&app_name) {
                    false
                } else {
                    self.sys_tab.selected_app_caches.insert(app_name);
                    true
                };
                self.toggle_app_cache_totals(bytes, now_selected);
            }
            SysCmd::SetAllAppCacheItems(all) => {
                let totals = if let Some(ref prev) = self.sys_tab.app_cache_preview {
                    if all {
                        self.sys_tab.selected_app_caches =
                            prev.groups.iter().map(|g| g.app_name.clone()).collect();
                    } else {
                        self.sys_tab.selected_app_caches.clear();
                    }
                    Some((prev.groups.len(), prev.total_bytes))
                } else {
                    if !all {
                        self.sys_tab.selected_app_caches.clear();
                    }
                    None
                };
                if let Some((count, total_bytes)) = totals {
                    self.set_all_app_cache_totals(count, total_bytes, all);
                }
            }
            SysCmd::ToggleTempCat(cat) => {
                if let Some(slot) = self.sys_tab.selected_temp_cats.get_mut(cat) {
                    *slot = !*slot;
                    self.recompute_temp_selected_totals();
                }
            }
            SysCmd::SetAllTempCats(all) => {
                self.sys_tab.selected_temp_cats = [all, all, all];
                self.recompute_temp_selected_totals();
            }
            SysCmd::Refresh => {
                self.sys_tab.request_refresh(true);
            }
            SysCmd::ToggleDevAdmin(en) => {
                let _ = self.action_tx.send(StudioAction::ToggleDevAdmin(en));
            }
            SysCmd::FlushRam(mode) => {
                if !self.sys_tab.flush_busy_flag.swap(true, Ordering::AcqRel) {
                    self.sys_tab.flush_busy = true;
                    self.sys_tab.flush_rx = Some(request_elevated_flush_async(mode));
                    let msg = self
                        .tr(
                            "Đang chờ xác nhận UAC để xả RAM...",
                            "Awaiting UAC confirmation to flush RAM...",
                            "正在等待 UAC 确认以清理内存…",
                        )
                        .to_string();
                    self.set_banner(msg, true);
                }
            }
            SysCmd::ArmKillProc(exe) => {
                self.sys_tab.confirm_kill_exe = Some((exe, Instant::now()));
            }
            SysCmd::ConfirmKillProc(exe) => {
                let armed = self.sys_tab.confirm_kill_exe.take();
                let valid = armed.as_ref().is_some_and(|(armed_exe, armed_at)| {
                    Self::is_confirm_kill_match(
                        Some(armed_exe.as_str()),
                        &exe,
                        armed_at.elapsed().as_secs(),
                        CONFIRM_KILL_TIMEOUT_SECS,
                    )
                });
                if !valid {
                    self.invalidate();
                    return;
                }
                if crate::core::sys_health::is_ram_whitelisted(&self.settings.ram_whitelist_apps, &exe) {
                    self.invalidate();
                    return;
                }
                let pids: Vec<u32> = self
                    .sys_tab
                    .snapshot
                    .top_procs
                    .iter()
                    .find(|g| g.exe_name.eq_ignore_ascii_case(&exe) && g.user_killable)
                    .map(|g| g.pids.clone())
                    .unwrap_or_default();
                match terminate_user_process_group(&exe, &pids) {
                    Ok(n) => {
                        self.sys_tab.request_refresh(true);
                        let msg = match self.lang_code() {
                            "en" => format!("Closed {n} process(es) of {exe}"),
                            "zh" => format!("已关闭 {exe} 的 {n} 个进程"),
                            _ => format!("Đã đóng {n} tiến trình của {exe}"),
                        };
                        self.set_banner(msg, true);
                    }
                    Err(e) => self.set_banner(e, false),
                }
            }
            SysCmd::ToggleStartup(name, enabled) => match set_hkcu_startup_enabled(&name, enabled) {
                Ok(()) => {
                    self.sys_tab.request_refresh(true);
                    let msg = match self.lang_code() {
                        "en" => format!("Startup {name}: {}", if enabled { "ON" } else { "OFF" }),
                        "zh" => format!("开机项 {name}: {}", if enabled { "开启" } else { "关闭" }),
                        _ => format!("Khởi động {name}: {}", if enabled { "BẬT" } else { "TẮT" }),
                    };
                    self.set_banner(msg, true);
                }
                Err(e) => self.set_banner(e, false),
            },
            SysCmd::SetCleanMode(is_app_cache) => {
                self.sys_tab.clean_mode_app_cache = is_app_cache;
            }
            SysCmd::ScanAppCache => {
                self.sys_tab.app_cache_busy = true;
                self.sys_tab.last_app_cache_report = None;
                self.sys_tab.submit_cleaner_job(false, None, None);
                let msg = self
                    .tr(
                        "Đang quét App Cache ở nền...",
                        "Scanning App Cache in background...",
                        "正在后台扫描应用缓存…",
                    )
                    .to_string();
                self.set_banner(msg, true);
            }
            SysCmd::CleanAppCache => {
                if let Some(prev) = self.sys_tab.app_cache_preview.clone() {
                    let filtered =
                        filter_app_cache_preview(&prev, &self.sys_tab.selected_app_caches);
                    if filtered.groups.is_empty() {
                        let msg = self
                            .tr(
                                "Hãy chọn ít nhất 1 ứng dụng để dọn.",
                                "Select at least 1 app to clean.",
                                "请至少选择 1 个应用进行清理。",
                            )
                            .to_string();
                        self.set_banner(msg, false);
                        self.invalidate();
                        return;
                    }
                    self.sys_tab.app_cache_busy = true;
                    self.sys_tab
                        .submit_cleaner_job(false, Some(filtered), None);
                    let msg = self
                        .tr(
                            "Đang dọn App Cache ở nền...",
                            "Cleaning App Cache in background...",
                            "正在后台清理应用缓存…",
                        )
                        .to_string();
                    self.set_banner(msg, true);
                }
            }
            SysCmd::ScanTemp => {
                self.sys_tab.temp_busy = true;
                self.sys_tab.last_temp_report = None;
                self.sys_tab.submit_cleaner_job(true, None, None);
                let msg = self
                    .tr(
                        "Đang quét thư mục %TEMP% ở nền...",
                        "Scanning %TEMP% in background...",
                        "正在后台扫描 %TEMP%…",
                    )
                    .to_string();
                self.set_banner(msg, true);
            }
            SysCmd::CleanTemp => {
                if let Some(prev) = self.sys_tab.temp_preview.clone() {
                    let filtered = filter_temp_preview(&prev, self.sys_tab.selected_temp_cats);
                    if filtered.items.is_empty() {
                        let msg = self
                            .tr(
                                "Hãy chọn ít nhất 1 nhóm file để dọn.",
                                "Select at least 1 category to clean.",
                                "请至少选择 1 个清理类别。",
                            )
                            .to_string();
                        self.set_banner(msg, false);
                        self.invalidate();
                        return;
                    }
                    self.sys_tab.temp_busy = true;
                    self.sys_tab
                        .submit_cleaner_job(true, None, Some(filtered));
                    let msg = self
                        .tr(
                            "Đang dọn %TEMP% ở nền...",
                            "Cleaning %TEMP% in background...",
                            "正在后台清理 %TEMP%…",
                        )
                        .to_string();
                    self.set_banner(msg, true);
                }
            }
            _ => {}
        }
        self.invalidate();
    }
}