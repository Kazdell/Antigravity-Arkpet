//! Safe %TEMP% (>24h) Dry-Run & manual recursive cleanup (Wave 10B + 12C shared helpers).
//! Never calls fs::remove_dir_all in production code and rejects reparse points/symlinks.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const TEMP_MIN_AGE_SECS: u64 = 24 * 3600;
const MAX_TEMP_ITEMS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempCleanupItem {
    pub path: PathBuf,
    pub bytes: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TempCleanupPreview {
    pub total_bytes: u64,
    pub file_count: usize,
    pub dir_count: usize,
    pub items: Vec<TempCleanupItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TempCleanupReport {
    pub freed_bytes: u64,
    pub removed_files: usize,
    pub removed_dirs: usize,
    pub skipped_locked: usize,
}

pub(super) fn is_reparse_point(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

fn is_older_than(meta: &fs::Metadata, now: SystemTime, min_age_secs: u64) -> bool {
    let Ok(modified) = meta.modified() else {
        return false;
    };
    now.duration_since(modified)
        .is_ok_and(|age| age.as_secs() >= min_age_secs)
}

fn dir_size_all_older_no_reparse(
    dir: &Path,
    now: SystemTime,
    min_age_secs: u64,
    depth: usize,
) -> Option<u64> {
    if depth > 12 {
        return None;
    }
    let rd = fs::read_dir(dir).ok()?;
    let mut total = 0u64;
    for ent in rd.flatten() {
        let p = ent.path();
        let meta = fs::symlink_metadata(&p).ok()?;
        if is_reparse_point(&meta) || !is_older_than(&meta, now, min_age_secs) {
            return None;
        }
        if meta.is_dir() {
            total = total.saturating_add(dir_size_all_older_no_reparse(
                &p,
                now,
                min_age_secs,
                depth + 1,
            )?);
        } else {
            total = total.saturating_add(meta.len());
        }
    }
    Some(total)
}

fn is_dir_empty_no_reparse(dir: &Path) -> bool {
    fs::read_dir(dir)
        .ok()
        .is_some_and(|mut rd| rd.next().is_none())
}

pub(crate) fn scan_temp_dir_at(root: &Path, min_age_secs: u64) -> TempCleanupPreview {
    let Ok(canon_root) = fs::canonicalize(root) else {
        return TempCleanupPreview::default();
    };
    let Ok(rd) = fs::read_dir(&canon_root) else {
        return TempCleanupPreview::default();
    };
    let now = SystemTime::now();
    let mut preview = TempCleanupPreview::default();

    for ent in rd.flatten() {
        if preview.items.len() >= MAX_TEMP_ITEMS {
            break;
        }
        let path = ent.path();
        let Some(name_os) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = name_os.to_ascii_lowercase();
        if lower.starts_with("rust-pet-flush-") {
            continue;
        }
        let Ok(ft) = ent.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_file() {
            if !lower.ends_with(".tmp") && !lower.ends_with(".dmp") {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_reparse_point(&meta) || !is_older_than(&meta, now, min_age_secs) {
                continue;
            }
            let bytes = meta.len();
            preview.total_bytes = preview.total_bytes.saturating_add(bytes);
            preview.file_count += 1;
            preview.items.push(TempCleanupItem {
                path,
                bytes,
                is_dir: false,
            });
        } else if ft.is_dir() {
            let is_scoped = lower.starts_with("scoped_dir");
            let is_empty = !is_scoped && is_dir_empty_no_reparse(&path);
            if is_scoped || is_empty {
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if is_reparse_point(&meta) || !is_older_than(&meta, now, min_age_secs) {
                    continue;
                }
                if let Some(bytes) = dir_size_all_older_no_reparse(&path, now, min_age_secs, 0) {
                    preview.total_bytes = preview.total_bytes.saturating_add(bytes);
                    preview.dir_count += 1;
                    preview.items.push(TempCleanupItem {
                        path,
                        bytes,
                        is_dir: true,
                    });
                }
            }
        }
    }
    preview
}

/// Dry-Run scan of user %TEMP% (only > 24h safe candidates, skipping symlinks & flush files).
pub fn scan_temp_cleanup_preview() -> TempCleanupPreview {
    scan_temp_dir_at(&std::env::temp_dir(), TEMP_MIN_AGE_SECS)
}

pub(super) fn path_confined_to_root(path: &Path, canon_root: &Path) -> bool {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if is_reparse_point(&meta) {
            return false;
        }
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    // Always canonicalize parent to prevent NTFS junction TOCTOU traversal between scan and delete.
    let Ok(canon_parent) = fs::canonicalize(parent) else {
        return false;
    };
    canon_parent.starts_with(canon_root)
}

/// Manual recursive deletion that NEVER calls fs::remove_dir_all.
/// Canonicalizes once per directory (14P2 #11), rejects reparse points, optionally re-checks
/// `min_age_secs` mtime, and applies `skip_name` across all recursion depths >= 1 (14P2 #12).
pub(super) fn remove_dir_safe_recursive(
    dir: &Path,
    canon_root: &Path,
    depth: usize,
    min_age_secs: Option<u64>,
    skip_name: Option<&dyn Fn(&Path) -> bool>,
    rep: &mut TempCleanupReport,
) {
    if depth > 12 || !path_confined_to_root(dir, canon_root) {
        rep.skipped_locked += 1;
        return;
    }
    let Ok(canon_dir) = fs::canonicalize(dir) else {
        rep.skipped_locked += 1;
        return;
    };
    if !canon_dir.starts_with(canon_root) {
        rep.skipped_locked += 1;
        return;
    }
    let Ok(meta) = fs::symlink_metadata(&canon_dir) else {
        return;
    };
    let now = SystemTime::now();
    if is_reparse_point(&meta)
        || !meta.is_dir()
        || min_age_secs.is_some_and(|age| !is_older_than(&meta, now, age))
    {
        rep.skipped_locked += 1;
        return;
    }
    let Ok(rd) = fs::read_dir(&canon_dir) else {
        rep.skipped_locked += 1;
        return;
    };
    let skipped_before = rep.skipped_locked;
    for ent in rd.flatten() {
        let p = ent.path();
        if skip_name.is_some_and(|pred| pred(&p)) {
            rep.skipped_locked += 1;
            continue;
        }
        let Ok(cm) = fs::symlink_metadata(&p) else {
            continue;
        };
        if is_reparse_point(&cm)
            || min_age_secs.is_some_and(|age| !is_older_than(&cm, now, age))
        {
            rep.skipped_locked += 1;
            continue;
        }
        if cm.is_dir() {
            remove_dir_safe_recursive(&p, canon_root, depth + 1, min_age_secs, skip_name, rep);
        } else {
            let sz = cm.len();
            if fs::remove_file(&p).is_ok() {
                rep.freed_bytes = rep.freed_bytes.saturating_add(sz);
                rep.removed_files += 1;
            } else {
                rep.skipped_locked += 1;
            }
        }
    }
    if fs::remove_dir(&canon_dir).is_ok() {
        rep.removed_dirs += 1;
    } else if rep.skipped_locked == skipped_before {
        rep.skipped_locked += 1;
    }
}

pub(crate) fn execute_temp_cleanup_at(
    preview: &TempCleanupPreview,
    root: &Path,
    min_age_secs: u64,
) -> TempCleanupReport {
    let mut rep = TempCleanupReport::default();
    let Ok(canon_root) = fs::canonicalize(root) else {
        return rep;
    };
    let now = SystemTime::now();
    for item in &preview.items {
        let Some(name_os) = item.path.file_name().and_then(|s| s.to_str()) else {
            rep.skipped_locked += 1;
            continue;
        };
        if name_os.to_ascii_lowercase().starts_with("rust-pet-flush-") {
            rep.skipped_locked += 1;
            continue;
        }
        if !path_confined_to_root(&item.path, &canon_root) {
            rep.skipped_locked += 1;
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&item.path) else {
            continue;
        };
        if is_reparse_point(&meta) || !is_older_than(&meta, now, min_age_secs) {
            rep.skipped_locked += 1;
            continue;
        }
        if item.is_dir {
            remove_dir_safe_recursive(&item.path, &canon_root, 0, Some(min_age_secs), None, &mut rep);
        } else if meta.is_file() {
            let sz = meta.len();
            if fs::remove_file(&item.path).is_ok() {
                rep.freed_bytes = rep.freed_bytes.saturating_add(sz);
                rep.removed_files += 1;
            } else {
                rep.skipped_locked += 1;
            }
        }
    }
    rep
}

/// Executes a previously scanned TempCleanupPreview with full re-validation under %TEMP%.
pub fn execute_temp_cleanup(preview: &TempCleanupPreview) -> TempCleanupReport {
    execute_temp_cleanup_at(preview, &std::env::temp_dir(), TEMP_MIN_AGE_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_temp_cleanup_guards_and_manual_recursive_delete() {
        let base = std::env::temp_dir().join(format!(
            "rust_pet_temp_clean_test_{}",
            crate::core::assistant::new_id("tc")
        ));
        let _ = fs::create_dir_all(base.join("scoped_dir_999").join("sub"));
        let _ = fs::create_dir_all(base.join("empty_old_dir"));
        fs::write(base.join("old.tmp"), b"12345").unwrap();
        fs::write(base.join("crash.dmp"), b"abcdef").unwrap();
        fs::write(base.join("keep.txt"), b"keep").unwrap();
        fs::write(base.join("rust-pet-flush-123.tmp"), b"guard").unwrap();
        fs::write(base.join("scoped_dir_999").join("sub").join("a.bin"), b"xyz").unwrap();

        let fresh = scan_temp_dir_at(&base, TEMP_MIN_AGE_SECS);
        assert_eq!(fresh.items.len(), 0);

        let mut prev = scan_temp_dir_at(&base, 0);
        assert_eq!(prev.file_count, 2);
        assert_eq!(prev.dir_count, 2);
        assert!(prev.total_bytes >= 14);

        prev.items.push(TempCleanupItem {
            path: PathBuf::from(r"C:\Windows\notepad.exe"),
            bytes: 100,
            is_dir: false,
        });
        prev.items.push(TempCleanupItem {
            path: base.join("rust-pet-flush-123.tmp"),
            bytes: 5,
            is_dir: false,
        });

        let rep = execute_temp_cleanup_at(&prev, &base, 0);
        assert_eq!(rep.removed_files, 3);
        assert_eq!(rep.removed_dirs, 3);
        assert_eq!(rep.skipped_locked, 2);
        assert!(base.join("keep.txt").exists());
        assert!(base.join("rust-pet-flush-123.tmp").exists());

        // B2-#5: fresh file must be skipped when execute_temp_cleanup_at re-verifies min_age_secs
        let fresh_file = base.join("fresh.tmp");
        fs::write(&fresh_file, b"new").unwrap();
        let forged = TempCleanupPreview {
            total_bytes: 3,
            file_count: 1,
            dir_count: 0,
            items: vec![TempCleanupItem {
                path: fresh_file.clone(),
                bytes: 3,
                is_dir: false,
            }],
        };
        let rep2 = execute_temp_cleanup_at(&forged, &base, TEMP_MIN_AGE_SECS);
        assert_eq!(rep2.removed_files, 0);
        assert_eq!(rep2.skipped_locked, 1);
        assert!(fresh_file.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_p2_18_path_confined_blocks_parent_dir_bypass() {
        let base = std::env::temp_dir().join(format!("rust_pet_p2_18_dotdot_{}", std::process::id()));
        let sub = base.join("sub");
        let _ = fs::create_dir_all(&sub);
        let canon_root = fs::canonicalize(&base).unwrap();
        let ok_file = sub.join("ok.tmp");
        assert!(path_confined_to_root(&ok_file, &canon_root));

        let escape_via_parent = canon_root.join("sub").join("..").join("..").join("escape.tmp");
        assert!(!path_confined_to_root(&escape_via_parent, &canon_root));
        let escape_direct = canon_root.join("..").join("outside.tmp");
        assert!(!path_confined_to_root(&escape_direct, &canon_root));

        let _ = fs::remove_dir_all(&base);
    }
}
