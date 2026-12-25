//! Per-monitor topology layout memory stored in `runtime_dir()/layouts.json`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Monitor work area rectangle: `(left, top, right, bottom)` in virtual screen coordinates.
pub type WorkRect = (i32, i32, i32, i32);

/// Computes a deterministic topology key invariant to `EnumDisplayMonitors` enumeration order.
pub fn compute_topology_key(work_rects: &[WorkRect]) -> String {
    let mut sorted: Vec<WorkRect> = work_rects.to_vec();
    sorted.sort_unstable();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (l, t, r, b) in &sorted {
        for v in [*l, *t, *r, *b] {
            for byte in v.to_le_bytes() {
                hash ^= byte as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    format!("topo_{}_{hash:016x}", sorted.len())
}

pub fn monitor_rect_key(r: WorkRect) -> String {
    format!("{},{},{},{}", r.0, r.1, r.2, r.3)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedPetLayout {
    pub monitor_key: String,
    pub rel_x: f32,
    pub rel_y: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutMemoryStore {
    #[serde(default)]
    pub layouts: BTreeMap<String, SavedPetLayout>,
}

#[allow(dead_code)]
impl LayoutMemoryStore {
    pub fn load(rt_dir: &Path) -> Self {
        let path = rt_dir.join("layouts.json");
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, rt_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(rt_dir)?;
        let path = rt_dir.join("layouts.json");
        let tmp = rt_dir.join("layouts.json.tmp");
        let data = serde_json::to_string_pretty(self)
            .map_err(std::io::Error::other)?;
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &path)
    }

    /// Records the pet's position relative to the `work_rect` of the specific monitor containing it.
    pub fn record_position(
        &mut self,
        work_rects: &[WorkRect],
        pet_x: i32,
        pet_y: i32,
        win_w: i32,
        win_h: i32,
    ) -> Option<String> {
        let mon = find_containing_or_nearest_monitor(work_rects, pet_x + win_w / 2, pet_y + win_h / 2)?;
        let span_x = (mon.2 - mon.0 - win_w).max(1) as f32;
        let span_y = (mon.3 - mon.1 - win_h).max(1) as f32;
        let rel_x = ((pet_x - mon.0) as f32 / span_x).clamp(0.0, 1.0);
        let rel_y = ((pet_y - mon.1) as f32 / span_y).clamp(0.0, 1.0);
        let key = compute_topology_key(work_rects);
        self.layouts.insert(
            key.clone(),
            SavedPetLayout {
                monitor_key: monitor_rect_key(mon),
                rel_x,
                rel_y,
            },
        );
        Some(key)
    }

    /// Restores the saved pet position for `work_rects`, strictly clamped inside the target monitor's bounds.
    pub fn restore_position(
        &self,
        work_rects: &[WorkRect],
        win_w: i32,
        win_h: i32,
    ) -> Option<(i32, i32)> {
        if work_rects.is_empty() {
            return None;
        }
        let key = compute_topology_key(work_rects);
        let saved = self.layouts.get(&key)?;
        let mon = work_rects
            .iter()
            .copied()
            .find(|&r| monitor_rect_key(r) == saved.monitor_key)
            .unwrap_or(work_rects[0]);
        let max_x = (mon.2 - win_w).max(mon.0);
        let max_y = (mon.3 - win_h).max(mon.1);
        let span_x = (max_x - mon.0) as f32;
        let span_y = (max_y - mon.1) as f32;
        let x = (mon.0 + (saved.rel_x.clamp(0.0, 1.0) * span_x).round() as i32).clamp(mon.0, max_x);
        let y = (mon.1 + (saved.rel_y.clamp(0.0, 1.0) * span_y).round() as i32).clamp(mon.1, max_y);
        Some((x, y))
    }
}

fn find_containing_or_nearest_monitor(work_rects: &[WorkRect], cx: i32, cy: i32) -> Option<WorkRect> {
    if let Some(&m) = work_rects
        .iter()
        .find(|&&(l, t, r, b)| cx >= l && cx < r && cy >= t && cy < b)
    {
        return Some(m);
    }
    work_rects.iter().copied().min_by_key(|&(l, t, r, b)| {
        let dx = (cx - (l + r) / 2) as i64;
        let dy = (cy - (t + b) / 2) as i64;
        dx * dx + dy * dy
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_topology_key_invariant_to_monitor_order() {
        let a = [(0, 0, 1920, 1040), (-1920, 0, 0, 1040)];
        let b = [(-1920, 0, 0, 1040), (0, 0, 1920, 1040)];
        assert_eq!(compute_topology_key(&a), compute_topology_key(&b));
        assert_ne!(compute_topology_key(&a), compute_topology_key(&[(0, 0, 1920, 1040)]));
    }

    #[test]
    fn test_single_and_dual_negative_monitor_clamp_with_dpi() {
        let mut store = LayoutMemoryStore::default();
        let single = [(0, 0, 1920, 1040)];
        let dual = [(0, 0, 1920, 1040), (-2560, -1440, 0, 0)];

        store.record_position(&single, 1500, 800, 220, 240);
        store.record_position(&dual, -2500, -1400, 220, 240);

        let dual_rev = [(-2560, -1440, 0, 0), (0, 0, 1920, 1040)];
        let (dx, dy) = store.restore_position(&dual_rev, 360, 380).unwrap();
        assert!((-2560..=(0 - 360)).contains(&dx), "dx={dx} out of negative monitor X bounds");
        assert!((-1440..=(0 - 380)).contains(&dy), "dy={dy} out of negative monitor Y bounds");

        let (sx, sy) = store.restore_position(&single, 220, 240).unwrap();
        assert!((0..=(1920 - 220)).contains(&sx));
        assert!((0..=(1040 - 240)).contains(&sy));
    }

    #[test]
    fn test_layout_store_save_and_load_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("rust_pet_layout_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut store = LayoutMemoryStore::default();
        let mons = [(0, 0, 1920, 1040)];
        store.record_position(&mons, 900, 500, 200, 220);
        store.save(&tmp).unwrap();

        let loaded = LayoutMemoryStore::load(&tmp);
        assert_eq!(loaded.restore_position(&mons, 200, 220), store.restore_position(&mons, 200, 220));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
