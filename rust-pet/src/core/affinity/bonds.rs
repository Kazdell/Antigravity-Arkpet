use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{ordered_key, strip_pet_prefix};

const BONDS_FILENAME: &str = "dynamic_bonds.json";
static DYNAMIC_BONDS_REV: AtomicU64 = AtomicU64::new(1);

/// Monotonic revision bumped whenever `DynamicBondStore::save()` persists changes.
#[allow(dead_code)] // Wave B FE API (Sprint 4.5 / 7.2a)
#[inline]
pub fn dynamic_bonds_rev() -> u64 {
    DYNAMIC_BONDS_REV.load(Ordering::Acquire)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BondTier {
    Acquaintance,
    Comrades,
    Trusted,
    Inseparable,
}

impl BondTier {
    pub fn from_score(score: u32) -> Self {
        match score {
            0..=9 => Self::Acquaintance,
            10..=29 => Self::Comrades,
            30..=64 => Self::Trusted,
            _ => Self::Inseparable,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Acquaintance => "Acquaintance",
            Self::Comrades => "Comrades",
            Self::Trusted => "Trusted",
            Self::Inseparable => "Inseparable",
        }
    }

    /// Returns `(score, next_tier_threshold, ratio_0_to_1)` for progress bar display.
    /// `Inseparable` always returns ratio `1.0` (never divides by zero).
    #[allow(dead_code)] // Wave B FE API (Sprint 4.5)
    pub fn progress(score: u32) -> (u32, u32, f32) {
        match score {
            0..=9 => (score, 10, (score as f32 / 10.0).clamp(0.0, 1.0)),
            10..=29 => (score, 30, ((score - 10) as f32 / 20.0).clamp(0.0, 1.0)),
            30..=64 => (score, 65, ((score - 30) as f32 / 35.0).clamp(0.0, 1.0)),
            _ => (score, 65, 1.0),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct DynamicBondsFile {
    version: u32,
    pairs: BTreeMap<String, u32>,
}

#[derive(Debug, Clone, Default)]
pub struct DynamicBondStore {
    file_path: PathBuf,
    scores: BTreeMap<String, u32>,
}

impl DynamicBondStore {
    fn normalized_pair_key(pet_a: &str, pet_b: &str) -> Option<String> {
        let a = strip_pet_prefix(pet_a);
        let b = strip_pet_prefix(pet_b);
        if a.is_empty() || b.is_empty() || a == b {
            return None;
        }
        let (k1, k2) = ordered_key(&a, &b);
        Some(format!("{k1}::{k2}"))
    }

    pub fn load(dir: &Path) -> Self {
        let file_path = dir.join(BONDS_FILENAME);
        let mut store = Self {
            file_path: file_path.clone(),
            scores: BTreeMap::new(),
        };
        let Ok(raw) = std::fs::read_to_string(&file_path) else {
            return store;
        };
        match serde_json::from_str::<DynamicBondsFile>(&raw) {
            Ok(parsed) => {
                store.scores = parsed.pairs;
            }
            Err(e) => {
                crate::core::record_diagnostic(
                    "dynamic_bonds",
                    &format!("parse {} failed: {e}", file_path.display()),
                );
            }
        }
        store
    }

    pub fn record_encounter(&mut self, pet_a: &str, pet_b: &str, delta: u32) -> u32 {
        let Some(key) = Self::normalized_pair_key(pet_a, pet_b) else {
            return 0;
        };
        let entry = self.scores.entry(key).or_insert(0);
        *entry = entry.saturating_add(delta);
        *entry
    }

    pub fn score(&self, pet_a: &str, pet_b: &str) -> u32 {
        let Some(key) = Self::normalized_pair_key(pet_a, pet_b) else {
            return 0;
        };
        self.scores.get(&key).copied().unwrap_or(0)
    }

    pub fn tier(&self, pet_a: &str, pet_b: &str) -> BondTier {
        BondTier::from_score(self.score(pet_a, pet_b))
    }

    pub fn save(&self) {
        if self.file_path.as_os_str().is_empty() {
            return;
        }
        if let Some(parent) = self.file_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                crate::core::record_diagnostic(
                    "dynamic_bonds",
                    &format!("create_dir_all {} failed: {e}", parent.display()),
                );
                return;
            }
        }
        let payload = DynamicBondsFile {
            version: 1,
            pairs: self.scores.clone(),
        };
        let Ok(json) = serde_json::to_string_pretty(&payload) else {
            return;
        };
        let tmp_path = self.file_path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp_path, json.as_bytes()) {
            crate::core::record_diagnostic(
                "dynamic_bonds",
                &format!("write tmp {} failed: {e}", tmp_path.display()),
            );
            return;
        }
        if std::fs::rename(&tmp_path, &self.file_path).is_err() {
            let _ = std::fs::write(&self.file_path, json.as_bytes());
            let _ = std::fs::remove_file(&tmp_path);
        }
        DYNAMIC_BONDS_REV.fetch_add(1, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bond_tier_progress_bounds_and_inseparable() {
        assert_eq!(BondTier::progress(0), (0, 10, 0.0));
        assert_eq!(BondTier::progress(5), (5, 10, 0.5));
        assert_eq!(BondTier::progress(10), (10, 30, 0.0));
        assert_eq!(BondTier::progress(20), (20, 30, 0.5));
        assert_eq!(BondTier::progress(30), (30, 65, 0.0));
        let (s, next, ratio) = BondTier::progress(64);
        assert_eq!((s, next), (64, 65));
        assert!(ratio > 0.9 && ratio < 1.0);
        assert_eq!(BondTier::progress(65), (65, 65, 1.0));
        assert_eq!(BondTier::progress(999), (999, 65, 1.0));
    }

    #[test]
    fn test_dynamic_bonds_rev_bumps_on_save() {
        let dir = std::env::temp_dir().join(format!("arkpet_bonds_rev_{}", std::process::id()));
        let before = dynamic_bonds_rev();
        let mut store = DynamicBondStore::load(&dir);
        store.record_encounter("amiya", "kalts", 3);
        store.save();
        assert!(dynamic_bonds_rev() > before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
