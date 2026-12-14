use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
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

    if !cfg!(target_env = "msvc") {
        build.flag("-std=c11").flag("-ffast-math");
    }

    for entry in fs::read_dir(&sp_src).expect("Missing spine-c src directory") {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("c") {
            build.file(path);
        }
    }
    build.file(native_dir.join("spine38_native.c"));
    build.compile("spine38_native");
}
