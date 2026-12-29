use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::ser::SerializeSeq;
use serde::Serialize;

fn serialize_arc_vec<S: serde::Serializer>(
    items: &[Arc<CatalogVariant>],
    s: S,
) -> Result<S::Ok, S::Error> {
    let mut seq = s.serialize_seq(Some(items.len()))?;
    for item in items {
        seq.serialize_element(item.as_ref())?;
    }
    seq.end()
}
use serde_json::Value;

use crate::core::i18n::I18nStore;
use crate::core::{read_json_value, safe_ark_key};
use crate::engine::catalog_scan::{scan_cached_rigs, scan_image_dir};
#[cfg(feature = "perf_probe")]
use crate::engine::catalog_scan::scan_cached_rigs_seq;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogVariant {
    pub id: String,
    pub ark_key: String,
    pub safe_key: String,
    pub kind: String,
    pub series: String,
    pub name: String,
    pub rarity: i32,
    pub skin_label: String,
    pub is_default: bool,
    pub is_custom: bool,
    pub is_baked: bool,
    pub has_thumb: bool,
    pub search_text: String,
    #[serde(skip)]
    pub avatar_path: Option<PathBuf>,
    #[serde(skip)]
    pub portrait_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogGroup {
    pub group_id: String,
    pub series: String,
    pub name: String,
    pub rarity: i32,
    pub is_custom: bool,
    pub any_baked: bool,
    pub search_text: String,
    #[serde(serialize_with = "serialize_arc_vec")]
    pub variants: Vec<Arc<CatalogVariant>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCatalog {
    pub lang: String,
    pub operator_groups: Vec<CatalogGroup>,
    pub boss_groups: Vec<CatalogGroup>,
    #[serde(serialize_with = "serialize_arc_vec")]
    pub baked_items: Vec<Arc<CatalogVariant>>,
    #[serde(skip)]
    pub by_id: HashMap<String, Arc<CatalogVariant>>,
    #[serde(skip)]
    pub by_safe_key: HashMap<String, String>,
}

impl PublicCatalog {
    /// O(1) lookup by canonical id, `ark:` alias, safe_key or ark_key.
    pub fn find_variant(&self, pet_id: &str) -> Option<&CatalogVariant> {
        if let Some(v) = self.by_id.get(pet_id) {
            return Some(v.as_ref());
        }
        let raw = pet_id.strip_prefix("ark:").unwrap_or(pet_id);
        if let Some(v) = self.by_id.get(&format!("ark:{raw}")) {
            return Some(v.as_ref());
        }
        self.by_safe_key.get(raw).and_then(|id| self.by_id.get(id).map(AsRef::as_ref))
    }
}

fn index_by_safe_key(by_id: &HashMap<String, Arc<CatalogVariant>>) -> HashMap<String, String> {
    let mut out = HashMap::with_capacity(by_id.len() * 2);
    for v in by_id.values() {
        out.entry(v.safe_key.clone()).or_insert_with(|| v.id.clone());
        if v.ark_key != v.safe_key {
            out.entry(v.ark_key.clone()).or_insert_with(|| v.id.clone());
        }
    }
    out
}

fn parse_rarity(tags: &[Value]) -> i32 {
    tags.iter()
        .filter_map(|t| t.as_str()?.strip_prefix("Rarity_")?.parse::<i32>().ok())
        .next()
        .map_or(4, |n| n.clamp(1, 6))
}

fn default_skin_label(lc: &str) -> String {
    match lc {
        "en" => "Default".into(),
        "zh" => "默认服装".into(),
        _ => "Mặc định".into(),
    }
}

fn build_sorted_brand_keys(overrides: &Value) -> Vec<(&str, &Value)> {
    let Some(brands) = overrides.get("skinBrands").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    // Longest key first so specific series like "0011/飙" match before "0011".
    let mut pairs: Vec<(&str, &Value)> = brands.iter().map(|(k, v)| (k.as_str(), v)).collect();
    pairs.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
    pairs
}

fn find_brand_skin_label_sorted(
    raw_name: &str,
    sorted_brands: &[(&str, &Value)],
    lc: &str,
) -> Option<String> {
    let target = if lc == "vi" { "vi" } else { "en" };
    for &(zh_k, val) in sorted_brands {
        if !raw_name.contains(zh_k) {
            continue;
        }
        if let Some(lbl) = val.get(target).or_else(|| val.get("en")).and_then(|v| v.as_str()) {
            let suffix = raw_name
                .split('/')
                .nth(1)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !lbl.contains(s));
            return Some(match suffix {
                Some(s) => format!("{lbl} / {s}"),
                None => lbl.to_string(),
            });
        }
    }
    None
}

fn resolve_skin_label_with_brands(
    key: &str,
    entry: &Value,
    is_default: bool,
    ark_i18n: &Value,
    sorted_brands: &[(&str, &Value)],
    lc: &str,
) -> String {
    if is_default {
        return default_skin_label(lc);
    }
    let raw_name = entry
        .get("skinGroupName")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| key.split('#').next().unwrap_or(key));

    if lc == "zh" {
        return raw_name.to_string();
    }
    let official_en = ark_i18n
        .get("skinNames")
        .or_else(|| ark_i18n.get("skins"))
        .and_then(|s| s.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !official_en.is_empty() {
        return official_en.to_string();
    }
    let group_id = entry.get("skinGroupId").and_then(|v| v.as_str()).unwrap_or("");
    if !group_id.is_empty() {
        if let Some(gen) = ark_i18n.get("skinGroupEn").and_then(|g| g.get(group_id)).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            return gen.to_string();
        }
    }
    find_brand_skin_label_sorted(raw_name, sorted_brands, lc).unwrap_or_else(|| raw_name.to_string())
}

#[cfg(test)]
fn resolve_skin_label(
    key: &str,
    entry: &Value,
    is_default: bool,
    ark_i18n: &Value,
    overrides: &Value,
    lc: &str,
) -> String {
    let sorted = build_sorted_brand_keys(overrides);
    resolve_skin_label_with_brands(key, entry, is_default, ark_i18n, &sorted, lc)
}

struct ArkCatalogCtx<'a> {
    lc: &'a str,
    cached_rigs: &'a HashSet<String>,
    thumbs_map: &'a HashMap<String, PathBuf>,
    avatars_map: &'a HashMap<String, PathBuf>,
    ark_i18n: &'a Value,
    overrides: &'a Value,
    sorted_brands: Vec<(&'a str, &'a Value)>,
}

struct CatalogAccumulator {
    by_id: HashMap<String, Arc<CatalogVariant>>,
    op_groups: HashMap<String, CatalogGroup>,
    boss_groups: HashMap<String, CatalogGroup>,
    baked_items: Vec<Arc<CatalogVariant>>,
}

fn resolve_boss_names(
    key: &str,
    name_zh: &str,
    appell: &str,
    i18n_bosses: Option<&Value>,
    ov_bosses: Option<&Value>,
) -> (String, String) {
    let ov = ov_bosses.and_then(|m| m.get(name_zh));
    let gb = i18n_bosses.and_then(|m| m.get(key)).and_then(|v| v.as_str()).unwrap_or("");
    let fallback = if !appell.is_empty() { appell } else { name_zh };
    let en = if !gb.is_empty() {
        gb
    } else {
        ov.and_then(|o| o.get("en")).and_then(|v| v.as_str()).unwrap_or(fallback)
    };
    let vi = ov
        .and_then(|o| o.get("vi"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(en);
    (en.to_string(), vi.to_string())
}

fn pick_localized_name(lc: &str, name_zh: &str, name_en: &str, name_vi: &str) -> String {
    match lc {
        "zh" => name_zh.to_string(),
        "en" => name_en.to_string(),
        _ => name_vi.to_string(),
    }
}

fn push_ark_variant(
    acc: &mut CatalogAccumulator,
    is_op: bool,
    series: &str,
    name_en: &str,
    display_name: String,
    variant: CatalogVariant,
) {
    let bucket = if is_op { &mut acc.op_groups } else { &mut acc.boss_groups };
    let gkey = name_en.to_ascii_lowercase();
    let grp = bucket.entry(gkey.clone()).or_insert_with(|| CatalogGroup {
        group_id: format!("{series}:{gkey}"),
        series: series.into(),
        name: display_name,
        rarity: variant.rarity,
        is_custom: false,
        any_baked: false,
        search_text: String::new(),
        variants: Vec::new(),
    });
    if variant.rarity > grp.rarity {
        grp.rarity = variant.rarity;
    }
    grp.variants.push(Arc::new(variant));
}

fn process_ark_entry(
    key: &String,
    entry: &Value,
    ctx: &ArkCatalogCtx<'_>,
    acc: &mut CatalogAccumulator,
) {
    let etype = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let tags = entry.get("sortTags").and_then(|v| v.as_array()).map_or(&[][..], Vec::as_slice);
    let is_op = etype == "Operator";
    let is_boss = etype == "Enemy" && tags.iter().any(|t| t.as_str() == Some("EnemyBoss"));
    if !is_op && !is_boss {
        return;
    }

    let pid = format!("ark:{key}");
    let skey = safe_ark_key(key);
    let name_zh = entry.get("name").and_then(|v| v.as_str()).unwrap_or(key).trim();
    let appell = entry.get("appellation").and_then(|v| v.as_str()).unwrap_or("");

    let (name_en, name_vi) = if is_op {
        let en = ctx
            .ark_i18n
            .get("operators")
            .and_then(|m| m.get(key))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| (!appell.is_empty()).then_some(appell))
            .unwrap_or(name_zh);
        (en.to_string(), en.to_string())
    } else {
        resolve_boss_names(
            key,
            name_zh,
            appell,
            ctx.ark_i18n.get("bosses"),
            ctx.overrides.get("bosses"),
        )
    };

    let display_name = pick_localized_name(ctx.lc, name_zh, &name_en, &name_vi);
    let is_default = entry.get("style").and_then(|v| v.as_str()) == Some("BuildingDefault")
        || entry.get("skinGroupId").and_then(|v| v.as_str()) == Some("DEFAULT")
        || !key.contains('#');

    let skin_label = if is_op {
        resolve_skin_label_with_brands(key, entry, is_default, ctx.ark_i18n, &ctx.sorted_brands, ctx.lc)
    } else {
        default_skin_label(ctx.lc)
    };

    let rarity = parse_rarity(tags);
    let is_ready = ctx.cached_rigs.contains(&skey);
    let avatar_path = ctx.thumbs_map.get(&skey).cloned();
    let portrait_path = ctx.avatars_map.get(&skey).cloned();
    let series = if is_op { "ark-op" } else { "ark-boss" };
    let search_text = format!("{name_en} {name_vi} {name_zh} {key} {skin_label}").to_ascii_lowercase();

    let variant = CatalogVariant {
        id: pid,
        ark_key: key.clone(),
        safe_key: skey,
        kind: "spine".into(),
        series: series.into(),
        name: display_name.clone(),
        rarity,
        skin_label,
        is_default,
        is_custom: false,
        is_baked: is_ready,
        has_thumb: avatar_path.is_some() || portrait_path.is_some(),
        search_text,
        avatar_path,
        portrait_path,
    };

    push_ark_variant(acc, is_op, series, &name_en, display_name, variant);
}

fn collect_ark_models(raw_index: &Value, ctx: &ArkCatalogCtx<'_>, acc: &mut CatalogAccumulator) {
    let Some(data_map) = raw_index.get("data").and_then(|v| v.as_object()) else {
        return;
    };
    for (key, entry) in data_map {
        process_ark_entry(key, entry, ctx, acc);
    }
}

fn collect_custom_models(custom_raw: &Value, ctx: &ArkCatalogCtx<'_>, acc: &mut CatalogAccumulator) {
    let Some(arr) = custom_raw.as_array() else {
        return;
    };
    let skin_lbl = match ctx.lc {
        "zh" => "自定义",
        "en" => "Custom",
        _ => "Tùy chỉnh",
    };
    for cm in arr {
        let Some(key) = cm.get("arkKey").and_then(|v| v.as_str()) else { continue };
        let skey = safe_ark_key(key);
        let pid = format!("ark:{key}");
        let cname = cm.get("name").and_then(|v| v.as_str()).unwrap_or(key).trim().to_string();
        let is_ready = ctx.cached_rigs.contains(&skey);
        let avatar_path = ctx.thumbs_map.get(&skey).cloned();
        let portrait_path = ctx.avatars_map.get(&skey).cloned();
        let variant = CatalogVariant {
            id: pid.clone(),
            ark_key: key.to_string(),
            safe_key: skey.clone(),
            kind: "spine".into(),
            series: "custom".into(),
            name: cname.clone(),
            rarity: 7,
            skin_label: skin_lbl.into(),
            is_default: true,
            is_custom: true,
            is_baked: is_ready,
            has_thumb: avatar_path.is_some() || portrait_path.is_some(),
            search_text: format!("{cname} {key} custom spine").to_ascii_lowercase(),
            avatar_path,
            portrait_path,
        };
        let _ = pid;
        let search_text = variant.search_text.clone();
        acc.op_groups.insert(
            format!("custom:{skey}"),
            CatalogGroup {
                group_id: format!("custom:{skey}"),
                series: "custom".into(),
                name: format!("★ {cname}"),
                rarity: 7,
                is_custom: true,
                any_baked: is_ready,
                search_text,
                variants: vec![Arc::new(variant)],
            },
        );
    }
}

fn format_boss_variant_label(lc: &str, idx: usize, ark_key: &str) -> String {
    if idx == 0 {
        return default_skin_label(lc);
    }
    let form_word = match lc {
        "en" => "Form",
        "zh" => "形态",
        _ => "Dạng",
    };
    if ark_key.ends_with("_s") {
        return format!("{form_word} S");
    }
    format!("{form_word} {}", idx + 1)
}

fn cmp_ascii_ci(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

fn finalize_ark_groups(
    map: HashMap<String, CatalogGroup>,
    lc: &str,
    is_boss: bool,
    by_id: &mut HashMap<String, Arc<CatalogVariant>>,
    baked_items: &mut Vec<Arc<CatalogVariant>>,
) -> Vec<CatalogGroup> {
    let mut out: Vec<CatalogGroup> = map.into_values().collect();
    for g in &mut out {
        g.variants.sort_by(|a, b| {
            (!a.is_default)
                .cmp(&(!b.is_default))
                .then((!a.is_baked).cmp(&(!b.is_baked)))
                .then(a.ark_key.cmp(&b.ark_key))
                .then_with(|| cmp_ascii_ci(&a.skin_label, &b.skin_label))
        });
        if is_boss {
            for (idx, v) in g.variants.iter_mut().enumerate() {
                if let Some(vm) = Arc::get_mut(v) {
                    vm.is_default = idx == 0;
                    vm.skin_label = format_boss_variant_label(lc, idx, &vm.ark_key);
                }
            }
        }
        for v in &g.variants {
            if v.is_baked {
                baked_items.push(Arc::clone(v));
            }
            by_id.insert(v.id.clone(), Arc::clone(v));
        }
        g.any_baked = g.variants.iter().any(|v| v.is_baked);
        g.search_text = g
            .variants
            .iter()
            .map(|v| v.search_text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
    }
    out.sort_by(|a, b| b.rarity.cmp(&a.rarity).then_with(|| cmp_ascii_ci(&a.name, &b.name)));
    out
}

fn load_catalog_with_rigs<F>(rig_data: &Path, app_root: &Path, lang: &str, scan_rigs: F) -> PublicCatalog
where
    F: Fn(&Path) -> HashSet<String> + Sync,
{
    let lc = I18nStore::normalize_lang(lang);
    let ark_dir = rig_data.join("ark-models");
    let cache_dir = ark_dir.join("cache");
    let thumbs_dir = ark_dir.join("thumbs");
    let avatars_dir = ark_dir.join("avatars");

    let (raw_index, ark_i18n, custom_raw, overrides, cached_rigs, thumbs_map, avatars_map) =
        std::thread::scope(|s| {
            let t_raw = s.spawn(|| read_json_value(&ark_dir.join("models_data.json")));
            let t_i18n = s.spawn(|| read_json_value(&ark_dir.join("ark_i18n_en.json")));
            let t_custom = s.spawn(|| read_json_value(&ark_dir.join("custom_models.json")));
            let t_over = s.spawn(|| read_json_value(&app_root.join("i18n").join("ark-overrides.json")));
            let t_rigs = s.spawn(|| scan_rigs(&cache_dir));
            let t_thumbs = s.spawn(|| scan_image_dir(&thumbs_dir));
            let t_avatars = s.spawn(|| scan_image_dir(&avatars_dir));
            (
                t_raw.join().unwrap_or(Value::Null),
                t_i18n.join().unwrap_or(Value::Null),
                t_custom.join().unwrap_or(Value::Null),
                t_over.join().unwrap_or(Value::Null),
                t_rigs.join().unwrap_or_default(),
                t_thumbs.join().unwrap_or_default(),
                t_avatars.join().unwrap_or_default(),
            )
        });

    let ctx = ArkCatalogCtx {
        lc,
        cached_rigs: &cached_rigs,
        thumbs_map: &thumbs_map,
        avatars_map: &avatars_map,
        ark_i18n: &ark_i18n,
        overrides: &overrides,
        sorted_brands: build_sorted_brand_keys(&overrides),
    };
    let mut acc = CatalogAccumulator {
        by_id: HashMap::new(),
        op_groups: HashMap::new(),
        boss_groups: HashMap::new(),
        baked_items: Vec::new(),
    };

    collect_ark_models(&raw_index, &ctx, &mut acc);
    collect_custom_models(&custom_raw, &ctx, &mut acc);

    let operator_groups =
        finalize_ark_groups(acc.op_groups, lc, false, &mut acc.by_id, &mut acc.baked_items);
    let boss_groups =
        finalize_ark_groups(acc.boss_groups, lc, true, &mut acc.by_id, &mut acc.baked_items);

    let by_safe_key = index_by_safe_key(&acc.by_id);
    PublicCatalog {
        lang: lc.to_string(),
        operator_groups,
        boss_groups,
        baked_items: acc.baked_items,
        by_id: acc.by_id,
        by_safe_key,
    }
}

pub fn load_catalog(rig_data: &Path, app_root: &Path, lang: &str) -> PublicCatalog {
    load_catalog_with_rigs(rig_data, app_root, lang, scan_cached_rigs)
}

#[cfg(feature = "perf_probe")]
pub fn load_catalog_baseline(rig_data: &Path, app_root: &Path, lang: &str) -> PublicCatalog {
    load_catalog_with_rigs(rig_data, app_root, lang, scan_cached_rigs_seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_find_variant_canonical_ark_and_aliases() {
        let entries = vec![
            CatalogVariant {
                id: "ark:char_002_amiya".into(),
                ark_key: "char_002_amiya".into(),
                safe_key: "char_002_amiya".into(),
                kind: "spine".into(),
                series: "ark-op".into(),
                name: "Amiya".into(),
                rarity: 5,
                skin_label: "Default".into(),
                is_default: true,
                is_custom: false,
                is_baked: true,
                has_thumb: false,
                search_text: "amiya".into(),
                avatar_path: None,
                portrait_path: None,
            },
            CatalogVariant {
                id: "ark:char_1037_texas2#winter#1".into(),
                ark_key: "char_1037_texas2#winter#1".into(),
                safe_key: "char_1037_texas2_winter_1".into(),
                kind: "spine".into(),
                series: "ark-op".into(),
                name: "Texas the Omertosa".into(),
                rarity: 6,
                skin_label: "Winter".into(),
                is_default: false,
                is_custom: false,
                is_baked: false,
                has_thumb: false,
                search_text: "texas winter".into(),
                avatar_path: None,
                portrait_path: None,
            },
        ];
        let by_id: HashMap<String, Arc<CatalogVariant>> =
            entries.into_iter().map(|v| (v.id.clone(), Arc::new(v))).collect();
        let by_safe_key = index_by_safe_key(&by_id);
        let cat = PublicCatalog {
            lang: "en".into(),
            operator_groups: vec![],
            boss_groups: vec![],
            baked_items: vec![],
            by_id,
            by_safe_key,
        };

        assert_eq!(
            cat.find_variant("ark:char_002_amiya").map(|v| v.name.as_str()),
            Some("Amiya")
        );
        assert_eq!(
            cat.find_variant("char_002_amiya").map(|v| v.id.as_str()),
            Some("ark:char_002_amiya")
        );
        assert_eq!(
            cat.find_variant("ark:char_1037_texas2_winter_1").map(|v| v.id.as_str()),
            Some("ark:char_1037_texas2#winter#1")
        );
        assert_eq!(
            cat.find_variant("char_1037_texas2#winter#1").map(|v| v.id.as_str()),
            Some("ark:char_1037_texas2#winter#1")
        );
        assert!(cat.find_variant("ark:unknown_char").is_none());
    }

    #[test]
    fn test_load_catalog_operators_bosses_custom_and_sorting() {
        let base = std::env::temp_dir().join(format!(
            "rust_pet_catalog_test_{}",
            crate::core::assistant::new_id("cat")
        ));
        let ark_dir = base.join("rig-data").join("ark-models");
        let app_dir = base.join("app");
        let _ = std::fs::create_dir_all(ark_dir.join("cache").join("char_002_amiya"));
        let _ = std::fs::create_dir_all(ark_dir.join("thumbs"));
        let _ = std::fs::create_dir_all(ark_dir.join("avatars"));
        let _ = std::fs::create_dir_all(app_dir.join("i18n"));

        // Minimal rig files so Amiya counts as baked
        std::fs::write(ark_dir.join("cache").join("char_002_amiya").join("model.skel"), b"x").unwrap();
        std::fs::write(ark_dir.join("cache").join("char_002_amiya").join("model.atlas"), b"x").unwrap();
        std::fs::write(ark_dir.join("cache").join("char_002_amiya").join("model.png"), b"x").unwrap();

        let models = json!({
            "data": {
                "char_002_amiya": {
                    "type": "Operator",
                    "name": "阿米娅",
                    "appellation": "Amiya",
                    "sortTags": ["Rarity_5"],
                    "style": "BuildingDefault"
                },
                "enemy_1500_skzbos": {
                    "type": "Enemy",
                    "name": "爱国者",
                    "appellation": "Patriot",
                    "sortTags": ["EnemyBoss", "Rarity_99"]
                },
                "enemy_1000_grunt": {
                    "type": "Enemy",
                    "name": "Originium Slug",
                    "sortTags": ["EnemyNormal"]
                }
            }
        });
        std::fs::write(ark_dir.join("models_data.json"), serde_json::to_vec(&models).unwrap()).unwrap();
        std::fs::write(
            ark_dir.join("ark_i18n_en.json"),
            serde_json::to_vec(&json!({ "operators": { "char_002_amiya": "Amiya" }, "bosses": {} })).unwrap(),
        )
        .unwrap();
        std::fs::write(
            ark_dir.join("custom_models.json"),
            serde_json::to_vec(&json!([{ "arkKey": "my_custom_pet", "name": "My Custom" }])).unwrap(),
        )
        .unwrap();
        std::fs::write(app_dir.join("i18n").join("ark-overrides.json"), b"{}").unwrap();

        let cat = load_catalog(&base.join("rig-data"), &app_dir, "en");
        assert_eq!(cat.lang, "en");
        // Operator groups contain both custom (rarity 7 sorted first) and Amiya (rarity 5)
        assert_eq!(cat.operator_groups.len(), 2);
        assert!(cat.operator_groups[0].is_custom);
        assert_eq!(cat.operator_groups[1].name, "Amiya");
        // Boss groups filter out non-boss enemies and clamp rarity to <= 6
        assert_eq!(cat.boss_groups.len(), 1);
        assert_eq!(cat.boss_groups[0].name, "Patriot");
        assert_eq!(cat.boss_groups[0].rarity, 6);
        assert_eq!(cat.baked_items.len(), 1);
        assert_eq!(cat.baked_items[0].id, "ark:char_002_amiya");
        assert_eq!(cat.boss_groups[0].variants[0].skin_label, "Default");
        // M2: Arc sharing across groups, by_id, and baked_items (no deep clones)
        let amiya_grp = &cat.operator_groups[1].variants[0];
        let amiya_map = &cat.by_id["ark:char_002_amiya"];
        assert!(Arc::ptr_eq(amiya_grp, amiya_map));
        assert!(Arc::ptr_eq(amiya_grp, &cat.baked_items[0]));
        let boss_grp = &cat.boss_groups[0].variants[0];
        assert!(Arc::ptr_eq(boss_grp, &cat.by_id[&boss_grp.id]));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_resolve_skin_names_and_multi_boss_labels() {
        let i18n = json!({
            "skinNames": { "002_amiya_winter#1": "Newsgirl" },
            "skinGroupEn": { "2025#sale#4": "Test Collection/XVIII" }
        });
        let ov = json!({
            "skinBrands": { "时代": { "en": "EPOQUE", "vi": "EPOQUE" } }
        });
        assert_eq!(
            resolve_skin_label("002_amiya_winter#1", &json!({"skinGroupName": "冬季"}), false, &i18n, &ov, "vi"),
            "Newsgirl"
        );
        assert_eq!(
            resolve_skin_label("391_rosmon_sale#16", &json!({"skinGroupId": "2025#sale#4", "skinGroupName": "忒斯特收藏/XVIII"}), false, &i18n, &ov, "vi"),
            "Test Collection/XVIII"
        );
        assert_eq!(
            resolve_skin_label("4145_ulpia_epoque#48", &json!({"skinGroupId": "2025#epoque#10", "skinGroupName": "时代/XLVII"}), false, &i18n, &ov, "vi"),
            "EPOQUE / XLVII"
        );
        assert_eq!(format_boss_variant_label("vi", 0, "2128_dysuib"), "Mặc định");
        assert_eq!(format_boss_variant_label("vi", 1, "1510_frstar2_s"), "Dạng S");
        assert_eq!(format_boss_variant_label("en", 1, "1591_mutwin_2"), "Form 2");
    }

    #[test]
    fn test_thumb_extension_priority_and_cached_rig_detection() {
        let base = std::env::temp_dir().join(format!(
            "rust_pet_catalog_scan_{}",
            crate::core::assistant::new_id("scan")
        ));
        let thumbs = base.join("thumbs");
        let cache = base.join("cache");
        let valid_rig = cache.join("char_1037_texas2_winter_1");
        let invalid_rig = cache.join("char_000_incomplete");
        std::fs::create_dir_all(&thumbs).unwrap();
        std::fs::create_dir_all(&valid_rig).unwrap();
        std::fs::create_dir_all(&invalid_rig).unwrap();

        // Priority: png > webp > jpg
        std::fs::write(thumbs.join("op_a.jpg"), b"jpg").unwrap();
        std::fs::write(thumbs.join("op_a.webp"), b"webp").unwrap();
        std::fs::write(thumbs.join("op_a.png"), b"png").unwrap();
        std::fs::write(thumbs.join("op_b.jpg"), b"jpg").unwrap();
        std::fs::write(thumbs.join("op_b.webp"), b"webp").unwrap();
        std::fs::write(thumbs.join("op_c.jpg"), b"jpg").unwrap();
        std::fs::write(thumbs.join("op_d.txt"), b"txt").unwrap();

        let map = scan_image_dir(&thumbs);
        assert_eq!(map.get("op_a").and_then(|p| p.extension()).and_then(|e| e.to_str()), Some("png"));
        assert_eq!(map.get("op_b").and_then(|p| p.extension()).and_then(|e| e.to_str()), Some("webp"));
        assert_eq!(map.get("op_c").and_then(|p| p.extension()).and_then(|e| e.to_str()), Some("jpg"));
        assert!(!map.contains_key("op_d"));

        // Cached rig detection: valid_rig has .skel + .atlas + .png, invalid_rig is missing them
        std::fs::write(valid_rig.join("model.skel"), b"x").unwrap();
        std::fs::write(valid_rig.join("model.atlas"), b"x").unwrap();
        std::fs::write(valid_rig.join("model.png"), b"x").unwrap();
        std::fs::write(invalid_rig.join("model.png"), b"x").unwrap();

        let rigs = scan_cached_rigs(&cache);
        assert!(rigs.contains("char_1037_texas2_winter_1"));
        assert!(!rigs.contains("char_000_incomplete"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
