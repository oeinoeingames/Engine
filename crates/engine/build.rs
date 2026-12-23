use std::{env, path::PathBuf, process::Command};

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap();
    let zig = env::var_os("ZIG").unwrap_or_else(|| "zig".into());
    let mut compiler = Command::new(zig);
    let source = root.join("runtime/core.zig");
    compiler.args([
        "build-lib",
        "-O",
        "ReleaseFast",
        "-fPIC",
        "-fno-compiler-rt",
        "-ffunction-sections",
        "-j2",
    ]);
    // Keep machine-specific Zig cache and source paths out of release artifacts.
    if env::var("PROFILE").as_deref() == Ok("release") {
        compiler.arg("-fstrip");
    }
    if target == "aarch64-unknown-none" {
        compiler.args(["-target", "aarch64-freestanding", "-mcpu=cortex_a57"]);
    } else if target != env::var("HOST").unwrap() {
        panic!("Unsupported cross target {target}");
    }
    let archive = out.join("libengine_core.a");
    let status = compiler
        .arg(&source)
        .arg(format!("-femit-bin={}", archive.display()))
        .status()
        .expect("Zig 0.17 required, set ZIG=/path/to/zig");
    assert!(status.success(), "Zig engine build failed");
    println!("cargo:rerun-if-env-changed=ZIG");
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=engine_core");
    if target.ends_with("apple-darwin") && env::var_os("CARGO_FEATURE_HOST").is_some() {
        let dir = root.join("platform/macos");
        println!("cargo:rerun-if-changed={}", dir.display());
        println!(
            "cargo:rerun-if-changed={}",
            root.join("include/engine_host.h").display()
        );
        let mut build = cc::Build::new();
        if env::var_os("CARGO_FEATURE_3D").is_none() {
            build.define("ENGINE_2D_ONLY", None);
        }
        build
            .file(dir.join("engine_host.m"))
            .file(dir.join("renderer.m"))
            .file(dir.join("audio.m"))
            .include(root.join("include"))
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .flag("-std=gnu11")
            .compile("engine_host");
        for framework in [
            "AppKit",
            "QuartzCore",
            "Metal",
            "CoreAudio",
            "AudioToolbox",
            "CoreGraphics",
            "ImageIO",
            "CoreVideo",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
