use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::core::{read_json_value, safe_ark_key, write_json_atomic};

const MAX_SPINE_ASSET_BYTES: u64 = 50 * 1024 * 1024;

fn find_spine_triple(dir: &Path) -> Option<(String, String, Vec<String>)> {
    let mut atlas: Option<String> = None;
    let mut skel: Option<String> = None;
    let mut pngs: Vec<String> = Vec::new();
    let rd = std::fs::read_dir(dir).ok()?;
    for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
            continue;
        };
        let low = name.to_ascii_lowercase();
        if low.ends_with(".atlas") || low.ends_with(".atlas.txt") {
            if atlas.is_none() {
                atlas = Some(name);
            }
        } else if low.ends_with(".skel")
            || low.ends_with(".skel.bytes")
            || (low.ends_with(".json") && skel.is_none())
        {
            skel = Some(name);
        } else if low.ends_with(".png") {
            pngs.push(name);
        }
    }
    match (atlas, skel) {
        (Some(a), Some(s)) if !pngs.is_empty() => {
            pngs.sort();
            Some((a, s, pngs))
        }
        _ => None,
    }
}

fn validate_spine_source(folder_path: &str) -> Result<(PathBuf, String, String, Vec<String>), Value> {
    let trimmed = folder_path.trim();
    if trimmed.is_empty() {
        return Err(json!({ "ok": false, "error": "Đường dẫn thư mục trống." }));
    }
    let Ok(src) = std::fs::canonicalize(trimmed) else {
        return Err(json!({ "ok": false, "error": "Thư mục nguồn không tồn tại hoặc không hợp lệ." }));
    };
    if !src.is_dir() || src.parent().is_none() {
        return Err(json!({
            "ok": false,
            "error": "Thư mục nguồn không hợp lệ (không được là thư mục gốc)."
        }));
    }
    let Some((atlas_file, skel_file, png_files)) = find_spine_triple(&src) else {
        return Err(json!({
            "ok": false,
            "error": "Không tìm thấy bộ file Spine (.atlas + .skel/.json + .png) trong thư mục đã chọn."
        }));
    };
    for fname in std::iter::once(&atlas_file)
        .chain(std::iter::once(&skel_file))
        .chain(png_files.iter())
    {
        let Ok(meta) = std::fs::metadata(src.join(fname)) else {
            return Err(json!({ "ok": false, "error": format!("Không đọc được thông tin tệp {fname}.") }));
        };
        if !meta.is_file() || meta.len() > MAX_SPINE_ASSET_BYTES {
            return Err(json!({
                "ok": false,
                "error": format!("Tệp {fname} không hợp lệ hoặc vượt quá giới hạn 50 MB.")
            }));
        }
    }
    Ok((src, atlas_file, skel_file, png_files))
}

fn resolve_custom_ark_identity(src: &Path, custom_name: &str, atlas_file: &str) -> (String, String) {
    let raw_name = if !custom_name.trim().is_empty() {
        custom_name.trim().to_string()
    } else {
        src.file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                Path::new(atlas_file)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("custom")
                    .to_string()
            })
    };
    let slug_raw: String = raw_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    let slug = slug_raw.trim_matches('_');
    let slug_eff = if slug.is_empty() {
        format!("model_{}", std::process::id())
    } else {
        slug.to_string()
    };
    (raw_name, format!("custom_{slug_eff}"))
}

fn register_custom_model_json(
    rig_data: &Path,
    ark_key: &str,
    raw_name: &str,
    atlas_file: &str,
    skel_file: &str,
    png_files: &[String],
) {
    let custom_json = rig_data.join("ark-models").join("custom_models.json");
    let mut cur = read_json_value(&custom_json).as_array().cloned().unwrap_or_default();
    cur.retain(|item| item.get("arkKey").and_then(|v| v.as_str()) != Some(ark_key));
    cur.insert(
        0,
        json!({
            "arkKey": ark_key,
            "name": raw_name,
            "atlasFile": atlas_file,
            "skelFile": skel_file,
            "pngFiles": png_files,
        }),
    );
    let _ = write_json_atomic(&custom_json, &Value::Array(cur), true);
}

pub fn import_custom_spine_folder(rig_data: &Path, folder_path: &str, custom_name: &str) -> Value {
    let (src, atlas_file, skel_file, png_files) = match validate_spine_source(folder_path) {
        Ok(v) => v,
        Err(err_val) => return err_val,
    };
    let (raw_name, ark_key) = resolve_custom_ark_identity(&src, custom_name, &atlas_file);
    let skey = safe_ark_key(&ark_key);
    let dest_dir = rig_data.join("ark-models").join("cache").join(&skey);
    let existed = dest_dir.exists();
    if let Err(e) = std::fs::create_dir_all(&dest_dir) {
        return json!({ "ok": false, "error": format!("Không tạo được thư mục đích: {e}") });
    }
    for fname in std::iter::once(&atlas_file)
        .chain(std::iter::once(&skel_file))
        .chain(png_files.iter())
    {
        if let Err(e) = std::fs::copy(src.join(fname), dest_dir.join(fname)) {
            if !existed {
                let _ = std::fs::remove_dir_all(&dest_dir);
            }
            return json!({ "ok": false, "error": format!("Lỗi sao chép {fname}: {e}") });
        }
    }
    register_custom_model_json(rig_data, &ark_key, &raw_name, &atlas_file, &skel_file, &png_files);
    json!({
        "ok": true,
        "petId": format!("ark:{ark_key}"),
        "arkKey": ark_key,
        "name": raw_name
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_spine_source_rejects_empty_and_missing() {
        let e1 = validate_spine_source("   ").unwrap_err();
        assert_eq!(e1.get("ok").and_then(|v| v.as_bool()), Some(false));
        let e2 = validate_spine_source("Z:\\nonexistent_spine_dir_xyz").unwrap_err();
        assert_eq!(e2.get("ok").and_then(|v| v.as_bool()), Some(false));
    }
}
