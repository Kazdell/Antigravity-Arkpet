use super::*;

#[test]
fn test_fullscreen_ignores_null_self_safely() {
    // Should never panic when called even if foreground is null/shell
    let _ = is_fullscreen_app_active(std::ptr::null_mut());
}

#[test]
fn test_parse_hotkey_spec() {
    assert_eq!(parse_hotkey_spec("Alt+Space"), (MOD_ALT | MOD_NOREPEAT, 0x20));
    assert_eq!(
        parse_hotkey_spec("Ctrl+Shift+G"),
        (MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, b'G' as u32)
    );
    assert_eq!(
        parse_hotkey_spec("Ctrl+Alt+Space"),
        (MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x20)
    );
    assert_eq!(parse_hotkey_spec("Win+F12"), (MOD_WIN | MOD_NOREPEAT, 0x7B));
    assert_eq!(parse_hotkey_spec("off"), (0, 0));
    assert_eq!(parse_hotkey_spec(""), (0, 0));
}

#[test]
fn test_discover_skills_includes_builtins_and_caps_at_30() {
    let skills = discover_skills("");
    assert!(!skills.is_empty());
    assert!(skills.len() <= 30);
    assert!(skills.iter().any(|(n, _)| n == "compact"));
    assert!(skills.iter().any(|(n, _)| n == "plan"));
}

#[test]
fn test_parse_startup_exe_path_and_paths_match() {
    assert_eq!(
        parse_startup_exe_path(r#""D:\DesktopPet\rust-pet\target\user\release\rust-pet.exe""#),
        Some(PathBuf::from(r"D:\DesktopPet\rust-pet\target\user\release\rust-pet.exe"))
    );
    assert_eq!(
        parse_startup_exe_path(r#""D:\My App\rust-pet.exe" --minimized"#),
        Some(PathBuf::from(r"D:\My App\rust-pet.exe"))
    );
    assert_eq!(
        parse_startup_exe_path(r"D:\My App\rust-pet.exe --minimized"),
        Some(PathBuf::from(r"D:\My App\rust-pet.exe"))
    );
    assert_eq!(parse_startup_exe_path("   "), None);
    assert!(paths_match(
        Path::new(r"D:\DesktopPet\rust-pet\target\user\release\rust-pet.exe"),
        Path::new(r"d:/desktoppet/rust-pet/target/user/release/rust-pet.exe")
    ));
    assert!(!paths_match(
        Path::new(r"D:\DesktopPet\rust-pet\target\release\rust-pet.exe"),
        Path::new(r"D:\DesktopPet\rust-pet\target\user\release\rust-pet.exe")
    ));
}

#[test]
fn test_single_instance_guard_acquire_and_drop() {
    let name = format!("Local\\RustPetTestSingleInstance_{}", std::process::id());
    let g1 = SingleInstanceGuard::acquire(&name).expect("first acquire should succeed");
    assert!(matches!(SingleInstanceGuard::acquire(&name), Err(true)));
    drop(g1);
    let g2 = SingleInstanceGuard::acquire(&name).expect("re-acquire after drop should succeed");
    drop(g2);
}

#[test]
fn test_attach_child_kill_on_close_creates_job_guard() {
    let mut child = Command::new("cmd")
        .args(["/C", "ping -n 5 127.0.0.1 >nul"])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dummy child");
    let guard = attach_child_kill_on_close(&child);
    assert!(guard.is_some());
    let _ = child.kill();
    let _ = child.wait();
}

use super::memory::{
    build_ram_snapshot, classify_flush_wait, generate_flush_token_hex, parse_flush_ram_args,
    validate_flush_out_path, write_flush_report_exclusive, FlushMode, FlushReport,
    WorkingSetTrimGate,
};
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};

#[test]
fn test_parse_flush_ram_args_valid_and_rejections() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert!(parse_flush_ram_args(&s(&["rust-pet.exe"])).is_none());
    let ok = parse_flush_ram_args(&s(&[
        "rust-pet.exe",
        "--flush-ram",
        "standby",
        "--out",
        r"C:\Temp\rust-pet-flush-1.json",
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(ok.0, FlushMode::Standby);
    assert!(parse_flush_ram_args(&s(&[
        "rust-pet.exe",
        "--flush-ram",
        "invalid",
        "--out",
        r"C:\Temp\rust-pet-flush-1.json",
    ]))
    .unwrap()
    .is_err());
    assert!(parse_flush_ram_args(&s(&[
        "rust-pet.exe",
        "--flush-ram",
        "p0",
        "--out",
        r"C:\Temp\rust-pet-flush-1.json",
        "--extra",
    ]))
    .unwrap()
    .is_err());
    assert!(parse_flush_ram_args(&s(&["rust-pet.exe", "--flush-ram", "deep"]))
        .unwrap()
        .is_err());
}

#[test]
fn test_validate_flush_out_path_guards_and_create_new() {
    let tmp = std::env::temp_dir();
    let good = tmp.join(format!("rust-pet-flush-test-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&good);
    assert!(validate_flush_out_path(&good, &tmp).is_ok());

    // Path traversal rejected
    let trav = tmp.join("sub").join("..").join("rust-pet-flush-1.json");
    assert!(validate_flush_out_path(&trav, &tmp).is_err());

    // Wrong prefix / wrong directory rejected
    assert!(validate_flush_out_path(&tmp.join("other.json"), &tmp).is_err());
    assert!(validate_flush_out_path(Path::new(r"C:\Windows\rust-pet-flush-1.json"), &tmp).is_err());

    // Exclusive create_new refuses overwrite of existing file
    let rep = FlushReport {
        ok: true,
        mode: "p0".into(),
        cancelled: false,
        before_avail_mb: 4000,
        after_avail_mb: 6000,
        before_standby_mb: Some(8000),
        after_standby_mb: Some(2000),
        error: None,
    };
    assert!(write_flush_report_exclusive(&good, &rep).is_ok());
    assert!(write_flush_report_exclusive(&good, &rep).is_err());
    let _ = std::fs::remove_file(&good);
}

#[test]
fn test_build_ram_snapshot_math_exact_and_fallback() {
    let gb = 1024 * 1024 * 1024u64;
    let exact = build_ram_snapshot(
        24 * gb,
        12 * gb,
        50,
        4096,
        262_144,  // 1024 MB
        131_072,  // 512 MB
        65_536,   // 256 MB
        2_097_152, // 8192 MB
        6_291_456, // 24576 MB
        Some((2_097_152, 262_144, 524_288, 65_536)),
    );
    assert_eq!(exact.total_mb, 24576);
    assert_eq!(exact.avail_mb, 12288);
    assert_eq!(exact.in_use_mb, 12288);
    assert_eq!(exact.load_pct, 50);
    assert!(exact.standby_exact);
    assert_eq!(exact.standby_mb, Some(8192));
    assert_eq!(exact.standby_p0_mb, Some(1024));
    assert_eq!(exact.free_mb, Some(2048));
    assert_eq!(exact.modified_mb, Some(256));
    assert_eq!(exact.system_cache_mb, 1024);
    assert_eq!(exact.kernel_paged_mb, 512);
    assert_eq!(exact.kernel_nonpaged_mb, 256);

    let fb = build_ram_snapshot(16 * gb, 4 * gb, 0, 4096, 0, 0, 0, 0, 0, None);
    assert_eq!(fb.load_pct, 75);
    assert!(!fb.standby_exact);
    assert_eq!(fb.standby_mb, None);
}

#[test]
fn test_working_set_trim_gate_debounce_and_idle() {
    let mut g = WorkingSetTrimGate::new(0);
    // Active Studio suppresses trim and resets activity
    assert!(!g.should_trim(10, true, false));
    // Studio closes at t=10 -> due at t=13
    g.on_studio_closed(10);
    assert!(!g.should_trim(11, false, false));
    assert!(!g.should_trim(12, false, false));
    assert!(g.should_trim(13, false, false));
    // Does not re-fire immediately after close trim
    assert!(!g.should_trim(14, false, false));
    // Re-opening Studio cancels pending close trim
    g.on_studio_closed(20);
    assert!(!g.should_trim(21, true, false));
    assert!(!g.should_trim(25, false, false));
    // Idle 60s triggers once, then respects 300s cooldown
    let mut g2 = WorkingSetTrimGate::new(100);
    assert!(!g2.should_trim(159, false, false));
    assert!(g2.should_trim(160, false, false));
    assert!(!g2.should_trim(220, false, false));
    assert!(g2.should_trim(460, false, false));
}

#[test]
fn test_b2_flush_token_and_wait_classification() {
    let t1 = generate_flush_token_hex().unwrap();
    let t2 = generate_flush_token_hex().unwrap();
    assert_eq!(t1.len(), 32);
    assert!(t1.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(t1, t2);

    assert!(classify_flush_wait(WAIT_OBJECT_0, 0).is_ok());
    assert!(classify_flush_wait(WAIT_TIMEOUT, 0)
        .unwrap_err()
        .contains("timed out"));
    assert!(classify_flush_wait(0xFFFF_FFFF, 6)
        .unwrap_err()
        .contains("WaitForSingleObject failed"));
    let mut g = WorkingSetTrimGate::new(0);
    g.on_studio_closed(10);
    g.on_studio_closed(20);
    assert!(g.should_trim(13, false, false));
}
