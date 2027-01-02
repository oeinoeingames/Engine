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
        "-fno-compiler-rt",
        "-ffunction-sections",
        "-j2",
    ]);
    let windows = target.contains("-windows-");
    let msvc = target.ends_with("-msvc");
    let web = target == "wasm32-unknown-unknown";
    if !windows && !web {
        compiler.arg("-fPIC");
    }
    // Keep machine-specific Zig cache and source paths out of release artifacts.
    if env::var("PROFILE").as_deref() == Ok("release") {
        compiler.arg("-fstrip");
    }
    if target == "aarch64-unknown-none" {
        compiler.args(["-target", "aarch64-freestanding", "-mcpu=cortex_a57"]);
    } else if web {
        compiler.args([
            "-target",
            "wasm32-freestanding",
            "-mcpu=generic+bulk_memory+simd128",
        ]);
    } else if target == "aarch64-linux-android" {
        compiler.args(["-target", "aarch64-linux-android"]);
    } else if windows {
        let (arch, _) = target.split_once('-').unwrap();
        let abi = if msvc { "msvc" } else { "gnu" };
        compiler.args(["-target", &format!("{arch}-windows-{abi}")]);
    } else if target != env::var("HOST").unwrap() {
        panic!("Unsupported cross target {target}");
    }
    let archive = out.join(if msvc {
        "engine_core.lib"
    } else {
        "libengine_core.a"
    });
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
    if env::var_os("CARGO_FEATURE_HOST").is_none() {
        return;
    }
    if windows {
        let dir = root.join("platform/windows");
        let sources = [dir.join("engine_host.c"), dir.join("audio.c")];
        let headers = [
            dir.join("audio.h"),
            dir.join("renderer.h"),
            root.join("include/engine_host.h"),
        ];
        for path in sources.iter().chain(&headers) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
        println!(
            "cargo:rerun-if-changed={}",
            root.join("platform/video").display()
        );
        cc::Build::new()
            .files(sources)
            .file(root.join("platform/video/video.c"))
            .file(root.join("platform/video/source_mf.c"))
            .define("ENGINE_VIDEO", None)
            .include(root.join("include"))
            .define("_WIN32_WINNT", "0x0a00")
            .flag_if_supported("/std:c11")
            .flag_if_supported("-std=c11")
            .compile("engine_host");
        for lib in [
            "user32",
            "ole32",
            "avrt",
            "psapi",
            "xinput9_1_0",
            // Video decoding: Media Foundation on a Direct3D 11 device.
            "mfplat",
            "mfreadwrite",
            "mfuuid",
            "d3d11",
            "uuid",
        ] {
            println!("cargo:rustc-link-lib={lib}");
        }
    } else if target.ends_with("apple-darwin") {
        let dir = root.join("platform/macos");
        println!("cargo:rerun-if-changed={}", dir.display());
        println!(
            "cargo:rerun-if-changed={}",
            root.join("include/engine_host.h").display()
        );
        println!(
            "cargo:rerun-if-changed={}",
            root.join("platform/video").display()
        );
        let mut build = cc::Build::new();
        if env::var_os("CARGO_FEATURE_3D").is_none() {
            build.define("ENGINE_2D_ONLY", None);
        }
        build
            .file(dir.join("engine_host.m"))
            .file(dir.join("renderer.m"))
            .file(dir.join("quads.m"))
            .file(dir.join("audio.m"))
            .file(root.join("platform/video/video.c"))
            .file(root.join("platform/video/source_avf.m"))
            .define("ENGINE_VIDEO", None)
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
            "AVFoundation",
            "CoreMedia",
            "Foundation",
            "GameController",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
