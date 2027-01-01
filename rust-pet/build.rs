use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let Ok(manifest_env) = std::env::var("CARGO_MANIFEST_DIR") else {
        eprintln!("Missing CARGO_MANIFEST_DIR");
        std::process::exit(1);
    };
    let manifest_dir = PathBuf::from(manifest_env);
    let native_dir = manifest_dir.join("native");
    let tp_dir = native_dir.join("third_party");
    let sp_inc = tp_dir
        .join("spine-runtimes")
        .join("spine-c")
        .join("spine-c")
        .join("include");
    let sp_src = tp_dir
        .join("spine-runtimes")
        .join("spine-c")
        .join("spine-c")
        .join("src")
        .join("spine");

    println!("cargo:rerun-if-changed={}", native_dir.join("spine38_native.c").display());

    let mut build = cc::Build::new();
    build
        .include(&sp_inc)
        .include(&tp_dir)
        .opt_level(3)
        .warnings(false);

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        build.flag("-std=c11").flag("-ffast-math");
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
            build.flag("-march=x86-64-v2");
        }
    }

    let Ok(entries) = fs::read_dir(&sp_src) else {
        eprintln!("Missing spine-c src directory: {}", sp_src.display());
        std::process::exit(1);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("c") {
            build.file(path);
        }
    }
    build.file(native_dir.join("spine38_native.c"));
    build.compile("spine38_native");

    build_uia_bridge(&native_dir);
    embed_windows_icon(&manifest_dir);
}

fn build_uia_bridge(native_dir: &Path) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let uia_c = native_dir.join("uia_bridge.c");
    println!("cargo:rerun-if-changed={}", uia_c.display());
    if !uia_c.is_file() {
        return;
    }
    let mut b = cc::Build::new();
    b.file(&uia_c).opt_level(2).warnings(false);
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        b.flag("-std=c11");
    }
    b.compile("uia_bridge");
    println!("cargo:rustc-link-lib=ole32");
    println!("cargo:rustc-link-lib=oleaut32");
}

fn embed_windows_icon(manifest_dir: &Path) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let assets_dir = manifest_dir.join("assets");
    let rc_path = assets_dir.join("app.rc");
    let ico_path = assets_dir.join("app.ico");
    println!("cargo:rerun-if-changed={}", rc_path.display());
    println!("cargo:rerun-if-changed={}", ico_path.display());
    if !rc_path.is_file() || !ico_path.is_file() {
        return;
    }
    let Ok(out_env) = std::env::var("OUT_DIR") else {
        return;
    };
    let out_dir = PathBuf::from(out_env);
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        let res_path = out_dir.join("app.res");
        let ok = std::process::Command::new("rc")
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            println!("cargo:rustc-link-arg-bin=rust-pet={}", res_path.display());
        }
        return;
    }
    let obj_path = out_dir.join("app_res.o");
    let windres_ok = std::process::Command::new("windres")
        .arg("-I")
        .arg(&assets_dir)
        .args(["-i"])
        .arg(&rc_path)
        .args(["-O", "coff", "-o"])
        .arg(&obj_path)
        .status()
        .is_ok_and(|s| s.success());
    if windres_ok {
        println!("cargo:rustc-link-arg-bin=rust-pet={}", obj_path.display());
        return;
    }
    let res_path = out_dir.join("app.res");
    let llvm_rc_ok = std::process::Command::new("llvm-rc")
        .arg("/I")
        .arg(&assets_dir)
        .arg("/FO")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .is_ok_and(|s| s.success());
    if llvm_rc_ok {
        println!("cargo:rustc-link-arg-bin=rust-pet={}", res_path.display());
    }
}