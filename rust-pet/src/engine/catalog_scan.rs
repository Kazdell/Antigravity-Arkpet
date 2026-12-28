use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::core::safe_ark_key;

fn thumb_ext_rank(path: &Path) -> Option<u8> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("png") {
        Some(3)
    } else if ext.eq_ignore_ascii_case("webp") {
        Some(2)
    } else if ext.eq_ignore_ascii_case("jpg") {
        Some(1)
    } else {
        None
    }
}

pub(crate) fn scan_image_dir(dir: &Path) -> HashMap<String, PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return HashMap::new();
    };
    let mut best: HashMap<String, (u8, PathBuf)> = HashMap::new();
    for ent in rd.flatten() {
        if !ent.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let path = ent.path();
        let Some(rank) = thumb_ext_rank(&path) else {
            continue;
        };
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        match best.get_mut(stem) {
            Some((prev_rank, prev_path)) if rank > *prev_rank => {
                *prev_rank = rank;
                *prev_path = path;
            }
            None => {
                best.insert(stem.to_string(), (rank, path));
            }
            _ => {}
        }
    }
    best.into_iter().map(|(k, (_, p))| (k, p)).collect()
}

/// Fast rig validity check matching `spine::find_rig_files` predicate without extra per-file
/// `stat` syscalls or global `RIG_FILES_CACHE` mutex contention.
fn dir_has_valid_rig(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut has_atlas = false;
    let mut has_skel = false;
    let mut has_extless = false;
    let mut has_png = false;
    for ent in rd.flatten() {
        let is_file = ent
            .file_type()
            .map(|t| t.is_file() || (t.is_symlink() && ent.path().is_file()))
            .unwrap_or(false);
        if !is_file {
            continue;
        }
        let fname = ent.file_name();
        let name = fname.to_str().unwrap_or("").to_ascii_lowercase();
        if name.ends_with(".atlas") && !has_atlas {
            has_atlas = true;
        } else if (name.ends_with(".skel") || (name.ends_with(".json") && name != "meta.json"))
            && !has_skel
        {
            has_skel = true;
        } else if name.ends_with(".png") {
            has_png = true;
        } else if !has_extless
            && !name.ends_with(".txt")
            && !name.ends_with(".md")
            && !name.ends_with(".json")
            && !name.ends_with(".tmp")
        {
            has_extless = true;
        }
        if has_png && has_atlas && (has_skel || has_extless) {
            return true;
        }
    }
    has_png && has_atlas && (has_skel || has_extless)
}

pub(crate) fn scan_cached_rigs(cache_dir: &Path) -> HashSet<String> {
    let Ok(rd) = std::fs::read_dir(cache_dir) else {
        return HashSet::new();
    };
    let mut dirs: Vec<String> = Vec::new();
    for ent in rd.flatten() {
        if !ent.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        if let Some(name) = ent.file_name().to_str() {
            dirs.push(name.to_string());
        }
    }
    if dirs.len() < 16 {
        return dirs
            .into_iter()
            .filter(|name| dir_has_valid_rig(&cache_dir.join(safe_ark_key(name))))
            .collect();
    }
    let chunk_size = dirs.len().div_ceil(4);
    let parts: Vec<Vec<String>> = std::thread::scope(|s| {
        let handles: Vec<_> = dirs
            .chunks(chunk_size)
            .map(|chunk| {
                s.spawn(move || {
                    let mut local = Vec::with_capacity(chunk.len());
                    for name in chunk {
                        if dir_has_valid_rig(&cache_dir.join(safe_ark_key(name))) {
                            local.push(name.clone());
                        }
                    }
                    local
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    let total: usize = parts.iter().map(Vec::len).sum();
    let mut ready = HashSet::with_capacity(total);
    for part in parts {
        ready.extend(part);
    }
    ready
}

#[cfg(feature = "perf_probe")]
pub(crate) fn scan_cached_rigs_seq(cache_dir: &Path) -> HashSet<String> {
    let Ok(rd) = std::fs::read_dir(cache_dir) else {
        return HashSet::new();
    };
    let mut ready = HashSet::new();
    for ent in rd.flatten() {
        if !ent.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        if let Some(name) = ent.file_name().to_str() {
            if crate::engine::spine::find_rig_files(cache_dir, name).is_some() {
                ready.insert(name.to_string());
            }
        }
    }
    ready
}
