#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Deserialize;

use crate::core::i18n::I18nStore;
use crate::core::persona::{ParticleKind, PersonaStore};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AffinityLangLines {
    pub a: Vec<String>,
    pub b: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncounterEnding {
    SitTogether,
    TurnAndPart,
    FlinchRetreat,
    SilentNod,
}

impl EncounterEnding {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim() {
            "SitTogether" => Self::SitTogether,
            "TurnAndPart" => Self::TurnAndPart,
            "FlinchRetreat" => Self::FlinchRetreat,
            _ => Self::SilentNod,
        }
    }
}

pub fn parse_particle_kind(s: &str, fallback: ParticleKind) -> ParticleKind {
    match s.trim().to_ascii_lowercase().as_str() {
        "heart" => ParticleKind::Heart,
        "sparkle" => ParticleKind::Sparkle,
        "music_note" | "music" => ParticleKind::MusicNote,
        "ellipsis" => ParticleKind::Ellipsis,
        "sweat_drop" => ParticleKind::SweatDrop,
        "anger_mark" => ParticleKind::AngerMark,
        "exclaim" | "exclamation" => ParticleKind::Exclaim,
        "tech_pulse" => ParticleKind::TechPulse,
        "dark_sigil" | "dark" => ParticleKind::DarkSigil,
        _ => fallback,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairEncounterScript {
    pub pair_id: String,
    pub line_a: String,
    pub line_b: String,
    pub particle_a: ParticleKind,
    pub particle_b: ParticleKind,
    pub ending: EncounterEnding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AffinityPairSummary {
    pub pair_id: String,
    pub a: String,
    pub b: String,
    pub category: String,
    pub tone: String,
    pub ending: String,
    pub a_particle: String,
    pub b_particle: String,
    pub lines: HashMap<String, AffinityLangLines>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SquadBond {
    pub pair_id: String,
    pub left_id: String,
    pub right_id: String,
    pub category: String,
    pub tone: String,
    pub a_particle: String,
    pub b_particle: String,
    pub is_main_link: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SquadCircle {
    pub ids: [String; 3],
    pub bond_count: usize,
    pub includes_main: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AffinityPairRaw {
    pair_id: String,
    a: String,
    b: String,
    category: String,
    tone: String,
    ending: String,
    a_particle: String,
    b_particle: String,
    lines: HashMap<String, AffinityLangLines>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AffinityPairsFile {
    aliases: HashMap<String, String>,
    pairs: Vec<AffinityPairRaw>,
}

#[derive(Debug, Clone, Default)]
pub struct AffinityStore {
    aliases: HashMap<String, String>,
    known_keys: HashSet<String>,
    pairs: Vec<AffinityPairSummary>,
    pair_index: HashMap<(String, String), usize>,
}

fn ordered_key(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

fn strip_pet_prefix(raw_id: &str) -> String {
    let s = raw_id.trim();
    let s = s.strip_prefix("ark:").unwrap_or(s);
    let left = s.split('#').next().unwrap_or(s);
    left.strip_prefix("dyn_illust_").unwrap_or(left).to_string()
}

impl AffinityStore {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn load(rig_data: &Path) -> Self {
        let mut paths = Vec::new();
        let ark_dir = rig_data.join("ark-models");
        paths.push(ark_dir.join("affinity_pairs.json"));
        paths.push(ark_dir.join("affinity_pairs_extra.json"));

        let ext_dir = ark_dir.join("affinity");
        if let Ok(entries) = std::fs::read_dir(&ext_dir) {
            let mut files: Vec<std::path::PathBuf> = entries
                .filter_map(|e| e.ok().map(|de| de.path()))
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|s| s.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                })
                .collect();
            files.sort();
            paths.extend(files);
        }

        let mut parsed_files = Vec::new();
        for p in paths {
            if !p.exists() {
                continue;
            }
            let txt = match std::fs::read_to_string(&p) {
                Ok(s) => s,
                Err(e) => {
                    crate::core::record_diagnostic(
                        "affinity",
                        &format!("read {} failed: {e}", p.display()),
                    );
                    continue;
                }
            };
            match serde_json::from_str::<AffinityPairsFile>(&txt) {
                Ok(parsed) => parsed_files.push(parsed),
                Err(e) => {
                    crate::core::record_diagnostic(
                        "affinity",
                        &format!("parse {} failed: {e}", p.display()),
                    );
                }
            }
        }

        let mut store = Self::empty();
        for f in &parsed_files {
            store.merge_aliases(&f.aliases);
        }
        for f in parsed_files {
            store.merge_pairs(f.pairs);
        }
        store
    }

    fn from_parsed(parsed: AffinityPairsFile) -> Self {
        let mut store = Self::empty();
        store.merge_aliases(&parsed.aliases);
        store.merge_pairs(parsed.pairs);
        store
    }

    fn merge_aliases(&mut self, aliases: &HashMap<String, String>) {
        for (k, v) in aliases {
            let ck = strip_pet_prefix(k);
            let cv = strip_pet_prefix(v);
            if !ck.is_empty() && !cv.is_empty() {
                self.aliases.insert(ck, cv);
            }
        }
    }

    fn resolve_raw_key(&self, raw_id: &str) -> String {
        let cleaned = strip_pet_prefix(raw_id);
        self.aliases.get(&cleaned).cloned().unwrap_or(cleaned)
    }

    fn merge_pairs(&mut self, pairs: Vec<AffinityPairRaw>) {
        for raw in pairs {
            let a = self.resolve_raw_key(&raw.a);
            let b = self.resolve_raw_key(&raw.b);
            if a.is_empty() || b.is_empty() || a == b {
                continue;
            }
            self.known_keys.insert(a.clone());
            self.known_keys.insert(b.clone());
            let key = ordered_key(&a, &b);
            let fallback_id = if raw.pair_id.trim().is_empty() {
                format!("{}_{}", key.0, key.1)
            } else {
                raw.pair_id
            };

            if let Some(&idx) = self.pair_index.get(&key) {
                let existing = &mut self.pairs[idx];
                let same_order = existing.a == a;
                if !fallback_id.is_empty() && existing.pair_id.is_empty() {
                    existing.pair_id = fallback_id;
                }
                if !raw.category.is_empty() {
                    existing.category = raw.category;
                }
                if !raw.tone.is_empty() {
                    existing.tone = raw.tone;
                }
                if !raw.ending.is_empty() {
                    existing.ending = raw.ending;
                }
                let (pa, pb) = if same_order {
                    (raw.a_particle, raw.b_particle)
                } else {
                    (raw.b_particle, raw.a_particle)
                };
                if !pa.is_empty() {
                    existing.a_particle = pa;
                }
                if !pb.is_empty() {
                    existing.b_particle = pb;
                }
                for (lang_key, lang_lines) in raw.lines {
                    if lang_lines.a.is_empty() && lang_lines.b.is_empty() {
                        continue;
                    }
                    let aligned = if same_order {
                        lang_lines
                    } else {
                        AffinityLangLines {
                            a: lang_lines.b,
                            b: lang_lines.a,
                        }
                    };
                    if let Some(prev) = existing.lines.get_mut(&lang_key) {
                        for line in aligned.a {
                            if !line.trim().is_empty() && !prev.a.contains(&line) {
                                prev.a.push(line);
                            }
                        }
                        for line in aligned.b {
                            if !line.trim().is_empty() && !prev.b.contains(&line) {
                                prev.b.push(line);
                            }
                        }
                    } else {
                        existing.lines.insert(lang_key, aligned);
                    }
                }
            } else {
                let idx = self.pairs.len();
                self.pairs.push(AffinityPairSummary {
                    pair_id: fallback_id,
                    a,
                    b,
                    category: raw.category,
                    tone: raw.tone,
                    ending: raw.ending,
                    a_particle: raw.a_particle,
                    b_particle: raw.b_particle,
                    lines: raw.lines,
                });
                self.pair_index.insert(key, idx);
            }
        }
    }
}

mod bonds;
mod matcher;
#[cfg(test)]
mod tests;

pub use bonds::*;
pub use matcher::bond_badge_label;
