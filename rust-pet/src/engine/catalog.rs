use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::core::i18n::I18nStore;
use crate::core::{read_json_value, safe_ark_key};
use crate::engine::spine::find_rig_files;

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
    pub variants: Vec<CatalogVariant>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicCatalog {
    pub lang: String,
    pub operator_groups: Vec<CatalogGroup>,
    pub boss_groups: Vec<CatalogGroup>,
    pub baked_items: Vec<CatalogVariant>,
    #[serde(skip)]
    pub by_id: HashMap<String, CatalogVariant>,
}

fn parse_rarity(tags: &[Value]) -> i32 {
    tags.iter()
        .filter_map(|t| t.as_str()?.strip_prefix("Rarity_")?.parse::<i32>().ok())
        .next()
        .map_or(4, |n| n.clamp(1, 6))
}

fn find_thumb(thumbs_dir: &Path, skey: &str) -> Option<PathBuf> {
    ["png", "webp", "jpg"]
        .into_iter()
        .map(|ext| thumbs_dir.join(format!("{skey}.{ext}")))
        .find(|p| p.is_file())
}

fn find_brand_skin_label(raw_name: &str, overrides: &Value, lc: &str) -> Option<String> {
    let brands = overrides.get("skinBrands").and_then(|v| v.as_object())?;
    let target = if lc == "vi" { "vi" } else { "en" };
    for (zh_k, bobj) in brands {
        if !raw_name.contains(zh_k.as_str()) {
            continue;
        }
        if let Some(lbl) = bobj.get(target).or_else(|| bobj.get("en")).and_then(|v| v.as_str()) {
            return Some(lbl.to_string());
        }
    }
    None
}

fn resolve_skin_label(
    key: &str,
    entry: &Value,
    is_default: bool,
    ark_i18n: &Value,
    overrides: &Value,
    lc: &str,
) -> String {
    if is_default {
        return match lc {
            "en" => "Default".into(),
            "zh" => "默认服装".into(),
            _ => "Mặc định".into(),
        };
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
        .get("skins")
        .and_then(|s| s.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !official_en.is_empty() {
        return official_en.to_string();
    }
    find_brand_skin_label(raw_name, overrides, lc).unwrap_or_else(|| raw_name.to_string())
}

struct ArkCatalogCtx<'a> {
    lc: &'a str,
    cache_dir: &'a Path,
    thumbs_dir: &'a Path,
    ark_i18n: &'a Value,
    overrides: &'a Value,
}

struct CatalogAccumulator {
    by_id: HashMap<String, CatalogVariant>,
    op_groups: HashMap<String, CatalogGroup>,
    boss_groups: HashMap<String, CatalogGroup>,
    baked_items: Vec<CatalogVariant>,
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
    if variant.is_baked {
        acc.baked_items.push(variant.clone());
    }
    acc.by_id.insert(variant.id.clone(), variant.clone());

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
    grp.variants.push(variant);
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
        resolve_skin_label(key, entry, is_default, ctx.ark_i18n, ctx.overrides, ctx.lc)
    } else {
        key.split_once('_').map(|(_, r)| r.replace('_', " ")).unwrap_or_else(|| key.clone())
    };

    let rarity = parse_rarity(tags);
    let is_ready = find_rig_files(ctx.cache_dir, key).is_some();
    let avatar_path = find_thumb(ctx.thumbs_dir, &skey);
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
        has_thumb: avatar_path.is_some(),
        search_text,
        avatar_path,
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
        let is_ready = find_rig_files(ctx.cache_dir, key).is_some();
        let avatar_path = find_thumb(ctx.thumbs_dir, &skey);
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
            has_thumb: avatar_path.is_some(),
            search_text: format!("{cname} {key} custom spine").to_ascii_lowercase(),
            avatar_path,
        };
        if is_ready {
            acc.baked_items.push(variant.clone());
        }
        acc.by_id.insert(pid, variant.clone());
        acc.op_groups.insert(
            format!("custom:{skey}"),
            CatalogGroup {
                group_id: format!("custom:{skey}"),
                series: "custom".into(),
                name: format!("★ {cname}"),
                rarity: 7,
                is_custom: true,
                any_baked: is_ready,
                search_text: variant.search_text.clone(),
                variants: vec![variant],
            },
        );
    }
}

fn finalize_ark_groups(map: HashMap<String, CatalogGroup>) -> Vec<CatalogGroup> {
    let mut out: Vec<CatalogGroup> = map.into_values().collect();
    for g in &mut out {
        g.variants.sort_by(|a, b| {
            (!a.is_default)
                .cmp(&(!b.is_default))
                .then((!a.is_baked).cmp(&(!b.is_baked)))
                .then(a.skin_label.to_ascii_lowercase().cmp(&b.skin_label.to_ascii_lowercase()))
        });
        g.any_baked = g.variants.iter().any(|v| v.is_baked);
        g.search_text = g
            .variants
            .iter()
            .map(|v| v.search_text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
    }
    out.sort_by(|a, b| b.rarity.cmp(&a.rarity).then(a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
    out
}

pub fn load_catalog(rig_data: &Path, app_root: &Path, lang: &str) -> PublicCatalog {
    let lc = I18nStore::normalize_lang(lang);
    let ark_dir = rig_data.join("ark-models");
    let cache_dir = ark_dir.join("cache");
    let thumbs_dir = ark_dir.join("thumbs");

    let raw_index = read_json_value(&ark_dir.join("models_data.json"));
    let ark_i18n = read_json_value(&ark_dir.join("ark_i18n_en.json"));
    let custom_raw = read_json_value(&ark_dir.join("custom_models.json"));
    let overrides = read_json_value(&app_root.join("i18n").join("ark-overrides.json"));

    let ctx = ArkCatalogCtx {
        lc,
        cache_dir: &cache_dir,
        thumbs_dir: &thumbs_dir,
        ark_i18n: &ark_i18n,
        overrides: &overrides,
    };
    let mut acc = CatalogAccumulator {
        by_id: HashMap::new(),
        op_groups: HashMap::new(),
        boss_groups: HashMap::new(),
        baked_items: Vec::new(),
    };

    collect_ark_models(&raw_index, &ctx, &mut acc);
    collect_custom_models(&custom_raw, &ctx, &mut acc);

    let operator_groups = finalize_ark_groups(acc.op_groups);
    let boss_groups = finalize_ark_groups(acc.boss_groups);

    PublicCatalog {
        lang: lc.to_string(),
        operator_groups,
        boss_groups,
        baked_items: acc.baked_items,
        by_id: acc.by_id,
    }
}
