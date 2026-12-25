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

#[test]
fn test_dynamic_bond_store_normalization_tiers_and_persistence() {
    let tmp = std::env::temp_dir().join("desktop_pet_dynamic_bonds_test");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let mut store = DynamicBondStore::load(&tmp);
    assert_eq!(store.score("002_amiya", "003_kalts"), 0);
    assert_eq!(store.tier("002_amiya", "003_kalts"), BondTier::Acquaintance);
    assert_eq!(BondTier::Acquaintance.label(), "Acquaintance");

    // Self-pair or empty IDs are ignored
    assert_eq!(store.record_encounter("002_amiya", "ark:002_amiya#skin", 5), 0);
    assert_eq!(store.record_encounter("", "003_kalts", 5), 0);

    // Order-independent & prefix-stripped normalization
    assert_eq!(store.record_encounter("ark:002_amiya#1", "003_kalts", 6), 6);
    assert_eq!(store.record_encounter("003_kalts", "dyn_illust_002_amiya", 4), 10);
    assert_eq!(store.score("002_amiya", "003_kalts"), 10);
    assert_eq!(store.tier("003_kalts", "002_amiya"), BondTier::Comrades);
    assert_eq!(BondTier::Comrades.label(), "Comrades");

    assert_eq!(store.record_encounter("002_amiya", "003_kalts", 20), 30);
    assert_eq!(store.tier("002_amiya", "003_kalts"), BondTier::Trusted);
    assert_eq!(BondTier::Trusted.label(), "Trusted");

    assert_eq!(store.record_encounter("002_amiya", "003_kalts", 35), 65);
    assert_eq!(store.tier("002_amiya", "003_kalts"), BondTier::Inseparable);
    assert_eq!(BondTier::Inseparable.label(), "Inseparable");

    store.save();
    let reloaded = DynamicBondStore::load(&tmp);
    assert_eq!(reloaded.score("003_kalts", "002_amiya"), 65);
    assert_eq!(reloaded.tier("002_amiya", "003_kalts"), BondTier::Inseparable);

    let _ = std::fs::remove_dir_all(&tmp);
}
