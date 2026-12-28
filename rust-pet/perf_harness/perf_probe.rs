//! Headless Vitest-style & fast-anything Interleaved A/B performance probe.
//!
//! Run: `cargo run --release --features perf_probe -- --perf-probe`

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc};
use std::time::Instant;

use serde_json::{json, Map};

use crate::bridges::mcp_server::McpServerHandle;
use crate::core::assistant::{new_id, path_is_hard_denied, AssistantStore};
use crate::engine::catalog::{load_catalog, load_catalog_baseline};

const WARMUP_RUNS: usize = 1;
const MEASURE_RUNS: usize = 11;

fn stats(mut s: Vec<f64>) -> (f64, f64, f64) {
    s.sort_by(|a, b| a.total_cmp(b));
    let p50 = s[s.len() / 2];
    let p95_idx = (((s.len() as f64) * 0.95).ceil() as usize).saturating_sub(1);
    let p95 = s[p95_idx.min(s.len() - 1)];
    let max = s[s.len() - 1];
    (p50, p95, max)
}

fn measure_aa_noise<F: FnMut()>(mut f: F) -> f64 {
    for _ in 0..WARMUP_RUNS {
        f();
    }
    let mut a1 = Vec::with_capacity(MEASURE_RUNS);
    let mut a2 = Vec::with_capacity(MEASURE_RUNS);
    for i in 0..MEASURE_RUNS {
        if i % 2 == 0 {
            let t0 = Instant::now();
            f();
            a1.push(t0.elapsed().as_secs_f64() * 1000.0);
            let t1 = Instant::now();
            f();
            a2.push(t1.elapsed().as_secs_f64() * 1000.0);
        } else {
            let t1 = Instant::now();
            f();
            a2.push(t1.elapsed().as_secs_f64() * 1000.0);
            let t0 = Instant::now();
            f();
            a1.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let (p50_1, _, _) = stats(a1);
    let (p50_2, _, _) = stats(a2);
    let base = ((p50_1 + p50_2) * 0.5).max(1e-6);
    ((p50_1 - p50_2).abs() / base).max(0.05)
}

fn measure_ab<F: FnMut(bool)>(label: &str, mut run: F, output_match: bool) {
    let noise_aa = measure_aa_noise(|| run(false));
    for _ in 0..WARMUP_RUNS {
        run(false);
        run(true);
    }
    let mut sa = Vec::with_capacity(MEASURE_RUNS);
    let mut sb = Vec::with_capacity(MEASURE_RUNS);
    for i in 0..MEASURE_RUNS {
        if i % 2 == 0 {
            let t0 = Instant::now();
            run(false);
            sa.push(t0.elapsed().as_secs_f64() * 1000.0);
            let t1 = Instant::now();
            run(true);
            sb.push(t1.elapsed().as_secs_f64() * 1000.0);
        } else {
            let t1 = Instant::now();
            run(true);
            sb.push(t1.elapsed().as_secs_f64() * 1000.0);
            let t0 = Instant::now();
            run(false);
            sa.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let (a_p50, a_p95, _) = stats(sa);
    let (b_p50, b_p95, _) = stats(sb);
    let gain = (a_p50 - b_p50) / a_p50.max(1e-6);
    let threshold = (2.0 * noise_aa).max(0.10);
    let verdict = if !output_match {
        "FAIL (OUTPUT_MISMATCH)"
    } else if gain > threshold {
        "VERIFIED SPEEDUP"
    } else {
        "INCONCLUSIVE"
    };
    println!(
        "{:<28} {:>8.3} {:>8.3} | {:>8.3} {:>8.3} | {:>+7.1}% | {:>6.1}% | {:<5} | {}",
        label,
        a_p50,
        a_p95,
        b_p50,
        b_p95,
        gain * 100.0,
        noise_aa * 100.0,
        if output_match { "100%" } else { "DIFF" },
        verdict
    );
}

fn snapshot_process_telemetry(tag: &str) {
    let pid = std::process::id();
    let script = format!(
        "$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue;          $c = (Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}' -ErrorAction SilentlyContinue | Measure-Object).Count;          if ($p) {{ 'WorkingSetMB=' + [math]::Round($p.WorkingSet64/1MB, 2) + ' Threads=' + $p.Threads.Count + ' Handles=' + $p.HandleCount + ' ChildProcs=' + $c }}"
    );
    if let Ok(out) = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output()
    {
        let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !txt.is_empty() {
            println!("RESOURCE_TELEMETRY[{tag}]: {txt}");
        }
    }
}

/// Exact pre-P1b baseline walker (double open/read + per-line to_ascii_lowercase String alloc).
fn baseline_walker_search(root: &Path, query: &str, limit: usize) -> Vec<(String, u64)> {
    let q_lower = query.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(root.to_path_buf());
    while let Some(dir) = queue.pop_front() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let fpath = entry.path();
            if path_is_hard_denied(&fpath) {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                queue.push_back(fpath);
            } else {
                let Ok(meta) = std::fs::metadata(&fpath) else { continue };
                if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
                    continue;
                }
                let Ok(mut f) = std::fs::File::open(&fpath) else { continue };
                let mut probe = [0u8; 512];
                let Ok(n) = f.read(&mut probe) else { continue };
                if probe[..n].contains(&0) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&fpath) else { continue };
                let rel = fpath
                    .strip_prefix(root)
                    .unwrap_or(&fpath)
                    .to_string_lossy()
                    .replace('\\', "/");
                for (idx, line) in text.lines().enumerate() {
                    if line.to_ascii_lowercase().contains(&q_lower) {
                        out.push((rel.clone(), (idx + 1) as u64));
                        if out.len() >= limit {
                            return out;
                        }
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn run(_args: &[String]) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app_root = manifest_dir.parent().unwrap_or(&manifest_dir).to_path_buf();
    let rig_data = app_root.join("rig-data");
    let src_root = manifest_dir.join("src");
    let tmp_dir = std::env::temp_dir().join(format!("arkpet_perf_ab_{}", new_id("ab")));
    let _ = std::fs::create_dir_all(&tmp_dir);

    let store = Arc::new(AssistantStore::load(&tmp_dir));
    let src_str = src_root.to_string_lossy().to_string();
    if let Ok(ws) = store.create_workspace("PerfAB", Some(&src_str)) {
        store.update_workspace_flags(&ws.id, Some(true), Some(false));
        let _ = store.set_active_workspace(&ws.id);
    }
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let mcp = Arc::new(McpServerHandle::start_with_enabled(
        Arc::clone(&store),
        tmp_dir.clone(),
        cmd_tx,
        json!({ "online": true }),
        false,
    ));

    snapshot_process_telemetry("BEFORE");
    println!();
    println!("=== INTERLEAVED A/B VERIFICATION (1 warm-up + 11 pairs, release) ===");
    println!(
        "{:<28} {:>8} {:>8} | {:>8} {:>8} | {:>8} | {:>7} | {:<5} | Verdict",
        "Case", "A_P50", "A_P95", "B_P50", "B_P95", "Gain%", "NoiseAA", "Match"
    );
    println!("{}", "-".repeat(112));

    // P1: walker_old vs ws_search_text (walker_new or rg) on real rust-pet/src (216+ files)
    let scopes = vec!["pet:*".to_string(), "ws:read".to_string()];
    let mut search_args = Map::new();
    search_args.insert("path".into(), json!(src_str));
    search_args.insert("query".into(), json!("fn load_catalog"));
    search_args.insert("limit".into(), json!(50));

    let mut a_out = baseline_walker_search(&src_root, "fn load_catalog", 50);
    a_out.sort();
    let b_res = mcp.probe_mcp_call("ws_search_text", &search_args, &scopes);
    let b_engine = b_res.get("engine").and_then(|v| v.as_str()).unwrap_or("?");
    let mut b_out: Vec<(String, u64)> = b_res
        .get("matches")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    Some((
                        m.get("file")?.as_str()?.to_string(),
                        m.get("line")?.as_u64()?,
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    b_out.sort();
    let p1_match = a_out == b_out && !a_out.is_empty();
    measure_ab(
        &format!("P1::ws_search({b_engine})"),
        |is_b| {
            if is_b {
                let _ = mcp.probe_mcp_call("ws_search_text", &search_args, &scopes);
            } else {
                let _ = baseline_walker_search(&src_root, "fn load_catalog", 50);
            }
        },
        p1_match,
    );

    // P3: Core::load_catalog baseline (seq find_rig_files) vs optimized (4-worker dir_has_valid_rig + sorted brands + zero-alloc cmp)
    let cat_a = load_catalog_baseline(&rig_data, &app_root, "vi");
    let cat_b = load_catalog(&rig_data, &app_root, "vi");
    let json_a = serde_json::to_string(&cat_a).unwrap_or_default();
    let json_b = serde_json::to_string(&cat_b).unwrap_or_default();
    let p3_match = !json_a.is_empty()
        && json_a == json_b
        && cat_a.by_id.len() == cat_b.by_id.len()
        && cat_a.by_safe_key.len() == cat_b.by_safe_key.len();
    measure_ab(
        "P3::Core::load_catalog",
        |is_b| {
            let _ = if is_b {
                load_catalog(&rig_data, &app_root, "vi")
            } else {
                load_catalog_baseline(&rig_data, &app_root, "vi")
            };
        },
        p3_match,
    );

    println!("{}", "-".repeat(112));
    snapshot_process_telemetry("AFTER");
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
