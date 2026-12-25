use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ordered_key, strip_pet_prefix};

const BONDS_FILENAME: &str = "dynamic_bonds.json";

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
    }
}
