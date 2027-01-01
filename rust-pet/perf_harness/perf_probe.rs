//! Headless Vitest-style & fast-anything Interleaved A/B performance probe.
//!
//! Run: `cargo run --release --features perf_probe -- --perf-probe`

mod ui_bench;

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

pub(crate) fn run(args: &[String]) {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let app_root = manifest_dir.parent().unwrap_or(&manifest_dir).to_path_buf();
    if args.iter().any(|a| a == "--ui") {
        ui_bench::run_ui_probe(&app_root);
        return;
    }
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
    run_perf_p4_p5(&app_root);
    run_w0_baseline(&app_root, &tmp_dir, &store, &mcp, &scopes);
    snapshot_process_telemetry("AFTER");
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

fn run_perf_p4_p5(app_root: &Path) {
    use crate::engine::poses::CustomPoseStore;
    use crate::engine::PetPlayer;
    use crate::platform::gfx::{
        blit_rgba_premul, blit_rgba_premul_clipped, zero_rgba_rect, DibSurface, RectI,
    };

    // P4: Spine sp38_render_ex on a real cached Arknights model at desktopSize 184 (~220px height)
    let rig_data = app_root.join("rig-data");
    let cache_root = rig_data.join("ark-models").join("cache");
    let poses = CustomPoseStore::load(&rig_data.join("spine").join("custom_poses.json"));
    let mut player = PetPlayer::load_by_id("ark:248_mgllan_epoque#60", &cache_root, &poses);
    if !matches!(player, PetPlayer::None) {
        let mut rgba = Vec::new();
        measure_single("P4::Spine::sp38_render_184px", 15, || {
            let (w, h) = player.step_and_render_desktop_rgba(
                "idle",
                0.033,
                false,
                true,
                0,
                false,
                195,
                396,
                260,
                &mut rgba,
            );
            std::hint::black_box((w, h, player.last_render_bbox()));
        });
        let bbox = player.last_render_bbox();
        let bad_pma = rgba.as_chunks::<4>().0.iter().any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
        println!("P4_CHECK: bbox={bbox:?} pma_ok={}", !bad_pma);
    }

    // P5: Interleaved A/B — Full canvas clear/blit/swizzle vs Dirty-rect clear/blit/swizzle
    let (cw, ch) = (396usize, 396usize);
    let len = cw * ch * 4;
    let dirty = RectI::new(110, 80, 140, 210);
    let mut sprite = vec![0u8; len];
    for y in 80..290 {
        for x in 110..250 {
            let i = (y * cw + x) * 4;
            sprite[i] = 180;
            sprite[i + 1] = 140;
            sprite[i + 2] = 220;
            sprite[i + 3] = 255;
        }
    }
    let mut canvas_a = vec![0u8; len];
    let mut canvas_b = vec![0u8; len];
    let mut surf_a = DibSurface::new(cw as i32, ch as i32);
    let mut surf_b = DibSurface::new(cw as i32, ch as i32);
    // Warm identical initial state
    blit_rgba_premul(&mut canvas_a, (cw, ch), &sprite, (cw, ch), (0, 0));
    surf_a.present_rgba_dirty(&canvas_a, None);
    blit_rgba_premul_clipped(&mut canvas_b, (cw, ch), &sprite, (cw, ch), (0, 0), dirty);
    surf_b.present_rgba_dirty(&canvas_b, Some(dirty));
    let p5_match = canvas_a == canvas_b && surf_a.as_mut_slice() == surf_b.as_mut_slice();
    measure_ab(
        "P5::Gfx::dirty_composite",
        |is_b| {
            if is_b {
                zero_rgba_rect(&mut canvas_b, cw, ch, dirty);
                blit_rgba_premul_clipped(&mut canvas_b, (cw, ch), &sprite, (cw, ch), (0, 0), dirty);
                let _ = surf_b.present_rgba_dirty(&canvas_b, Some(dirty));
            } else {
                canvas_a.fill(0);
                blit_rgba_premul(&mut canvas_a, (cw, ch), &sprite, (cw, ch), (0, 0));
                let _ = surf_a.present_rgba_dirty(&canvas_a, None);
            }
        },
        p5_match,
    );
}

fn measure_single<F: FnMut()>(label: &str, runs: usize, mut f: F) {
    f(); // warmup
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t0 = Instant::now();
        f();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (p50, p95, max) = stats(samples);
    println!("{:<34} | p50={:>8.3} ms | p95={:>8.3} ms | max={:>8.3} ms", label, p50, p95, max);
}

fn run_w0_baseline(
    app_root: &Path,
    tmp_dir: &Path,
    store: &Arc<AssistantStore>,
    mcp: &Arc<McpServerHandle>,
    scopes: &[String],
) {
    use std::io::Write;
    use crate::core::telemetry::{TelemetryCollector, TelemetryPrefs};
    use crate::core::telemetry::transcript::TranscriptCache;
    use crate::platform::desktop_ctl::capture::capture_rect_bgra_gdi;
    use crate::platform::desktop_ctl::reflex_vision::match_template_sad;
    use crate::platform::desktop_ctl::CaptureRect;
    use crate::platform::sys::cleanup::{
        scan_app_cache_preview, scan_temp_cleanup_preview, scan_top_process_groups,
    };

    println!();
    println!("=== W0 BASELINE PROBE (v0.8.13, release, 1 warmup + 7 runs) ===");

    // 1. Cold-start catalog load
    let rig_data = app_root.join("rig-data");
    measure_single("W0::cold_load_catalog", 7, || {
        let _ = load_catalog(&rig_data, app_root, "vi");
    });

    // 2. CreateToolhelp32Snapshot / process group scan
    measure_single("W0::toolhelp32_scan_top_procs", 7, || {
        let _ = scan_top_process_groups(10);
    });

    // 3. Telemetry tick on live brain_dir
    let mut tel = TelemetryCollector::new(app_root, tmp_dir);
    let prefs = TelemetryPrefs::default();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let day_start = now_ms - (now_ms % 86_400_000);
    measure_single("W0::telemetry_collect_tick", 7, || {
        let _ = tel.collect(&prefs, now_ms, day_start, None);
    });

    // 4. read_tools (ws_read_file on 1.9 MB file, just under 2 MB MAX_READ_FILE_BYTES, lines 1..50)
    let big_file = tmp_dir.join("big_1_9mb.txt");
    if let Ok(mut f) = std::fs::File::create(&big_file) {
        let line = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde\n";
        for _ in 0..(1900 * 1024 / 64) {
            let _ = f.write_all(line.as_bytes());
        }
    }
    let tmp_str = tmp_dir.to_string_lossy().to_string();
    if let Ok(ws_tmp) = store.create_workspace("PerfTmp", Some(&tmp_str)) {
        store.update_workspace_flags(&ws_tmp.id, Some(true), Some(false));
        let _ = store.set_active_workspace(&ws_tmp.id);
    }
    let mut read_args = Map::new();
    read_args.insert("path".into(), json!(big_file.to_string_lossy().to_string()));
    read_args.insert("start_line".into(), json!(1));
    read_args.insert("end_line".into(), json!(50));
    measure_single("W0::read_tools_1.9MB_head50", 7, || {
        let _ = mcp.probe_mcp_call("ws_read_file", &read_args, scopes);
    });

    // 5. temp_clean & app_cache preview
    measure_single("W0::temp_clean_preview", 5, || {
        let _ = scan_temp_cleanup_preview();
    });
    measure_single("W0::app_cache_preview", 5, || {
        let _ = scan_app_cache_preview();
    });

    // 6. transcript.rs (append 1 NDJSON line to 500-line file + TranscriptCache::load)
    let tr_file = tmp_dir.join("transcript_w0.jsonl");
    if let Ok(mut f) = std::fs::File::create(&tr_file) {
        for i in 0..500usize {
            let _ = writeln!(
                f,
                "{{\"type\":\"assistant\",\"timestamp\":\"2026-12-29T10:00:{:02}Z\",\"message\":{{\"model\":\"claude-sonnet-4\",\"usage\":{{\"input_tokens\":1200,\"cache_read_input_tokens\":8000,\"output_tokens\":320}},\"content\":[{{\"type\":\"text\",\"text\":\"Step {} payload with realistic text content for baseline benchmark.\"}}]}}}}",
                i % 60, i
            );
        }
    }
    let mut tr_cache = TranscriptCache::default();
    let _ = tr_cache.load("w0-conv", &tr_file);
    let mut append_idx = 0usize;
    measure_single("W0::transcript_append_1line", 7, || {
        append_idx += 1;
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&tr_file) {
            let _ = writeln!(
                f,
                "{{\"type\":\"assistant\",\"timestamp\":\"2026-12-29T10:05:00Z\",\"message\":{{\"model\":\"claude-sonnet-4\",\"usage\":{{\"input_tokens\":1300,\"cache_read_input_tokens\":8200,\"output_tokens\":350}},\"content\":[{{\"type\":\"text\",\"text\":\"Append line {}\"}}]}}}}",
                append_idx
            );
        }
        let _ = tr_cache.load("w0-conv", &tr_file);
    });

    // 7. capture.rs (GDI 1280x720 consecutive frames)
    let rect = CaptureRect { x: 0, y: 0, width: 1280, height: 720 };
    measure_single("W0::capture_gdi_720p_1frame", 11, || {
        let _ = capture_rect_bgra_gdi(rect);
    });

    // 8. reflex_vision.rs (1920x1080 BGRA + 32x32 template: worst-case bottom-right hit & full miss)
    let (fw, fh) = (1920usize, 1080usize);
    let mut frame = vec![0u8; fw * fh * 4];
    for y in 0..fh {
        for x in 0..fw {
            let o = (y * fw + x) * 4;
            frame[o] = ((x * 3 + y * 5) & 0xFF) as u8;
            frame[o + 1] = ((x * 7 + y * 2) & 0xFF) as u8;
            frame[o + 2] = ((x + y * 11) & 0xFF) as u8;
            frame[o + 3] = 255;
        }
    }
    let (tw, th) = (32usize, 32usize);
    let mut tpl_hit = vec![0u8; tw * th * 4];
    let (hx, hy) = (fw - tw - 4, fh - th - 4);
    for ty in 0..th {
        let s = ((hy + ty) * fw + hx) * 4;
        let d = ty * tw * 4;
        tpl_hit[d..d + tw * 4].copy_from_slice(&frame[s..s + tw * 4]);
    }
    let tpl_miss = vec![123u8; tw * th * 4];
    measure_single("W0::reflex_vision_1080p_hit", 5, || {
        let hit = match_template_sad(&frame, fw as u32, fh as u32, &tpl_hit, tw as u32, th as u32, 32 * 32 * 12);
        std::hint::black_box(hit);
    });
    measure_single("W0::reflex_vision_1080p_miss", 5, || {
        let hit = match_template_sad(&frame, fw as u32, fh as u32, &tpl_miss, tw as u32, th as u32, 32 * 32 * 12);
        std::hint::black_box(hit);
    });
}
