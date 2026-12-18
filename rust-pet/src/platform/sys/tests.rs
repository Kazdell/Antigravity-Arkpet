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
