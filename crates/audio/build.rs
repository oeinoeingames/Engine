use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../runtime/audio");
    let source = dir.join(if env::var_os("CARGO_FEATURE_SPATIAL").is_some() {
        "mixer.zig"
    } else {
        "lean.zig"
    });
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let zig = env::var_os("ZIG").unwrap_or_else(|| "zig".into());
    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    let windows = target.contains("-windows-");
    let msvc = target.ends_with("-msvc");
    let archive = if msvc {
        "engine_audio.lib"
    } else {
        "libengine_audio.a"
    };

    println!("cargo:rerun-if-changed={}", dir.display());
    println!("cargo:rerun-if-env-changed=ZIG");

    let mut build = Command::new(zig);
    build
        .arg("build-lib")
        .arg(&source)
        .args(["-O", "ReleaseFast"])
        .arg(format!("-femit-bin={}", output.join(archive).display()));
    let web = target == "wasm32-unknown-unknown";
    if !windows && !web {
        build.arg("-fPIC");
    }
    // Keep machine-specific Zig cache and source paths out of release artifacts.
    if env::var("PROFILE").as_deref() == Ok("release") {
        build.arg("-fstrip");
    }
    match target.as_str() {
        "aarch64-linux-android" => {
            build.args(["-target", "aarch64-linux-android"]);
        }
        "aarch64-unknown-none" => {
            build.args([
                "-target",
                "aarch64-freestanding",
                "-mcpu",
                "cortex_a57",
                "-fno-compiler-rt",
            ]);
        }
        _ if web => {
            build.args([
                "-target",
                "wasm32-freestanding",
                "-mcpu=generic+bulk_memory+simd128",
                "-fno-compiler-rt",
            ]);
        }
        "aarch64-apple-darwin" => {
            build.args(["-target", "aarch64-macos"]);
        }
        "x86_64-apple-darwin" => {
            build.args(["-target", "x86_64-macos"]);
        }
        _ if windows => {
            let (arch, _) = target.split_once('-').unwrap();
            let abi = if msvc { "msvc" } else { "gnu" };
            build.args(["-target", &format!("{arch}-windows-{abi}")]);
        }
        _ if target == host => {}
        _ => panic!("no Zig audio target configured for {target}"),
    }
    let status = build
        .status()
        .expect("failed to start Zig (install Zig 0.17.1 or set ZIG)");
    assert!(status.success(), "Zig audio build failed for {target}");
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static=engine_audio");
}
