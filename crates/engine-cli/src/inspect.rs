use crate::package::{WINDOWS_NATIVE, WINDOWS_TARGET};
use crate::{Schema, Target};
use anyhow::Result;
use serde_json::{json, Value};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

pub fn schema(kind: Schema) -> Result<Value> {
    let text = match kind {
        Schema::Profile => include_str!("../../../schemas/profile.schema.json"),
        Schema::SdkReplay => include_str!("../../../schemas/sdk-replay.schema.json"),
        Schema::Project => include_str!("../../../schemas/project.schema.json"),
        Schema::Chart => include_str!("../../../schemas/chart.schema.json"),
        Schema::Replay => include_str!("../../../schemas/replay.schema.json"),
    };
    let schema: Value = serde_json::from_str(text)?;
    Ok(json!({"passed":true,"schema":schema}))
}

fn output(executable: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new(executable)
        .args(args)
        .env("RUSTUP_AUTO_INSTALL", "0")
        .output()
        .ok()?;
    if !o.status.success() {
        return None;
    }
    String::from_utf8(o.stdout)
        .ok()?
        .lines()
        .next()
        .map(|s| s.trim().to_string())
}

fn windows_linker_ready() -> Result<bool> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("probe.rs");
    std::fs::write(&source, "fn main() {}\n")?;
    Ok(Command::new("rustc")
        .env("RUSTUP_AUTO_INSTALL", "0")
        .args(["--target", WINDOWS_TARGET, "-Ctarget-feature=+crt-static"])
        .arg(&source)
        .arg("-o")
        .arg(dir.path().join("probe.exe"))
        .output()
        .is_ok_and(|o| o.status.success()))
}

pub fn doctor(target: Target) -> Result<Value> {
    let root = crate::sdk_root()?;
    let rust = output(Path::new("rustc"), &["-V"]);
    let cargo = output(Path::new("cargo"), &["-V"]);
    let zig = output(
        &PathBuf::from(env::var_os("ZIG").unwrap_or_else(|| "zig".into())),
        &["version"],
    );
    let mut missing = Vec::new();
    if rust.is_none() {
        missing.push("rustc");
    }
    if cargo.is_none() {
        missing.push("cargo");
    }
    if !zig.as_deref().is_some_and(|z| z.starts_with("0.17.")) {
        missing.push("Zig 0.17.x");
    }
    let detail = match target {
        Target::Macos => {
            let sdk = output(
                Path::new("xcrun"),
                &["--sdk", "macosx", "--show-sdk-version"],
            );
            if !cfg!(target_os = "macos") || sdk.is_none() {
                missing.push("macOS and Xcode command line tools");
            }
            json!({"target":"macos","sdk":sdk,"runtime_host":cfg!(all(target_os="macos",feature="host"))})
        }
        Target::Windows => {
            if !WINDOWS_NATIVE {
                missing.push("x64 Windows with the MSVC Rust toolchain");
            }
            let linker = WINDOWS_NATIVE && rust.is_some() && windows_linker_ready()?;
            if WINDOWS_NATIVE && !linker {
                missing.push("MSVC C++ Build Tools and Windows SDK");
            }
            let tar = WINDOWS_NATIVE
                .then(|| output(Path::new("tar.exe"), &["--version"]))
                .flatten();
            if WINDOWS_NATIVE && tar.is_none() {
                missing.push("Windows tar.exe");
            }
            json!({"target":"windows","build_target":WINDOWS_TARGET,"native":WINDOWS_NATIVE,
                "linker_ready":linker,"tar":tar,"runtime_host":cfg!(all(windows,feature="host"))})
        }
        Target::Switch => {
            let nightly = output(Path::new("rustc"), &["+nightly", "-V"]);
            let sysroot = output(Path::new("rustc"), &["+nightly", "--print", "sysroot"]);
            let local = root.join(".local");
            let local_src = std::fs::read_to_string(local.join("nightly-rustc"))
                .ok()
                .is_some_and(|p| {
                    let path = Path::new(p.trim());
                    path.is_file()
                        && path.parent().is_some_and(|dir| {
                            dir.join("../lib/rustlib/src/rust/library/core/src/lib.rs")
                                .is_file()
                        })
                        && nightly.is_some()
                        && output(path, &["-V"]) == nightly
                });
            let src = local_src
                || sysroot.is_some_and(|s| {
                    Path::new(&s)
                        .join("lib/rustlib/src/rust/library/core/src/lib.rs")
                        .is_file()
                });
            if nightly.is_none() {
                missing.push("Rust nightly");
            }
            let native = env::var_os("DEVKITPRO").map(PathBuf::from);
            let devkit = native
                .clone()
                .unwrap_or_else(|| local.join("devkitpro/guest/opt/devkitpro"));
            let ready = [
                "libnx/switch_rules",
                "libnx/lib/libnx.a",
                "libnx/lib/libdeko3d.a",
                "tools/bin/uam",
                "tools/bin/elf2nro",
                "devkitA64/bin/aarch64-none-elf-gcc",
            ]
            .iter()
            .all(|p| devkit.join(p).is_file());
            let bootstrap =
                native.is_none() && cfg!(all(target_os = "macos", target_arch = "aarch64"));
            if !ready && !bootstrap {
                missing.push("devkitPro switch-dev and DEVKITPRO");
            }
            if (native.is_none() || !src)
                && output(
                    Path::new("python3"),
                    &[
                        "-c",
                        "import sys; assert sys.version_info >= (3,12); print(sys.version)",
                    ],
                )
                .is_none()
            {
                missing.push("Python 3.12+ for the local toolchain");
            }
            json!({"target":"switch","nightly":nightly,"rust_src":src,"download_rust_src":!src && nightly.is_some(),"devkitpro_root":devkit,"devkitpro_ready":ready,
                "method":if native.is_some(){"native"}else{"local-vm"},"download_on_first_build":!ready && bootstrap,
                "device_tested":false})
        }
        Target::Web | Target::WebLib => {
            let library = output(
                Path::new("rustc"),
                &["--print", "target-libdir", "--target", crate::web::TRIPLE],
            );
            let ready = library.is_some_and(|dir| Path::new(&dir).is_dir());
            if !ready {
                missing.push("rustup target add wasm32-unknown-unknown");
            }
            json!({"target":"web","build_target":crate::web::TRIPLE,"rust_target_ready":ready})
        }
        Target::Pak => json!({"target":"pak"}),
    };
    Ok(
        json!({"passed":missing.is_empty(),"missing":missing,"root":root,"rust":rust,"cargo":cargo,"zig":zig,"platform":detail,"abi":engine::host::ABI,"build":env!("CARGO_PKG_VERSION")}),
    )
}
