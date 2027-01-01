//! Pure-Rust RAM health monitor, commit pressure policy, and fixed-cap history ring (Wave 10A + 12B).

use std::collections::VecDeque;

use crate::core::settings::PetSettings;
use crate::platform::sys::memory::RamSnapshot;

pub const HYSTERESIS_SECS: u64 = 30;
pub const RAM_HISTORY_CAP: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RamAlertMode {
    Percent,
    Fixed,
}

impl RamAlertMode {
    pub fn parse(raw: &str) -> Self {
        if raw.eq_ignore_ascii_case("fixed") {
            Self::Fixed
        } else {
            Self::Percent
        }
    }
}

#[derive(Debug, Clone)]
pub struct RamAlertConfig {
    pub enabled: bool,
    pub mode: RamAlertMode,
    pub used_pct: u8,
    pub standby_pct: u8,
    pub avail_gb: f32,
    pub standby_gb: f32,
    pub commit_pct: u8,
    pub cooldown_min: u32,
    pub snooze_until_epoch: u64,
}

impl RamAlertConfig {
    pub fn from_settings(s: &PetSettings) -> Self {
        let default = PetSettings::default();
        let avail_gb = if s.ram_alert_avail_gb.is_finite() {
            s.ram_alert_avail_gb
        } else {
            default.ram_alert_avail_gb
        };
        let standby_gb = if s.ram_alert_standby_gb.is_finite() {
            s.ram_alert_standby_gb
        } else {
            default.ram_alert_standby_gb
        };
        Self {
            enabled: s.ram_alert_enabled,
            mode: RamAlertMode::parse(&s.ram_alert_mode),
            used_pct: s.ram_alert_used_pct.clamp(50, 95),
            standby_pct: s.ram_alert_standby_pct.clamp(15, 80),
            avail_gb: avail_gb.clamp(0.5, 64.0),
            standby_gb: standby_gb.clamp(1.0, 128.0),
            commit_pct: s.ram_alert_commit_pct.clamp(60, 98),
            cooldown_min: s.ram_alert_cooldown_min.clamp(1, 120),
            snooze_until_epoch: s.snooze_alerts_until_epoch,
        }
    }

    #[inline]
    pub fn is_snoozed_at(&self, now_epoch_secs: u64) -> bool {
        self.snooze_until_epoch > 0 && now_epoch_secs < self.snooze_until_epoch
    }
}

/// Current Unix epoch timestamp in seconds (0 if system clock is before UNIX_EPOCH).
pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RamAlertKind {
    HighUsedPct {
        load_pct: u8,
        threshold_pct: u8,
    },
    HighStandbyPct {
        standby_pct: u8,
        threshold_pct: u8,
        standby_mb: u64,
    },
    LowAvailGb {
        avail_mb: u64,
        threshold_mb: u64,
    },
    HighStandbyGb {
        standby_mb: u64,
        threshold_mb: u64,
    },
    HighCommitPct {
        commit_pct: u8,
        threshold_pct: u8,
        commit_used_mb: u64,
        commit_limit_mb: u64,
    },
}

impl RamAlertKind {
    pub fn format_bubble(&self, lang: &str) -> String {
        let lc = crate::core::i18n::I18nStore::normalize_lang(lang);
        match *self {
            Self::HighUsedPct { load_pct, .. } => match lc {
                "en" => format!("RAM usage high ({load_pct}%) — open Tray > System to free memory"),
                "zh" => format!("内存占用偏高 ({load_pct}%) — 可在托盘「系统」释放"),
                _ => format!("RAM đang cao ({load_pct}%) — mở Khay > Hệ thống để xả nhanh"),
            },
            Self::HighStandbyPct {
                standby_mb,
                standby_pct,
                ..
            } => {
                let gb = (standby_mb as f64) / 1024.0;
                match lc {
                    "en" => format!("Standby RAM high ({gb:.1} GB, {standby_pct}%) — flush ready in Tray"),
                    "zh" => format!("备用内存偏高 ({gb:.1} GB, {standby_pct}%) — 可在托盘清理"),
                    _ => format!("Standby RAM cao ({gb:.1} GB, {standby_pct}%) — xả nhanh ở Khay > Hệ thống"),
                }
            }
            Self::LowAvailGb { avail_mb, .. } => {
                let gb = (avail_mb as f64) / 1024.0;
                match lc {
                    "en" => format!("Available RAM low ({gb:.1} GB) — open Tray > System to flush"),
                    "zh" => format!("可用内存偏低 ({gb:.1} GB) — 可在托盘「系统」释放"),
                    _ => format!("RAM trống thấp ({gb:.1} GB) — mở Khay > Hệ thống để xả nhanh"),
                }
            }
            Self::HighStandbyGb { standby_mb, .. } => {
                let gb = (standby_mb as f64) / 1024.0;
                match lc {
                    "en" => format!("Standby cache reached {gb:.1} GB — flush ready in Tray"),
                    "zh" => format!("备用缓存已达 {gb:.1} GB — 可在托盘清理"),
                    _ => format!("Bộ đệm Standby đạt {gb:.1} GB — xả nhanh ở Khay > Hệ thống"),
                }
            }
            Self::HighCommitPct {
                commit_pct,
                commit_used_mb,
                commit_limit_mb,
                ..
            } => {
                let used_gb = (commit_used_mb as f64) / 1024.0;
                let limit_gb = (commit_limit_mb as f64) / 1024.0;
                match lc {
                    "en" => format!(
                        "Commit memory high ({commit_pct}%, {used_gb:.1}/{limit_gb:.1} GB) — check Studio > System"
                    ),
                    "zh" => format!(
                        "提交内存偏高 ({commit_pct}%, {used_gb:.1}/{limit_gb:.1} GB) — 请查看系统面板"
                    ),
                    _ => format!(
                        "Áp lực bộ nhớ Commit cao ({commit_pct}%, {used_gb:.1}/{limit_gb:.1} GB) — kiểm tra tab Hệ thống"
                    ),
                }
            }
        }
    }
}

/// Computes rounded Commit Charge percentage (0..=100), returning 0 if commit_limit_mb == 0.
pub fn compute_commit_pct(snap: &RamSnapshot) -> u8 {
    if snap.commit_limit_mb == 0 {
        return 0;
    }
    ((snap.commit_used_mb as f64 / snap.commit_limit_mb as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

/// Checks whether an executable name is in the user's RAM protection whitelist (case-insensitive).
pub fn is_ram_whitelisted(whitelist: &[String], exe_name: &str) -> bool {
    let target = exe_name.trim();
    if target.is_empty() {
        return false;
    }
    whitelist.iter().any(|w| w.trim().eq_ignore_ascii_case(target))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RamSample {
    pub load_pct: u8,
    pub standby_pct: u8,
    pub commit_pct: u8,
    pub avail_mb: u32,
}

impl RamSample {
    pub fn from_snapshot(snap: &RamSnapshot) -> Self {
        let sb_mb = snap.standby_mb.unwrap_or(snap.system_cache_mb);
        let standby_pct = if snap.total_mb > 0 {
            ((sb_mb as f64 / snap.total_mb as f64) * 100.0)
                .round()
                .clamp(0.0, 100.0) as u8
        } else {
            0
        };
        Self {
            load_pct: snap.load_pct.min(100),
            standby_pct,
            commit_pct: compute_commit_pct(snap),
            avail_mb: snap.avail_mb.min(u32::MAX as u64) as u32,
        }
    }
}

pub const MAX_TOP_EXE_CHARS: usize = 32;

pub use crate::platform::sys::ram_worker::RamHistoryPoint;

fn truncate_top_exe(name: &str) -> String {
    name.trim().chars().take(MAX_TOP_EXE_CHARS).collect()
}

/// Fixed-capacity ring buffer (RAM_HISTORY_CAP = 120 samples, zero heap churn after creation).
#[derive(Debug, Clone)]
pub struct RamHistoryRing {
    samples: VecDeque<RamSample>,
    points: VecDeque<RamHistoryPoint>,
}

impl Default for RamHistoryRing {
    fn default() -> Self {
        Self::new()
    }
}

impl RamHistoryRing {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(RAM_HISTORY_CAP),
            points: VecDeque::with_capacity(RAM_HISTORY_CAP),
        }
    }

    fn push_point(&mut self, pt: RamHistoryPoint) {
        if self.points.len() >= RAM_HISTORY_CAP {
            self.points.pop_front();
        }
        self.points.push_back(pt);
    }

    #[allow(dead_code)] // Backward-compat API
    pub fn push_sample(&mut self, sample: RamSample) {
        if self.samples.len() >= RAM_HISTORY_CAP {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.push_point(RamHistoryPoint {
            ram_pct: sample.load_pct,
            commit_pct: sample.commit_pct,
            top_exe: String::new(),
            top_mb: 0,
        });
    }

    #[allow(dead_code)] // Backward-compat API
    pub fn push_snapshot(&mut self, snap: &RamSnapshot) {
        self.push_snapshot_with_top(snap, "", 0);
    }

    pub fn push_snapshot_with_top(&mut self, snap: &RamSnapshot, top_exe: &str, top_mb: u32) {
        if snap.total_mb == 0 {
            return;
        }
        let sample = RamSample::from_snapshot(snap);
        if self.samples.len() >= RAM_HISTORY_CAP {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.push_point(RamHistoryPoint {
            ram_pct: sample.load_pct,
            commit_pct: sample.commit_pct,
            top_exe: truncate_top_exe(top_exe),
            top_mb,
        });
    }

    pub fn to_vec(&self) -> Vec<RamSample> {
        self.samples.iter().copied().collect()
    }

    #[allow(dead_code)] // Wave B FE API (Sprint 1.7)
    pub fn recent_points(&self) -> Vec<RamHistoryPoint> {
        self.points.iter().cloned().collect()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    #[cfg(test)]
    pub fn samples(&self) -> &VecDeque<RamSample> {
        &self.samples
    }

    /// Returns (min_load_pct, max_load_pct, latest_load_pct) across stored samples.
    #[cfg(test)]
    pub fn min_max_latest(&self) -> Option<(u8, u8, u8)> {
        history_min_max_latest(self.samples.iter().copied())
    }
}

/// Computes (min_load_pct, max_load_pct, latest_load_pct) over any RamSample iterator.
pub fn history_min_max_latest(mut iter: impl Iterator<Item = RamSample>) -> Option<(u8, u8, u8)> {
    let first = iter.next()?;
    let mut min_v = first.load_pct;
    let mut max_v = first.load_pct;
    let mut last_v = first.load_pct;
    for s in iter {
        if s.load_pct < min_v {
            min_v = s.load_pct;
        }
        if s.load_pct > max_v {
            max_v = s.load_pct;
        }
        last_v = s.load_pct;
    }
    Some((min_v, max_v, last_v))
}

#[derive(Debug, Default)]
pub struct SysHealthMonitor {
    breach_since_secs: Option<u64>,
    last_alert_secs: Option<u64>,
}

impl SysHealthMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluates current RAM snapshot deterministically using caller-provided monotonic now_secs.
    /// Requires continuous breach for >= 30s (hysteresis), honors cooldown, and stays silent
    /// when suppressed (Meeting DND or Fullscreen) or disabled.
    pub fn evaluate(
        &mut self,
        snap: &RamSnapshot,
        cfg: &RamAlertConfig,
        suppressed: bool,
        now_secs: u64,
    ) -> Option<RamAlertKind> {
        self.evaluate_at_epoch(snap, cfg, suppressed, now_secs, now_unix_secs())
    }

    pub fn evaluate_at_epoch(
        &mut self,
        snap: &RamSnapshot,
        cfg: &RamAlertConfig,
        suppressed: bool,
        now_secs: u64,
        now_epoch_secs: u64,
    ) -> Option<RamAlertKind> {
        if !cfg.enabled || snap.total_mb == 0 || cfg.is_snoozed_at(now_epoch_secs) {
            self.breach_since_secs = None;
            return None;
        }
        let breach = detect_breach(snap, cfg);
        let Some(kind) = breach else {
            self.breach_since_secs = None;
            return None;
        };
        let started = *self.breach_since_secs.get_or_insert(now_secs);
        if now_secs.saturating_sub(started) < HYSTERESIS_SECS {
            return None;
        }
        if suppressed {
            return None;
        }
        let cooldown_secs = u64::from(cfg.cooldown_min.clamp(1, 120)) * 60;
        if let Some(prev) = self.last_alert_secs {
            if now_secs.saturating_sub(prev) < cooldown_secs {
                return None;
            }
        }
        self.last_alert_secs = Some(now_secs);
        Some(kind)
    }
}

fn detect_breach(snap: &RamSnapshot, cfg: &RamAlertConfig) -> Option<RamAlertKind> {
    match cfg.mode {
        RamAlertMode::Percent => {
            if snap.load_pct >= cfg.used_pct {
                return Some(RamAlertKind::HighUsedPct {
                    load_pct: snap.load_pct,
                    threshold_pct: cfg.used_pct,
                });
            }
            if snap.standby_exact {
                if let Some(sb_mb) = snap.standby_mb {
                    let sb_pct = ((sb_mb as f64 / snap.total_mb as f64) * 100.0)
                        .round()
                        .clamp(0.0, 100.0) as u8;
                    if sb_pct >= cfg.standby_pct {
                        return Some(RamAlertKind::HighStandbyPct {
                            standby_pct: sb_pct,
                            threshold_pct: cfg.standby_pct,
                            standby_mb: sb_mb,
                        });
                    }
                }
            }
        }
        RamAlertMode::Fixed => {
            let avail_thresh_mb = (f64::from(cfg.avail_gb) * 1024.0).round() as u64;
            if snap.avail_mb <= avail_thresh_mb {
                return Some(RamAlertKind::LowAvailGb {
                    avail_mb: snap.avail_mb,
                    threshold_mb: avail_thresh_mb,
                });
            }
            if snap.standby_exact {
                if let Some(sb_mb) = snap.standby_mb {
                    let sb_thresh_mb = (f64::from(cfg.standby_gb) * 1024.0).round() as u64;
                    if sb_mb >= sb_thresh_mb {
                        return Some(RamAlertKind::HighStandbyGb {
                            standby_mb: sb_mb,
                            threshold_mb: sb_thresh_mb,
                        });
                    }
                }
            }
        }
    }

    if snap.commit_limit_mb > 0 {
        let commit_pct = compute_commit_pct(snap);
        if commit_pct >= cfg.commit_pct {
            return Some(RamAlertKind::HighCommitPct {
                commit_pct,
                threshold_pct: cfg.commit_pct,
                commit_used_mb: snap.commit_used_mb,
                commit_limit_mb: snap.commit_limit_mb,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_snap(
        total_mb: u64,
        avail_mb: u64,
        load_pct: u8,
        standby_mb: Option<u64>,
        exact: bool,
    ) -> RamSnapshot {
        RamSnapshot {
            total_mb,
            in_use_mb: total_mb.saturating_sub(avail_mb),
            avail_mb,
            standby_mb,
            standby_exact: exact,
            load_pct,
            ..Default::default()
        }
    }

    fn base_cfg(mode: RamAlertMode) -> RamAlertConfig {
        RamAlertConfig {
            enabled: true,
            mode,
            used_pct: 82,
            standby_pct: 42,
            avail_gb: 4.0,
            standby_gb: 10.0,
            commit_pct: 88,
            cooldown_min: 15,
            snooze_until_epoch: 0,
        }
    }

    #[test]
    fn test_percent_mode_hysteresis_cooldown_and_dnd() {
        let mut mon = SysHealthMonitor::new();
        let cfg = base_cfg(RamAlertMode::Percent);
        let hot = mk_snap(24576, 3000, 88, Some(2000), true);

        assert!(mon.evaluate(&hot, &cfg, false, 100).is_none());
        assert!(mon.evaluate(&hot, &cfg, false, 129).is_none());
        assert!(mon.evaluate(&hot, &cfg, true, 130).is_none());
        let a = mon.evaluate(&hot, &cfg, false, 131);
        assert!(matches!(
            a,
            Some(RamAlertKind::HighUsedPct {
                load_pct: 88,
                threshold_pct: 82
            })
        ));
        assert!(mon.evaluate(&hot, &cfg, false, 500).is_none());
        assert!(mon.evaluate(&hot, &cfg, false, 1031).is_some());
    }

    #[test]
    fn test_standby_rule_ignored_when_not_exact_in_both_modes() {
        let mut mon = SysHealthMonitor::new();
        let cfg_pct = base_cfg(RamAlertMode::Percent);
        let cfg_fix = base_cfg(RamAlertMode::Fixed);
        let inexact = mk_snap(24576, 12000, 50, Some(12288), false);
        assert!(mon.evaluate(&inexact, &cfg_pct, false, 0).is_none());
        assert!(mon.evaluate(&inexact, &cfg_pct, false, 40).is_none());
        assert!(mon.evaluate(&inexact, &cfg_fix, false, 80).is_none());

        let exact = mk_snap(24576, 12000, 50, Some(12288), true);
        assert!(mon.evaluate(&exact, &cfg_pct, false, 200).is_none());
        assert!(matches!(
            mon.evaluate(&exact, &cfg_pct, false, 230),
            Some(RamAlertKind::HighStandbyPct { .. })
        ));

        let mut mon2 = SysHealthMonitor::new();
        assert!(mon2.evaluate(&exact, &cfg_fix, false, 0).is_none());
        assert!(matches!(
            mon2.evaluate(&exact, &cfg_fix, false, 30),
            Some(RamAlertKind::HighStandbyGb { .. })
        ));
    }

    #[test]
    fn test_fixed_mode_low_avail_and_settings_clamp() {
        let s = PetSettings {
            ram_alert_mode: "unknown".into(),
            ram_alert_used_pct: 99,
            ram_alert_standby_pct: 5,
            ram_alert_avail_gb: 0.1,
            ram_alert_standby_gb: 500.0,
            ram_alert_commit_pct: 10,
            ram_alert_cooldown_min: 0,
            ..Default::default()
        };
        let cfg = RamAlertConfig::from_settings(&s);
        assert_eq!(cfg.mode, RamAlertMode::Percent);
        assert_eq!(cfg.used_pct, 95);
        assert_eq!(cfg.standby_pct, 15);
        assert!((cfg.avail_gb - 0.5).abs() < 1e-4);
        assert!((cfg.standby_gb - 128.0).abs() < 1e-4);
        assert_eq!(cfg.commit_pct, 60);
        assert_eq!(cfg.cooldown_min, 1);

        let high = PetSettings {
            ram_alert_commit_pct: 100,
            ..Default::default()
        };
        assert_eq!(RamAlertConfig::from_settings(&high).commit_pct, 98);

        let mut mon = SysHealthMonitor::new();
        let cfg_fix = base_cfg(RamAlertMode::Fixed);
        let low_avail = mk_snap(24576, 3500, 70, None, false);
        assert!(mon.evaluate(&low_avail, &cfg_fix, false, 10).is_none());
        assert!(matches!(
            mon.evaluate(&low_avail, &cfg_fix, false, 40),
            Some(RamAlertKind::LowAvailGb { avail_mb: 3500, .. })
        ));
    }

    #[test]
    fn test_high_commit_pct_hysteresis_priority_and_suppression() {
        let mut mon = SysHealthMonitor::new();
        let cfg = base_cfg(RamAlertMode::Percent);
        let mut snap = mk_snap(24576, 10000, 62, Some(2000), true);
        snap.commit_used_mb = 28_672;
        snap.commit_limit_mb = 32_000; // 90%

        assert!(mon.evaluate(&snap, &cfg, false, 10).is_none());
        assert!(mon.evaluate(&snap, &cfg, false, 39).is_none());
        assert!(mon.evaluate(&snap, &cfg, true, 40).is_none());
        let fired = mon.evaluate(&snap, &cfg, false, 41);
        assert!(matches!(
            fired,
            Some(RamAlertKind::HighCommitPct {
                commit_pct: 90,
                threshold_pct: 88,
                ..
            })
        ));
        assert!(!fired.as_ref().unwrap().format_bubble("vi").is_empty());
        assert!(!fired.as_ref().unwrap().format_bubble("en").is_empty());
        assert!(!fired.as_ref().unwrap().format_bubble("zh").is_empty());
        assert!(mon.evaluate(&snap, &cfg, false, 200).is_none());

        let mut mon_prio = SysHealthMonitor::new();
        let mut both_hot = snap.clone();
        both_hot.load_pct = 91;
        assert!(mon_prio.evaluate(&both_hot, &cfg, false, 0).is_none());
        assert!(matches!(
            mon_prio.evaluate(&both_hot, &cfg, false, 30),
            Some(RamAlertKind::HighUsedPct { load_pct: 91, .. })
        ));
    }

    #[test]
    fn test_ram_history_ring_fixed_cap_fifo_and_stats() {
        let mut ring = RamHistoryRing::new();
        assert_eq!(ring.len(), 0);
        assert_eq!(ring.min_max_latest(), None);

        for i in 0..150u32 {
            ring.push_sample(RamSample {
                load_pct: (i % 100) as u8,
                standby_pct: 10,
                commit_pct: ((i + 5) % 100) as u8,
                avail_mb: 4096,
            });
        }
        assert_eq!(ring.len(), RAM_HISTORY_CAP);
        assert_eq!(ring.samples().front().map(|s| s.load_pct), Some(30));
        assert_eq!(ring.samples().back().map(|s| s.load_pct), Some(49));
        assert_eq!(ring.min_max_latest(), Some((0, 99, 49)));
    }

    #[test]
    fn test_settings_backward_compat_deserialization_and_whitelist() {
        let old_json = r#"{"petId":"ark:amiy","ramAlertEnabled":true,"ramAlertUsedPct":80}"#;
        let parsed: PetSettings = serde_json::from_str(old_json).unwrap();
        assert_eq!(parsed.ram_alert_used_pct, 80);
        assert_eq!(parsed.ram_alert_commit_pct, 88);
        assert!(parsed.ram_whitelist_apps.is_empty());

        let wl = vec!["code.exe".to_string(), "  Chrome.exe ".to_string()];
        assert!(is_ram_whitelisted(&wl, "CODE.EXE"));
        assert!(is_ram_whitelisted(&wl, "chrome.exe"));
        assert!(!is_ram_whitelisted(&wl, "notepad.exe"));
        assert!(!is_ram_whitelisted(&wl, ""));
    }

    #[test]
    fn test_b2_non_finite_ram_alert_thresholds_fallback_to_default() {
        let def = PetSettings::default();
        let bad = PetSettings {
            ram_alert_avail_gb: f32::NAN,
            ram_alert_standby_gb: f32::INFINITY,
            ..Default::default()
        };
        let cfg = RamAlertConfig::from_settings(&bad);
        assert!(cfg.avail_gb.is_finite());
        assert!(cfg.standby_gb.is_finite());
        assert!((cfg.avail_gb - def.ram_alert_avail_gb.clamp(0.5, 64.0)).abs() < 1e-4);
        assert!((cfg.standby_gb - def.ram_alert_standby_gb.clamp(1.0, 128.0)).abs() < 1e-4);
    }

    #[test]
    fn test_snooze_until_epoch_suppresses_ram_alerts() {
        let s = PetSettings {
            ram_alert_enabled: true,
            ram_alert_used_pct: 80,
            snooze_alerts_until_epoch: 2_000,
            ..Default::default()
        };
        let cfg = RamAlertConfig::from_settings(&s);
        assert!(cfg.is_snoozed_at(1_999));
        assert!(!cfg.is_snoozed_at(2_000));

        let hot = RamSnapshot {
            total_mb: 16_384,
            avail_mb: 1_000,
            load_pct: 92,
            ..Default::default()
        };
        let mut mon = SysHealthMonitor::default();
        assert!(mon.evaluate_at_epoch(&hot, &cfg, false, 100, 1_500).is_none());
        assert!(mon.evaluate_at_epoch(&hot, &cfg, false, 140, 1_500).is_none());
        // Once snooze expires, sustained threshold fires normally
        assert!(mon.evaluate_at_epoch(&hot, &cfg, false, 200, 2_000).is_none());
        assert!(mon.evaluate_at_epoch(&hot, &cfg, false, 231, 2_000).is_some());
    }

    #[test]
    fn test_ram_history_recent_points_preserves_and_caps_top_exe() {
        let mut ring = RamHistoryRing::new();
        let snap = RamSnapshot {
            total_mb: 16_384,
            avail_mb: 4_096,
            load_pct: 75,
            commit_used_mb: 10_000,
            commit_limit_mb: 20_000,
            ..Default::default()
        };
        let long_name = "very_long_process_name_exceeding_thirty_two_chars.exe";
        ring.push_snapshot_with_top(&snap, long_name, 2048);
        let pts = ring.recent_points();
        assert_eq!(pts.len(), 1);
        assert_eq!(pts[0].ram_pct, 75);
        assert_eq!(pts[0].commit_pct, 50);
        assert_eq!(pts[0].top_mb, 2048);
        assert_eq!(pts[0].top_exe.chars().count(), MAX_TOP_EXE_CHARS);
    }
}
