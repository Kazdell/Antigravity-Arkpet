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

    pub fn canonical_key(&self, pet_id: &str) -> String {
        let exact = strip_pet_prefix(pet_id);
        if let Some(aliased) = self.aliases.get(&exact) {
            return aliased.clone();
        }
        if self.known_keys.contains(&exact) {
            return exact;
        }
        let base = PersonaStore::extract_base_char_key(pet_id);
        self.aliases.get(&base).cloned().unwrap_or(base)
    }

    pub fn find_pair(&self, id_a: &str, id_b: &str) -> Option<&AffinityPairSummary> {
        let ca = self.canonical_key(id_a);
        let cb = self.canonical_key(id_b);
        if ca.is_empty() || cb.is_empty() || ca == cb {
            return None;
        }
        let key = ordered_key(&ca, &cb);
        self.pair_index.get(&key).map(|&idx| &self.pairs[idx])
    }

    pub fn pick_pair_script_avoiding(
        &self,
        id_a: &str,
        id_b: &str,
        lang: &str,
        seed: u64,
        avoid_idx: Option<usize>,
    ) -> Option<(PairEncounterScript, usize)> {
        let pair = self.find_pair(id_a, id_b)?;
        let norm_lang = I18nStore::normalize_lang(lang);
        let has_any = |l: &&AffinityLangLines| !l.a.is_empty() || !l.b.is_empty();
        let lang_lines = pair
            .lines
            .get(norm_lang)
            .filter(has_any)
            .or_else(|| pair.lines.get("en").filter(has_any))
            .or_else(|| pair.lines.get("vi").filter(has_any))
            .or_else(|| pair.lines.get("zh").filter(has_any))
            .or_else(|| pair.lines.values().find(has_any))?;

        let count = lang_lines.a.len().max(lang_lines.b.len());
        if count == 0 {
            return None;
        }
        let mut idx = (seed as usize) % count;
        if count >= 2 && avoid_idx == Some(idx) {
            idx = (idx + 1) % count;
        }
        let pick_line = |v: &[String]| -> String {
            v.get(idx)
                .or_else(|| v.first())
                .cloned()
                .unwrap_or_default()
        };
        let ca = self.canonical_key(id_a);
        let a_is_first = ca == pair.a;

        let (line_a, line_b, particle_a, particle_b) = if a_is_first {
            (
                pick_line(&lang_lines.a),
                pick_line(&lang_lines.b),
                parse_particle_kind(&pair.a_particle, ParticleKind::Sparkle),
                parse_particle_kind(&pair.b_particle, ParticleKind::Ellipsis),
            )
        } else {
            (
                pick_line(&lang_lines.b),
                pick_line(&lang_lines.a),
                parse_particle_kind(&pair.b_particle, ParticleKind::Sparkle),
                parse_particle_kind(&pair.a_particle, ParticleKind::Ellipsis),
            )
        };

        Some((
            PairEncounterScript {
                pair_id: pair.pair_id.clone(),
                line_a,
                line_b,
                particle_a,
                particle_b,
                ending: EncounterEnding::from_str_lossy(&pair.ending),
            },
            idx,
        ))
    }

    pub fn pick_pair_script(
        &self,
        id_a: &str,
        id_b: &str,
        lang: &str,
        seed: u64,
    ) -> Option<PairEncounterScript> {
        self.pick_pair_script_avoiding(id_a, id_b, lang, seed, None)
            .map(|(script, _)| script)
    }

    pub fn squad_chemistry(&self, main_id: &str, companions: &[String]) -> Vec<SquadBond> {
        let mut bonds = Vec::new();
        let mut seen_pairs = HashSet::new();

        let mut push_bond = |left_id: &str, right_id: &str, is_main_link: bool| {
            let Some(pair) = self.find_pair(left_id, right_id) else {
                return;
            };
            if !seen_pairs.insert(ordered_key(&pair.a, &pair.b)) {
                return;
            }
            let left_canon = self.canonical_key(left_id);
            let (a_particle, b_particle) = if left_canon == pair.a {
                (pair.a_particle.clone(), pair.b_particle.clone())
            } else {
                (pair.b_particle.clone(), pair.a_particle.clone())
            };
            bonds.push(SquadBond {
                pair_id: pair.pair_id.clone(),
                left_id: left_id.to_string(),
                right_id: right_id.to_string(),
                category: pair.category.clone(),
                tone: pair.tone.clone(),
                a_particle,
                b_particle,
                is_main_link,
            });
        };

        for comp in companions {
            push_bond(main_id, comp, true);
        }
        for i in 0..companions.len() {
            for j in (i + 1)..companions.len() {
                push_bond(&companions[i], &companions[j], false);
            }
        }

        bonds
    }

    pub fn squad_circles(&self, main_id: &str, companions: &[String]) -> Vec<SquadCircle> {
        let mut members: Vec<(String, bool)> = Vec::new();
        let mut seen_canon = HashSet::new();
        for (raw, is_main) in std::iter::once((main_id, true))
            .chain(companions.iter().map(|c| (c.as_str(), false)))
        {
            let canon = self.canonical_key(raw);
            if canon.is_empty() || !seen_canon.insert(canon) {
                continue;
            }
            members.push((raw.to_string(), is_main));
        }
        let mut circles = Vec::new();
        for i in 0..members.len() {
            for j in (i + 1)..members.len() {
                let ij = self.find_pair(&members[i].0, &members[j].0).is_some();
                for k in (j + 1)..members.len() {
                    let ik = self.find_pair(&members[i].0, &members[k].0).is_some();
                    let jk = self.find_pair(&members[j].0, &members[k].0).is_some();
                    let bond_count = usize::from(ij) + usize::from(ik) + usize::from(jk);
                    if bond_count < 2 {
                        continue;
                    }
                    let (a, b, c) = if ij {
                        (&members[i].0, &members[j].0, &members[k].0)
                    } else if ik {
                        (&members[i].0, &members[k].0, &members[j].0)
                    } else {
                        (&members[j].0, &members[k].0, &members[i].0)
                    };
                    circles.push(SquadCircle {
                        ids: [a.clone(), b.clone(), c.clone()],
                        bond_count,
                        includes_main: members[i].1,
                    });
                }
            }
        }
        circles.sort_by(|x, y| {
            y.bond_count
                .cmp(&x.bond_count)
                .then_with(|| y.includes_main.cmp(&x.includes_main))
        });
        circles
    }
}

pub fn bond_badge_label(category: &str, tone: &str, lang: &str) -> String {
    let norm_lang = I18nStore::normalize_lang(lang);
    let cat_label = match (norm_lang, category) {
        ("en", "faction_bond") => "Faction Bond",
        ("en", "cross_alignment") => "Cross-Faction",
        ("en", "rivals_tension") => "Rivals",
        ("en", "boss_bonds") => "Adversaries",
        ("en", "collab_bond") => "Collab Bond",
        ("zh", "faction_bond") => "阵营羁绊",
        ("zh", "cross_alignment") => "跨阵营",
        ("zh", "rivals_tension") => "宿敌交锋",
        ("zh", "boss_bonds") => "首领宿缘",
        ("zh", "collab_bond") => "联动羁绊",
        (_, "faction_bond") => "Đồng đội",
        (_, "cross_alignment") => "Giao thoa",
        (_, "rivals_tension") => "Kỳ phùng",
        (_, "boss_bonds") => "Túc địch",
        (_, "collab_bond") => "Cộng tác",
        _ => category,
    };

    let tone_label = tone_badge_label(tone, norm_lang);
    if tone_label.is_empty() {
        cat_label.to_string()
    } else if cat_label.is_empty() {
        tone_label
    } else {
        format!("{cat_label} · {tone_label}")
    }
}

fn tone_badge_label(tone: &str, norm_lang: &str) -> String {
    if tone.is_empty() {
        return String::new();
    }
    let mapped = match (norm_lang, tone) {
        ("en", "mentor_ward") => Some("Mentor & Ward"),
        ("en", "warm_sisters") => Some("Warm Sisters"),
        ("en", "bickering_rivals") => Some("Bickering Rivals"),
        ("en", "bitter_hatred") => Some("Bitter Hatred"),
        ("en", "trusted_partners") => Some("Trusted Partners"),
        ("en", "sworn_partners") => Some("Sworn Partners"),
        ("en", "old_comrades") => Some("Old Comrades"),
        ("en", "old_colleagues") => Some("Old Colleagues"),
        ("en", "ancient_enemies") => Some("Ancient Enemies"),
        ("en", "deep_sea_bond") => Some("Deep Sea Bond"),
        ("en", "inseparable_bond") => Some("Inseparable"),
        ("en", "mutual_respect") => Some("Mutual Respect"),
        ("en", "mediator_tease") => Some("Mediator Tease"),
        ("zh", "mentor_ward") => Some("师徒"),
        ("zh", "warm_sisters") => Some("姐妹情深"),
        ("zh", "bickering_rivals") => Some("欢喜冤家"),
        ("zh", "bitter_hatred") => Some("深仇大恨"),
        ("zh", "trusted_partners") => Some("信赖搭档"),
        ("zh", "sworn_partners") => Some("生死之交"),
        ("zh", "old_comrades") => Some("昔日战友"),
        ("zh", "old_colleagues") => Some("旧日同僚"),
        ("zh", "ancient_enemies") => Some("宿世之敌"),
        ("zh", "deep_sea_bond") => Some("深海羁绊"),
        ("zh", "inseparable_bond") => Some("形影不离"),
        ("zh", "mutual_respect") => Some("惺惺相惜"),
        ("zh", "mediator_tease") => Some("打圆场"),
        (_, "mentor_ward") => Some("Sư đồ"),
        (_, "warm_sisters") => Some("Chị em"),
        (_, "bickering_rivals") => Some("Khắc khẩu"),
        (_, "bitter_hatred") => Some("Thù sâu"),
        (_, "trusted_partners") => Some("Tin cậy"),
        (_, "sworn_partners") => Some("Sinh tử"),
        (_, "old_comrades") => Some("Chiến hữu cũ"),
        (_, "old_colleagues") => Some("Đồng nghiệp cũ"),
        (_, "ancient_enemies") => Some("Thù truyền kiếp"),
        (_, "deep_sea_bond") => Some("Biển sâu"),
        (_, "inseparable_bond") => Some("Gắn bó"),
        (_, "mutual_respect") => Some("Tương kính"),
        (_, "mediator_tease") => Some("Hòa giải nhẹ"),
        _ => None,
    };
    if let Some(s) = mapped {
        return s.to_string();
    }
    tone.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_store() -> AffinityStore {
        let json = r#"{
            "version": 1,
            "aliases": {
                "1013_chen2": "010_chen",
                "1028_texas2": "102_texas",
                "15074_dqdght": "1513_dekght_2"
            },
            "pairs": [
                {
                    "pair_id": "002_amiya__003_kalts",
                    "a": "002_amiya",
                    "b": "003_kalts",
                    "category": "faction_bond",
                    "tone": "mentor_ward",
                    "ending": "SilentNod",
                    "a_particle": "sparkle",
                    "b_particle": "ellipsis"
                },
                {
                    "pair_id": "010_chen__102_texas",
                    "a": "010_chen",
                    "b": "102_texas",
                    "category": "cross_alignment",
                    "tone": "old_colleagues",
                    "ending": "SilentNod",
                    "a_particle": "music",
                    "b_particle": "sparkle"
                },
                {
                    "pair_id": "002_amiya__1513_dekght_2",
                    "a": "002_amiya",
                    "b": "1513_dekght_2",
                    "category": "boss_bonds",
                    "tone": "ancient_enemies",
                    "ending": "Standoff",
                    "a_particle": "exclamation",
                    "b_particle": "dark"
                }
            ]
        }"#;
        let parsed: AffinityPairsFile = serde_json::from_str(json).unwrap();
        AffinityStore::from_parsed(parsed)
    }

    #[test]
    fn test_load_missing_or_corrupt_returns_empty() {
        let missing = Path::new("Z:/nonexistent_rig_data_12345");
        let store = AffinityStore::load(missing);
        assert!(store.find_pair("002_amiya", "003_kalts").is_none());

        let tmp = std::env::temp_dir().join(format!("rust_pet_affinity_{}", std::process::id()));
        let ark_dir = tmp.join("ark-models");
        let _ = std::fs::create_dir_all(&ark_dir);
        let _ = std::fs::write(ark_dir.join("affinity_pairs.json"), "{not valid json");
        let corrupt = AffinityStore::load(&tmp);
        assert!(corrupt.find_pair("002_amiya", "003_kalts").is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_alias_resolution_and_symmetric_lookup() {
        let store = sample_store();
        assert_eq!(store.canonical_key("ark:1013_chen2#idle"), "010_chen");
        assert_eq!(store.canonical_key("15074_dqdght"), "1513_dekght_2");
        assert_eq!(store.canonical_key("ark:1513_dekght_2#skin"), "1513_dekght_2");

        let fwd = store.find_pair("1013_chen2", "ark:1028_texas2#1").unwrap();
        let rev = store.find_pair("102_texas", "010_chen").unwrap();
        assert_eq!(fwd.pair_id, "010_chen__102_texas");
        assert_eq!(fwd, rev);

        let boss = store.find_pair("15074_dqdght", "002_amiya").unwrap();
        assert_eq!(boss.pair_id, "002_amiya__1513_dekght_2");
    }

    #[test]
    fn test_self_pair_is_skipped() {
        let store = sample_store();
        assert!(store.find_pair("010_chen", "010_chen").is_none());
        assert!(store.find_pair("1013_chen2", "ark:010_chen#idle").is_none());
        assert!(store.find_pair("", "002_amiya").is_none());
    }

    #[test]
    fn test_squad_chemistry_dedup_and_main_link() {
        let store = sample_store();
        let companions = vec![
            "ark:003_kalts#1".to_string(),
            "1013_chen2".to_string(),
            "1028_texas2".to_string(),
            "003_kalts".to_string(),
        ];
        let bonds = store.squad_chemistry("002_amiya", &companions);
        assert_eq!(bonds.len(), 2);

        assert_eq!(bonds[0].pair_id, "002_amiya__003_kalts");
        assert!(bonds[0].is_main_link);
        assert_eq!(bonds[0].a_particle, "sparkle");
        assert_eq!(bonds[0].b_particle, "ellipsis");

        assert_eq!(bonds[1].pair_id, "010_chen__102_texas");
        assert!(!bonds[1].is_main_link);
        assert_eq!(bonds[1].a_particle, "music");
        assert_eq!(bonds[1].b_particle, "sparkle");
    }

    #[test]
    fn test_bond_badge_label_locales() {
        assert_eq!(bond_badge_label("faction_bond", "mentor_ward", "vi"), "Đồng đội · Sư đồ");
        assert_eq!(bond_badge_label("rivals_tension", "bickering_rivals", "en"), "Rivals · Bickering Rivals");
        assert_eq!(bond_badge_label("boss_bonds", "ancient_enemies", "zh"), "首领宿缘 · 宿世之敌");
        assert_eq!(bond_badge_label("collab_bond", "custom_tone", "en"), "Collab Bond · Custom Tone");
    }

    #[test]
    fn test_pick_pair_script_forward_swapped_and_fallback() {
        let json = r#"{
            "version": 1,
            "aliases": { "1052_kalts2": "003_kalts" },
            "pairs": [{
                "pair_id": "002_amiya__003_kalts",
                "a": "002_amiya",
                "b": "003_kalts",
                "category": "faction_bond",
                "tone": "mentor_ward",
                "ending": "SilentNod",
                "a_particle": "sparkle",
                "b_particle": "ellipsis",
                "lines": {
                    "vi": {
                        "a": ["Amiya-vi-0", "Amiya-vi-1"],
                        "b": ["Kalts-vi-0", "Kalts-vi-1"]
                    },
                    "en": {
                        "a": ["Amiya-en-0", "Amiya-en-1"],
                        "b": ["Kalts-en-0", "Kalts-en-1"]
                    }
                }
            }]
        }"#;
        let parsed: AffinityPairsFile = serde_json::from_str(json).unwrap();
        let store = AffinityStore::from_parsed(parsed);

        let fwd = store.pick_pair_script("002_amiya", "1052_kalts2", "vi", 1).unwrap();
        assert_eq!(fwd.pair_id, "002_amiya__003_kalts");
        assert_eq!(fwd.line_a, "Amiya-vi-1");
        assert_eq!(fwd.line_b, "Kalts-vi-1");
        assert_eq!(fwd.particle_a, ParticleKind::Sparkle);
        assert_eq!(fwd.particle_b, ParticleKind::Ellipsis);
        assert_eq!(fwd.ending, EncounterEnding::SilentNod);

        let rev = store.pick_pair_script("1052_kalts2", "002_amiya", "zh", 0).unwrap();
        // zh missing -> falls back to en; swapped order aligns Kalts as line_a and Amiya as line_b
        assert_eq!(rev.line_a, "Kalts-en-0");
        assert_eq!(rev.line_b, "Amiya-en-0");
        assert_eq!(rev.particle_a, ParticleKind::Ellipsis);
        assert_eq!(rev.particle_b, ParticleKind::Sparkle);

        assert_eq!(EncounterEnding::from_str_lossy("SitTogether"), EncounterEnding::SitTogether);
        assert_eq!(EncounterEnding::from_str_lossy("TurnAndPart"), EncounterEnding::TurnAndPart);
        assert_eq!(EncounterEnding::from_str_lossy("FlinchRetreat"), EncounterEnding::FlinchRetreat);
        assert_eq!(EncounterEnding::from_str_lossy("Unknown"), EncounterEnding::SilentNod);
    }

    #[test]
    fn test_additive_extension_loading_and_tolerant_schema() {
        let tmp = std::env::temp_dir().join(format!("rust_pet_aff_ext_{}", std::process::id()));
        let ark_dir = tmp.join("ark-models");
        let ext_dir = ark_dir.join("affinity");
        let _ = std::fs::create_dir_all(&ext_dir);

        let base_json = r#"{
            "aliases": { "1013_chen2": "010_chen" },
            "pairs": [{
                "pair_id": "010_chen__102_texas",
                "a": "010_chen",
                "b": "102_texas",
                "category": "cross_alignment",
                "tone": "old_colleagues",
                "ending": "SilentNod",
                "a_particle": "sparkle",
                "b_particle": "ellipsis",
                "lines": { "en": { "a": ["Base A"], "b": ["Base B"] } }
            }]
        }"#;
        let extra_json = r#"{
            "aliases": { "1028_texas2": "102_texas" },
            "pairs": [{
                "a": "102_texas",
                "b": "010_chen",
                "ending": "SitTogether",
                "future_field": "ignored_cleanly",
                "a_clip": "special",
                "lines": { "vi": { "a": ["Texas vi"], "b": ["Chen vi"] } }
            }]
        }"#;
        let batch_json = r#"{
            "pairs": [{
                "pair_id": "999_new__888_future",
                "a": "999_new",
                "b": "888_future",
                "category": "future_category",
                "tone": "future_tone",
                "ending": "FutureEnding",
                "a_particle": "future_particle",
                "b_particle": "heart",
                "lines": { "en": { "a": ["Single-sided line"] } }
            }]
        }"#;

        let _ = std::fs::write(ark_dir.join("affinity_pairs.json"), base_json);
        let _ = std::fs::write(ark_dir.join("affinity_pairs_extra.json"), extra_json);
        let _ = std::fs::write(ext_dir.join("01_future_batch.json"), batch_json);

        let store = AffinityStore::load(&tmp);
        // Additive alias + override ending + swapped-order lines merged cleanly
        let s1 = store.pick_pair_script("1013_chen2", "1028_texas2", "vi", 0).unwrap();
        assert_eq!(s1.ending, EncounterEnding::SitTogether);
        assert_eq!(s1.line_a, "Chen vi");
        assert_eq!(s1.line_b, "Texas vi");

        // Unknown fields/category/tone/ending/particle & single-sided line list never fail
        let s2 = store.pick_pair_script("999_new", "888_future", "zh", 0).unwrap();
        assert_eq!(s2.ending, EncounterEnding::SilentNod);
        assert_eq!(s2.particle_a, ParticleKind::Sparkle);
        assert_eq!(s2.particle_b, ParticleKind::Heart);
        assert_eq!(s2.line_a, "Single-sided line");
        assert_eq!(s2.line_b, "");

        // Future aliases defined in a later file resolve pairs from earlier files too + custom locale
        let later_alias_json = r#"{
            "aliases": { "999_alt": "999_new" },
            "pairs": [{
                "a": "999_new",
                "b": "777_omitted_id",
                "lines": { "ja": { "a": ["Konnichiwa"], "b": ["Ohayo"] } }
            }, {
                "a": "999_new",
                "b": "666_empty_override_safe",
                "lines": { "en": { "a": ["Keep me"], "b": ["Keep me too"] } }
            }]
        }"#;
        let empty_override_json = r#"{
            "pairs": [{
                "a": "999_new",
                "b": "666_empty_override_safe",
                "lines": { "en": { "a": [], "b": [] } }
            }]
        }"#;
        let _ = std::fs::write(ext_dir.join("02_later_alias.json"), later_alias_json);
        let _ = std::fs::write(ext_dir.join("03_empty_lines.json"), empty_override_json);
        let store2 = AffinityStore::load(&tmp);
        assert!(store2.find_pair("999_alt", "888_future").is_some());
        let s_ja = store2.pick_pair_script("999_alt", "777_omitted_id", "en", 0).unwrap();
        assert_eq!(s_ja.line_a, "Konnichiwa");
        let s_keep = store2.pick_pair_script("999_new", "666_empty_override_safe", "en", 0).unwrap();
        assert_eq!(s_keep.line_a, "Keep me");
        let bonds = store2.squad_chemistry("999_new", &["777_omitted_id".into(), "666_empty_override_safe".into()]);
        assert_eq!(bonds.len(), 2);
        let circles = store2.squad_circles("999_new", &["777_omitted_id".into(), "666_empty_override_safe".into()]);
        assert_eq!(circles.len(), 1);
        assert_eq!(circles[0].bond_count, 2);
        assert!(circles[0].includes_main);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
