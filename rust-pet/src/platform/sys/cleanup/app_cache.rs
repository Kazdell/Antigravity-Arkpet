//! Strictly allowlisted user-mode App Cache Dry-Run & Safe Cleaner (Sub-Plan 12C).
//! Scope: pure cache subdirectories of Chromium browsers (%LOCALAPPDATA%) and Electron IDEs (%APPDATA%).
//! Never touches Cookies, Local Storage, IndexedDB, Session Storage, Login Data, Bookmarks, Extensions, or settings.json.

use std::fs;
use std::path::{Component, Path, PathBuf};

use super::temp_clean::{
    is_reparse_point, path_confined_to_root, remove_dir_safe_recursive, TempCleanupReport,
};

const CHROMIUM_APPS: &[(&str, &str)] = &[
    ("Microsoft Edge", "Microsoft\\Edge\\User Data"),
    ("Google Chrome", "Google\\Chrome\\User Data"),
    ("Brave Browser", "BraveSoftware\\Brave-Browser\\User Data"),
];

const CHROMIUM_CACHE_SUBDIRS: &[&str] = &[
    "Cache\\Cache_Data",
    "Code Cache",
    "GPUCache",
    "Crashpad\\reports",
];

const ELECTRON_APPS: &[(&str, &str)] = &[
    ("VS Code", "Code"),
    ("Cursor", "Cursor"),
    ("Antigravity", "Antigravity"),
    ("Windsurf", "Windsurf"),
];

const ELECTRON_CACHE_SUBDIRS: &[&str] = &[
    "Cache\\Cache_Data",
    "CachedData",
    "Code Cache",
    "GPUCache",
    "Crashpad\\reports",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCacheGroup {
    pub app_name: String,
    pub root: PathBuf,
    pub targets: Vec<PathBuf>,
    /// P2-14: Pre-scanned verified files under `targets` to avoid double-walking during clean.
    pub files: Vec<PathBuf>,
    /// P2-14: Pre-scanned nested subdirectories under `targets` (cleaned deepest-first via `remove_dir`).
    pub dirs: Vec<PathBuf>,
    pub bytes: u64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppCachePreview {
    pub groups: Vec<AppCacheGroup>,
    pub total_bytes: u64,
    pub file_count: usize,
}

/// Never-touch guard: rejects sensitive browser/IDE data segments and flush temp files.
pub(crate) fn has_forbidden_cache_segment(path: &Path) -> bool {
    for comp in path.components() {
        let Component::Normal(os) = comp else {
            continue;
        };
        let Some(s) = os.to_str() else {
            continue;
        };
        let low = s.to_ascii_lowercase();
        if low.starts_with("rust-pet-flush-")
            || matches!(
                low.as_str(),
                "cookies"
                    | "local storage"
                    | "indexeddb"
                    | "session storage"
                    | "login data"
                    | "bookmarks"
                    | "extensions"
                    | "settings.json"
                    | "network"
                    | "history"
                    | "web data"
                    | "preferences"
                    | "secure preferences"
                    | "local state"
                    | "sync data"
            )
        {
            return true;
        }
    }
    false
}

/// Confirms a target cache directory ends with an exact allowlisted cache suffix.
pub(crate) fn is_allowlisted_cache_dir(path: &Path) -> bool {
    if has_forbidden_cache_segment(path) {
        return false;
    }
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str().map(|x| x.to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let n = parts.len();
    if n == 0 {
        return false;
    }
    let last = parts[n - 1].as_str();
    if matches!(last, "code cache" | "gpucache" | "cacheddata") {
        return true;
    }
    if n >= 2 {
        let prev = parts[n - 2].as_str();
        if (prev == "cache" && last == "cache_data") || (prev == "crashpad" && last == "reports") {
            return true;
        }
    }
    false
}

fn measure_dir_no_reparse(
    root_dir: &Path,
    _depth: usize,
    out_files: &mut Vec<PathBuf>,
    out_dirs: &mut Vec<PathBuf>,
) -> (u64, usize) {
    let Ok(meta) = fs::symlink_metadata(root_dir) else {
        return (0, 0);
    };
    if is_reparse_point(&meta) || !meta.is_dir() {
        return (0, 0);
    }
    let mut bytes = 0u64;
    let mut files = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = Vec::with_capacity(32);
    stack.push((root_dir.to_path_buf(), 0));
    while let Some((dir, depth)) = stack.pop() {
        if depth > 12 {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let Ok(ft) = ent.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let p = ent.path();
            if has_forbidden_cache_segment(&p) {
                continue;
            }
            let Ok(cm) = fs::symlink_metadata(&p) else {
                continue;
            };
            if is_reparse_point(&cm) {
                continue;
            }
            if cm.is_dir() {
                out_dirs.push(p.clone());
                stack.push((p, depth + 1));
            } else if cm.is_file() {
                bytes = bytes.saturating_add(cm.len());
                files += 1;
                out_files.push(p);
            }
        }
    }
    (bytes, files)
}

fn collect_group_from_targets(app_name: &str, app_root: &Path, candidates: Vec<PathBuf>) -> Option<AppCacheGroup> {
    let Ok(root_meta) = fs::symlink_metadata(app_root) else {
        return None;
    };
    if is_reparse_point(&root_meta) || !root_meta.is_dir() {
        return None;
    }
    let Ok(canon_root) = fs::canonicalize(app_root) else {
        return None;
    };
    let mut targets = Vec::new();
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut bytes = 0u64;
    let mut file_count = 0usize;
    for cand in candidates {
        if !is_allowlisted_cache_dir(&cand) || !path_confined_to_root(&cand, &canon_root) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&cand) else {
            continue;
        };
        if is_reparse_point(&meta) || !meta.is_dir() {
            continue;
        }
        let prev_files = files.len();
        let prev_dirs = dirs.len();
        let (b, f) = measure_dir_no_reparse(&cand, 0, &mut files, &mut dirs);
        if f > 0 {
            bytes = bytes.saturating_add(b);
            file_count = file_count.saturating_add(f);
            targets.push(cand);
        } else {
            files.truncate(prev_files);
            dirs.truncate(prev_dirs);
        }
    }
    if targets.is_empty() {
        return None;
    }
    Some(AppCacheGroup {
        app_name: app_name.to_string(),
        root: canon_root,
        targets,
        files,
        dirs,
        bytes,
        file_count,
    })
}

pub(crate) fn scan_app_cache_at(
    local_app_data: Option<&Path>,
    roaming_app_data: Option<&Path>,
) -> AppCachePreview {
    let mut groups = Vec::new();

    if let Some(local) = local_app_data {
        for &(app_name, rel_root) in CHROMIUM_APPS {
            let user_data = local.join(rel_root);
            let Ok(rd) = fs::read_dir(&user_data) else {
                continue;
            };
            let mut candidates = Vec::new();
            for ent in rd.flatten() {
                let prof = ent.path();
                let Some(name) = prof.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let low = name.to_ascii_lowercase();
                if low != "default" && !low.starts_with("profile ") {
                    continue;
                }
                let Ok(pm) = fs::symlink_metadata(&prof) else {
                    continue;
                };
                if is_reparse_point(&pm) || !pm.is_dir() {
                    continue;
                }
                for sub in CHROMIUM_CACHE_SUBDIRS {
                    candidates.push(prof.join(sub));
                }
            }
            if let Some(g) = collect_group_from_targets(app_name, &user_data, candidates) {
                groups.push(g);
            }
        }
    }

    if let Some(roaming) = roaming_app_data {
        for &(app_name, rel_root) in ELECTRON_APPS {
            let app_root = roaming.join(rel_root);
            if !app_root.is_dir() {
                continue;
            }
            let candidates: Vec<PathBuf> = ELECTRON_CACHE_SUBDIRS
                .iter()
                .map(|sub| app_root.join(sub))
                .collect();
            if let Some(g) = collect_group_from_targets(app_name, &app_root, candidates) {
                groups.push(g);
            }
        }
    }

    groups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.app_name.cmp(&b.app_name)));
    let total_bytes = groups.iter().map(|g| g.bytes).fold(0u64, u64::saturating_add);
    let file_count = groups.iter().map(|g| g.file_count).sum();
    AppCachePreview {
        groups,
        total_bytes,
        file_count,
    }
}

/// Dry-Run scan of strictly allowlisted Chromium & Electron IDE cache directories.
pub fn scan_app_cache_preview() -> AppCachePreview {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    scan_app_cache_at(local.as_deref(), roaming.as_deref())
}

/// Cleans files and nested subdirectories inside a verified cache target directory
/// without removing the top-level allowlisted cache folder itself (0 fs::remove_dir_all).
fn clean_cache_target_contents(target: &Path, canon_root: &Path, rep: &mut TempCleanupReport) {
    let Ok(rd) = fs::read_dir(target) else {
        rep.skipped_locked += 1;
        return;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if has_forbidden_cache_segment(&p) || !path_confined_to_root(&p, canon_root) {
            rep.skipped_locked += 1;
            continue;
        }
        let Ok(cm) = fs::symlink_metadata(&p) else {
            continue;
        };
        if is_reparse_point(&cm) {
            rep.skipped_locked += 1;
            continue;
        }
        if cm.is_dir() {
            remove_dir_safe_recursive(
                &p,
                canon_root,
                1,
                None,
                Some(&has_forbidden_cache_segment),
                rep,
            );
        } else if cm.is_file() {
            let sz = cm.len();
            if fs::remove_file(&p).is_ok() {
                rep.freed_bytes = rep.freed_bytes.saturating_add(sz);
                rep.removed_files += 1;
            } else {
                rep.skipped_locked += 1;
            }
        }
    }
}

/// Executes a scanned AppCachePreview with full root canonicalization, allowlist re-check,
/// path confinement, and reparse-point rejection (0 fs::remove_dir_all).
pub fn execute_app_cache_cleanup(preview: &AppCachePreview) -> TempCleanupReport {
    let mut rep = TempCleanupReport::default();
    for group in &preview.groups {
        let Ok(root_meta) = fs::symlink_metadata(&group.root) else {
            rep.skipped_locked += group.targets.len();
            continue;
        };
        if is_reparse_point(&root_meta) || !root_meta.is_dir() {
            rep.skipped_locked += group.targets.len();
            continue;
        }
        let Ok(canon_root) = fs::canonicalize(&group.root) else {
            rep.skipped_locked += group.targets.len();
            continue;
        };
        let mut valid_targets = Vec::with_capacity(group.targets.len());
        for target in &group.targets {
            if !is_allowlisted_cache_dir(target) || !path_confined_to_root(target, &canon_root) {
                rep.skipped_locked += 1;
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(target) else {
                continue;
            };
            if is_reparse_point(&meta) || !meta.is_dir() {
                rep.skipped_locked += 1;
                continue;
            }
            valid_targets.push(target);
        }
        // P2-14: Delete directly from pre-scanned preview lists (no double fs::read_dir walk),
        // re-verifying symlink_metadata + is_reparse_point + forbidden segments + confinement.
        if !group.files.is_empty() || !group.dirs.is_empty() {
            for p in &group.files {
                if !valid_targets.iter().any(|t| p.starts_with(t))
                    || has_forbidden_cache_segment(p)
                    || !path_confined_to_root(p, &canon_root)
                {
                    rep.skipped_locked += 1;
                    continue;
                }
                let cm = match fs::symlink_metadata(p) {
                    Ok(m) => m,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => {
                        rep.skipped_locked += 1;
                        continue;
                    }
                };
                if is_reparse_point(&cm) || !cm.is_file() {
                    rep.skipped_locked += 1;
                    continue;
                }
                let sz = cm.len();
                match fs::remove_file(p) {
                    Ok(()) => {
                        rep.freed_bytes = rep.freed_bytes.saturating_add(sz);
                        rep.removed_files += 1;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => rep.skipped_locked += 1,
                }
            }
            for d in group.dirs.iter().rev() {
                if !valid_targets.iter().any(|t| d.starts_with(t))
                    || has_forbidden_cache_segment(d)
                    || !path_confined_to_root(d, &canon_root)
                {
                    continue;
                }
                if let Ok(cm) = fs::symlink_metadata(d) {
                    if !is_reparse_point(&cm) && cm.is_dir() && fs::remove_dir(d).is_ok() {
                        rep.removed_dirs += 1;
                    }
                }
            }
        } else {
            for target in valid_targets {
                clean_cache_target_contents(target, &canon_root, &mut rep);
            }
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_cache_allowlist_forbids_sensitive_data_and_handles_locked_files() {
        let base = std::env::temp_dir().join(format!(
            "rust_pet_app_cache_test_{}",
            crate::core::assistant::new_id("ac")
        ));
        let local = base.join("Local");
        let roaming = base.join("Roaming");

        // Chromium Edge fixture: allowed cache + forbidden personal data
        let edge_def = local.join("Microsoft\\Edge\\User Data\\Default");
        let edge_p1 = local.join("Microsoft\\Edge\\User Data\\Profile 1");
        fs::create_dir_all(edge_def.join("Cache\\Cache_Data")).unwrap();
        fs::create_dir_all(edge_def.join("GPUCache")).unwrap();
        fs::create_dir_all(edge_def.join("Local Storage")).unwrap();
        fs::create_dir_all(edge_def.join("IndexedDB")).unwrap();
        fs::create_dir_all(edge_p1.join("Code Cache\\js")).unwrap();
        fs::write(edge_def.join("Cache\\Cache_Data\\f_001"), b"123456").unwrap();
        fs::write(edge_def.join("GPUCache\\data_0"), b"abcd").unwrap();
        fs::write(edge_p1.join("Code Cache\\js\\bundle.bin"), b"hello").unwrap();
        fs::write(edge_def.join("Cookies"), b"secret-cookie").unwrap();
        fs::write(edge_def.join("Login Data"), b"secret-login").unwrap();
        fs::write(edge_def.join("Local Storage\\keep.ldb"), b"keep").unwrap();
        fs::write(edge_def.join("IndexedDB\\keep.db"), b"keep").unwrap();

        // Electron VS Code fixture
        let vscode = roaming.join("Code");
        fs::create_dir_all(vscode.join("CachedData")).unwrap();
        fs::write(vscode.join("CachedData\\v8.cache"), b"0123456789").unwrap();
        fs::write(vscode.join("settings.json"), b"{}").unwrap();
        fs::write(vscode.join("CachedData\\rust-pet-flush-1.tmp"), b"guard").unwrap();

        let mut prev = scan_app_cache_at(Some(&local), Some(&roaming));
        assert_eq!(prev.groups.len(), 2);
        assert_eq!(prev.file_count, 4); // f_001, data_0, bundle.bin, v8.cache (flush file skipped)
        assert_eq!(prev.total_bytes, 25);

        // Inject forbidden & out-of-root targets to confirm execute_app_cache_cleanup rejects them
        prev.groups[0].targets.push(edge_def.join("Local Storage"));
        prev.groups[0].targets.push(edge_def.join("Cookies"));
        prev.groups[0].targets.push(PathBuf::from(r"C:\Windows\System32\GPUCache"));
        // Hold an open handle on one cache file to verify graceful skipped_locked on Windows
        use std::os::windows::fs::OpenOptionsExt;
        let locked_file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(edge_def.join("GPUCache\\data_0"))
            .unwrap();

        let rep = execute_app_cache_cleanup(&prev);
        drop(locked_file);

        assert_eq!(rep.removed_files, 3); // f_001, bundle.bin, v8.cache
        assert!(rep.skipped_locked >= 4); // 3 injected + locked data_0 + flush guard
        assert!(edge_def.join("Cookies").exists());
        assert!(edge_def.join("Login Data").exists());
        assert!(edge_def.join("Local Storage\\keep.ldb").exists());
        assert!(edge_def.join("IndexedDB\\keep.db").exists());
        assert!(vscode.join("settings.json").exists());
        assert!(vscode.join("CachedData\\rust-pet-flush-1.tmp").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_b2_forbidden_cache_segments_extended() {
        for seg in [
            "Network",
            "History",
            "Web Data",
            "Preferences",
            "Secure Preferences",
            "Local State",
            "Sync Data",
        ] {
            let p = PathBuf::from(format!(r"C:\Users\u\AppData\Local\Edge\Default\{seg}\Cache\Cache_Data"));
            assert!(has_forbidden_cache_segment(&p), "segment {seg} must be forbidden");
            assert!(!is_allowlisted_cache_dir(&p), "segment {seg} must not be allowlisted");
        }
    }

    #[test]
    fn test_14p2_12_nested_forbidden_segment_skipped_at_depth_2() {
        let base = std::env::temp_dir().join(format!(
            "rust_pet_ac_nested_{}",
            crate::core::assistant::new_id("ac2")
        ));
        let nested = base.join("Cache\\Cache_Data\\sub");
        fs::create_dir_all(&nested).unwrap();
        let kept = nested.join("Cookies");
        let removed = nested.join("blob.bin");
        fs::write(&kept, b"secret").unwrap();
        fs::write(&removed, b"ok").unwrap();
        let canon_root = fs::canonicalize(&base).unwrap();
        let mut rep = TempCleanupReport::default();
        remove_dir_safe_recursive(
            &base.join("Cache\\Cache_Data\\sub"),
            &canon_root,
            1,
            None,
            Some(&has_forbidden_cache_segment),
            &mut rep,
        );
        assert_eq!(rep.removed_files, 1);
        assert_eq!(rep.skipped_locked, 1);
        assert!(kept.exists());
        assert!(!removed.exists());
        let _ = fs::remove_dir_all(&base);
    }
}