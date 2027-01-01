//! Headless Studio UI per-tab, multi-DPI (W1-W6), and Companion Cadence A/B probe (--perf-probe --ui).

use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use serde_json::json;

use crate::bridges::mcp_server::McpServerHandle;
use crate::core::affinity::AffinityStore;
use crate::core::assistant::{new_id, AssistantStore};
use crate::core::desktop_control::{ControlConfig, DesktopController, Win32Backend};
use crate::core::persona::PersonaStore;
use crate::core::settings::{FormationMode, PetSettings, SnapshotMetrics};
use crate::core::sys_health::RamHistoryRing;
use crate::engine::catalog::load_catalog;
use crate::engine::poses::CustomPoseStore;
use crate::platform::gfx::{DibSurface, RectI};
use crate::platform::sys::ram_worker::RamSnapshotWorker;
use crate::ui::companions::formation::{compute_formation_target_x, step_idle_render_cadence};
use crate::ui::studio::StudioWindow;

use super::{measure_ab, snapshot_process_telemetry, stats, MEASURE_RUNS, WARMUP_RUNS};

const TABS: [&str; 8] = [
    "catalog", "assistant", "mcp", "workspaces", "companions", "quota", "system", "settings",
];

fn ab_toggle_mode() -> String {
    if let Some(arg) = std::env::args().find_map(|a| a.strip_prefix("--ab-toggle=").map(str::to_string)) {
        return arg.to_ascii_lowercase();
    }
    std::env::var("ARKPET_PERF_AB_MODE")
        .unwrap_or_else(|_| "all".to_string())
        .to_ascii_lowercase()
}

fn build_headless_studio(app_root: &Path, tmp_dir: &Path) -> (Box<StudioWindow>, Arc<McpServerHandle>) {
    let rig_data = app_root.join("rig-data");
    let store = Arc::new(AssistantStore::load(tmp_dir));
    let (cmd_tx, _cmd_rx) = mpsc::channel();
    let approval_tx = cmd_tx.clone();
    let mcp = Arc::new(McpServerHandle::start_with_enabled(
        Arc::clone(&store), tmp_dir.to_path_buf(), cmd_tx, json!({ "online": true }), false,
    ));
    let (act_tx, _act_rx) = mpsc::channel();
    let poses = Arc::new(CustomPoseStore::load(&rig_data.join("spine").join("custom_poses.json")));
    let catalog = Arc::new(load_catalog(&rig_data, app_root, "vi"));
    let affinity = Arc::new(AffinityStore::load(tmp_dir));
    let personas = Arc::new(PersonaStore::load(&rig_data));
    let overlay = Arc::new(crate::ui::overlay::AnnotationOverlayHandle::spawn());
    let desktop_ctl = Arc::new(DesktopController::new(
        Box::new(Win32Backend::default()),
        Arc::new(crate::app::OverlayAdapter(overlay)),
        Arc::new(crate::app::McpApprovalPrompter::new(approval_tx)),
        ControlConfig::default(),
    ));
    let ram_worker = Arc::new(RamSnapshotWorker::start(60_000));
    let ram_history = Arc::new(Mutex::new(RamHistoryRing::new()));
    let studio = StudioWindow::new(
        std::ptr::null_mut(), rig_data, store, Arc::clone(&mcp), act_tx, poses, catalog,
        affinity, personas, desktop_ctl, ram_worker, ram_history,
    );
    (studio, mcp)
}

fn baseline_swizzle_rect(surf: &mut DibSurface, rgba: &[u8], rect: RectI) {
    let x0 = rect.x.max(0).min(surf.w) as usize;
    let y0 = rect.y.max(0).min(surf.h) as usize;
    let x1 = (rect.x + rect.w).max(0).min(surf.w) as usize;
    let y1 = (rect.y + rect.h).max(0).min(surf.h) as usize;
    if x1 <= x0 || y1 <= y0 { return; }
    let stride = surf.w as usize * 4;
    let bgra = surf.as_mut_slice();
    for y in y0..y1 {
        let row_off = y * stride;
        for x in x0..x1 {
            let s = row_off + x * 4;
            bgra[s] = rgba[s + 2];
            bgra[s + 1] = rgba[s + 1];
            bgra[s + 2] = rgba[s];
            bgra[s + 3] = rgba[s + 3];
        }
    }
}

/// Benchmarks W1 (Cold First Paint), W2 (Steady Repaint), W3 (Hover Sweep 20pt), W4 (Scroll Sweep 20pt).
/// Returns average steady P50 across all 8 tabs for W5 Multi-DPI scaling ratio checks.
fn bench_resolution(studio: &mut StudioWindow, label: &str, w: i32, h: i32) -> f64 {
    let settings = PetSettings::default();
    let metrics = SnapshotMetrics::default();
    println!();
    println!("=== UI STUDIO BREAKDOWN [{label} {w}x{h}] (W1 Cold + {WARMUP_RUNS} warmup + {MEASURE_RUNS} steady) ===");
    println!("{:<12} | {:>7} | {:>7} | {:>7} | {:>7} | {:>7} | {:>9} | {:>7} | Status",
        "Tab", "W1_Cold", "W2_P50", "P95_ms", "Max_ms", "Layout", "Draw+Text", "Swizzle");
    println!("{}", "-".repeat(92));
    let mut steady_sum = 0.0f64;
    for tab in TABS {
        studio.perf_probe_prepare(w, h, tab, &settings, &metrics);
        let (_, _, _, cold_ms) = studio.perf_probe_render_frame();
        for _ in 0..WARMUP_RUNS { let _ = studio.perf_probe_render_frame(); }
        let (mut tot, mut lay, mut drw, mut swz) = (
            Vec::with_capacity(MEASURE_RUNS), Vec::with_capacity(MEASURE_RUNS),
            Vec::with_capacity(MEASURE_RUNS), Vec::with_capacity(MEASURE_RUNS),
        );
        for _ in 0..MEASURE_RUNS {
            let (l, d, s, t) = studio.perf_probe_render_frame();
            lay.push(l); drw.push(d); swz.push(s); tot.push(t);
        }
        let (p50, p95, max) = stats(tot);
        let (l50, _, _) = stats(lay);
        let (d50, _, _) = stats(drw);
        let (s50, _, _) = stats(swz);
        steady_sum += p50;
        let status = if p50 < 8.0 && cold_ms <= 25.0 { "OK" } else if p50 <= 16.6 { "WARN" } else { "SLOW" };
        println!("{:<12} | {:>7.3} | {:>7.3} | {:>7.3} | {:>7.3} | {:>7.3} | {:>9.3} | {:>7.3} | {}",
            tab, cold_ms, p50, p95, max, l50, d50, s50, status);
    }
    studio.perf_probe_prepare(w, h, "catalog", &settings, &metrics);
    let _ = studio.perf_probe_render_frame();
    let mut hov_ms = Vec::with_capacity(20);
    for i in 0..20 {
        let t0 = Instant::now();
        studio.perf_probe_hover_step(260 + (i % 5) * 110, 120 + (i / 5) * 60);
        hov_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (hp50, hp95, hmax) = stats(hov_ms);
    let mut scr_ms = Vec::with_capacity(20);
    for i in 0..20 {
        let t0 = Instant::now();
        studio.perf_probe_scroll_step(i * 48);
        scr_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let (sp50, sp95, smax) = stats(scr_ms);
    println!("INTERACTION[{label}]: W3_hover20 P50={hp50:.3}ms P95={hp95:.3}ms Max={hmax:.3}ms | W4_scroll20 P50={sp50:.3}ms P95={sp95:.3}ms Max={smax:.3}ms");
    steady_sum / (TABS.len() as f64)
}

fn bench_companion_cadence_and_formation() {
    println!();
    println!("=== COMPANION MULTI-PET IDLE CADENCE & FORMATION A/B (Sprint 7.5) ===");
    println!("{:<28} {:>8} {:>8} | {:>8} {:>8} | {:>8} | {:>7} | {:<5} | Verdict",
        "Case", "A_P50", "A_P95", "B_P50", "B_P95", "Gain%", "NoiseAA", "Match");
    println!("{}", "-".repeat(112));

    // Verify stationary 4-pet redraw count ratio over 1 second (60 ticks @ 16.67ms)
    let mut accums = [0.0f32; 4];
    let mut calm_draws = 0u32;
    for _ in 0..60 {
        for acc in &mut accums {
            if step_idle_render_cadence(acc, 1.0 / 60.0, true).is_some() {
                calm_draws += 1;
            }
        }
    }
    let full_draws = 4u32 * 60;
    let redraw_ratio = (calm_draws as f64) / (full_draws as f64);

    // Interleaved A/B: simulate lightweight per-frame sprite blit budget (64x64 RGBA) at 60Hz vs 18Hz cadence
    let mut buf_a = vec![0u8; 64 * 64 * 4];
    let mut buf_b = vec![0u8; 64 * 64 * 4];
    measure_ab("companion_4pet_idle_cadence", |is_b| {
        let mut local_acc = [0.0f32; 4];
        for tick in 0..60u32 {
            for (slot_i, acc) in local_acc.iter_mut().enumerate() {
                let should_draw = if is_b {
                    step_idle_render_cadence(acc, 1.0 / 60.0, true).is_some()
                } else {
                    true
                };
                if should_draw {
                    let dst = if is_b { &mut buf_b } else { &mut buf_a };
                    let fill = ((tick + slot_i as u32) & 0xFF) as u8;
                    dst.fill(fill);
                }
            }
        }
    }, calm_draws < full_draws);

    // Formation target math sanity + throughput check
    let mut acc_x = 0.0f32;
    for mode in [FormationMode::Line, FormationMode::VFormation, FormationMode::Orbit] {
        for idx in 0..4 {
            if let Some(tx) = compute_formation_target_x(mode, 960.0, idx, 4, 120.0, 0.75) {
                acc_x += tx;
            }
        }
    }
    println!(
        "W6_IDLE_CADENCE: 4pets_calm_draws={calm_draws}/{full_draws} (redraw_ratio={redraw_ratio:.3}) | formation_checksum={acc_x:.1}"
    );
}

pub(super) fn run_ui_probe(app_root: &Path) {
    let ab_mode = ab_toggle_mode();
    let tmp_dir = std::env::temp_dir().join(format!("arkpet_ui_perf_{}", new_id("ui")));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let (mut studio, mcp) = build_headless_studio(app_root, &tmp_dir);
    snapshot_process_telemetry("UI_BEFORE");
    let avg_100 = bench_resolution(&mut studio, "100%_DPI", 1220, 760);
    let _avg_125 = bench_resolution(&mut studio, "125%_DPI", 1525, 950);
    let avg_150 = bench_resolution(&mut studio, "150%_DPI", 1830, 1140);
    let dpi_ratio = if avg_100 > 0.0001 { avg_150 / avg_100 } else { 0.0 };
    println!(
        "W5_MULTI_DPI: 100%_avg={avg_100:.3}ms | 150%_avg={avg_150:.3}ms | ratio={dpi_ratio:.2}x (target <= 2.50x) | ab_mode={ab_mode}"
    );

    if ab_mode == "all" || ab_mode == "swizzle" {
        println!();
        println!("=== UI SWIZZLE INTERLEAVED A/B (1 warmup + {MEASURE_RUNS} pairs, release) ===");
        println!("{:<28} {:>8} {:>8} | {:>8} {:>8} | {:>8} | {:>7} | {:<5} | Verdict",
            "Case", "A_P50", "A_P95", "B_P50", "B_P95", "Gain%", "NoiseAA", "Match");
        println!("{}", "-".repeat(112));
        for (lbl, w, h) in [("swizzle_rect_1220x760", 1220, 760), ("swizzle_rect_1830x1140", 1830, 1140)] {
            let len = (w as usize) * (h as usize) * 4;
            let rgba: Vec<u8> = (0..len).map(|i| (i.wrapping_mul(31) & 0xFF) as u8).collect();
            let rect = RectI::new(0, 0, w, h);
            let mut s_a = DibSurface::new(w, h);
            let mut s_b = DibSurface::new(w, h);
            baseline_swizzle_rect(&mut s_a, &rgba, rect);
            let _ = s_b.present_rgba_rect(&rgba, rect);
            let matched = s_a.as_mut_slice() == s_b.as_mut_slice();
            measure_ab(lbl, |is_b| {
                if is_b { let _ = s_b.present_rgba_rect(&rgba, rect); } else { baseline_swizzle_rect(&mut s_a, &rgba, rect); }
            }, matched);
        }
    }

    if ab_mode == "all" || ab_mode == "cadence" {
        bench_companion_cadence_and_formation();
    }

    snapshot_process_telemetry("UI_AFTER");
    mcp.stop();
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
