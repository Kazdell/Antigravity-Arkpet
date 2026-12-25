use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::ffi::{sp38_asset_load, sp38_asset_release, sp38_create_from_asset, sp38_last_error};

type AssetKey = (PathBuf, PathBuf, u32);

static ASSET_POOL: OnceLock<Mutex<HashMap<AssetKey, Weak<SpineSharedAsset>>>> = OnceLock::new();

fn pool() -> &'static Mutex<HashMap<AssetKey, Weak<SpineSharedAsset>>> {
    ASSET_POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn last_c_error() -> String {
    unsafe {
        let p = sp38_last_error();
        if p.is_null() {
            "Unknown Spine error".to_string()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

/// Shared read-only Spine 3.8 asset (`spAtlas` + `spSkeletonData`).
/// Never shares mutable `spAnimationStateData`.
pub struct SpineSharedAsset {
    raw: *mut c_void,
    key: AssetKey,
}

// SAFETY: `spAtlas` and `spSkeletonData` are strictly read-only after `sp38_asset_load`
// and are only freed once when the final `Arc<SpineSharedAsset>` drops.
unsafe impl Send for SpineSharedAsset {}
unsafe impl Sync for SpineSharedAsset {}

impl SpineSharedAsset {
    pub(super) fn as_raw(&self) -> *mut c_void {
        self.raw
    }
}

impl Drop for SpineSharedAsset {
    fn drop(&mut self) {
        if let Ok(mut map) = pool().lock() {
            if let Some(existing) = map.get(&self.key) {
                if existing.strong_count() == 0 {
                    map.remove(&self.key);
                }
            }
        }
        if !self.raw.is_null() {
            unsafe { sp38_asset_release(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }
}

pub fn acquire_shared_asset(
    atlas_path: &Path,
    skel_path: &Path,
    scale: f32,
) -> Result<Arc<SpineSharedAsset>, String> {
    let key: AssetKey = (
        atlas_path.to_path_buf(),
        skel_path.to_path_buf(),
        scale.to_bits(),
    );

    if let Ok(mut map) = pool().lock() {
        if let Some(weak) = map.get(&key) {
            if let Some(arc) = weak.upgrade() {
                return Ok(arc);
            }
            map.remove(&key);
        }
    }

    let c_atlas = CString::new(atlas_path.to_string_lossy().as_bytes())
        .map_err(|e| e.to_string())?;
    let c_skel = CString::new(skel_path.to_string_lossy().as_bytes())
        .map_err(|e| e.to_string())?;

    let raw = unsafe { sp38_asset_load(c_atlas.as_ptr(), c_skel.as_ptr(), scale) };
    if raw.is_null() {
        return Err(last_c_error());
    }

    let candidate = Arc::new(SpineSharedAsset {
        raw,
        key: key.clone(),
    });

    if let Ok(mut map) = pool().lock() {
        if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
            // Another thread loaded the same asset concurrently; drop our duplicate safely.
            drop(map);
            drop(candidate);
            return Ok(existing);
        }
        map.insert(key, Arc::downgrade(&candidate));
    }

    Ok(candidate)
}

pub(super) fn create_instance_from_asset(
    asset: &SpineSharedAsset,
    premultiplied: bool,
) -> Result<*mut c_void, String> {
    let handle = unsafe { sp38_create_from_asset(asset.as_raw(), i32::from(premultiplied)) };
    if handle.is_null() {
        return Err(last_c_error());
    }
    Ok(handle)
}

#[cfg(test)]
pub(super) fn lookup_weak_asset(
    atlas_path: &Path,
    skel_path: &Path,
    scale: f32,
) -> Option<Weak<SpineSharedAsset>> {
    let key: AssetKey = (
        atlas_path.to_path_buf(),
        skel_path.to_path_buf(),
        scale.to_bits(),
    );
    pool().lock().ok()?.get(&key).cloned()
}
