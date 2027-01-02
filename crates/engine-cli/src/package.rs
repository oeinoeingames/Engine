use crate::Target;
use anyhow::{ensure, Context, Result};
use game::Render;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn execute(cmd: &mut Command) -> Result<()> {
    let result = cmd.output().with_context(|| format!("starting {cmd:?}"))?;
    ensure!(
        result.status.success(),
        "{cmd:?} failed: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

/// Cargo separates encoded flags with ASCII unit separators. This also works
/// for SDK and project directories containing spaces, unlike plain RUSTFLAGS.
pub(crate) fn bundle_compiler(root: &Path, dir: &Path, target: Target) -> Result<Command> {
    use std::env;
    let mut flags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_else(|_| {
        env::var("RUSTFLAGS")
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("\x1f")
    });
    let mut remap = |path: &Path, alias: &str| {
        if !flags.is_empty() {
            flags.push('\x1f');
        }
        flags.push_str(&format!("--remap-path-prefix={}={alias}", path.display()));
    };
    // rustc checks mappings in reverse order, so keep the specific paths last.
    if let Some(home) = env::home_dir() {
        remap(&home, "/build/home");
    }
    if let Some(cargo) = env::var_os("CARGO_HOME") {
        remap(Path::new(&cargo), "/build/cargo");
    }
    remap(root, "/build/sdk");
    let game = dir.canonicalize()?;
    if game != root {
        remap(&game, "/build/game");
    }
    let platform: &[&str] = match target {
        Target::Windows => &["-Ctarget-feature=+crt-static"],
        // The page calls game callbacks through the exported function table.
        Target::Web | Target::WebLib => &[
            "-Ctarget-feature=+simd128",
            "-Clink-arg=--export-table",
            "-Clink-arg=-zstack-size=8388608",
            "-Cstrip=symbols",
        ],
        _ => &[],
    };
    for flag in platform {
        if !flags.is_empty() {
            flags.push('\x1f');
        }
        flags.push_str(flag);
    }
    let mut cmd = Command::new("cargo");
    cmd.current_dir(game)
        .env("RELAY_APP_BUNDLE", "1")
        .env("CARGO_ENCODED_RUSTFLAGS", flags);
    Ok(cmd)
}

fn has_webp(pak: &[u8]) -> Result<bool> {
    let pack =
        engine::assets::Pack::open(pak).map_err(|e| anyhow::anyhow!("invalid package: {e:?}"))?;
    Ok(pack
        .directory()
        .entries()
        .iter()
        .any(|e| e.kind == engine::assets::Kind::TextureWebp))
}

/// Features of the desktop player that ships with this package.
fn player_features(pak: &[u8], flat: bool) -> Result<String> {
    let mut features = vec!["host"];
    if !flat {
        features.extend(["3d", "spatial"]);
    }
    if has_webp(pak)? {
        features.push("webp");
    }
    Ok(features.join(","))
}

fn mac(root: &Path, out: &Path, pak: &[u8], title: &str, flat: bool) -> Result<PathBuf> {
    ensure!(
        cfg!(target_os = "macos"),
        "building a Mac bundle requires macOS"
    );
    let mut cargo = bundle_compiler(root, root, Target::Macos)?;
    cargo.args(["build", "--release", "--locked", "-p", "engine-cli"]);
    cargo.args([
        "--no-default-features",
        "--features",
        &player_features(pak, flat)?,
    ]);
    // Never replace the developer's running CLI with the packaged player.
    let target = root.join("target/bundles");
    execute(cargo.arg("--target-dir").arg(&target))?;
    bundle(out, &target.join("release/engine"), Some(pak), title, false)
}

/// Resources are sealed by the signature, so sign the bundle again.
fn add_video(app: &Path, video: &Path) -> Result<()> {
    fs::copy(video, app.join("Contents/Resources/video.mp4"))?;
    execute(
        Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(app),
    )
}

pub(crate) const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";
pub(crate) const WINDOWS_NATIVE: bool =
    cfg!(all(windows, target_arch = "x86_64", target_env = "msvc"));

fn windows_compiler(root: &Path, dir: &Path, build: &Path) -> Result<Command> {
    ensure!(
        WINDOWS_NATIVE,
        "building a Windows ZIP requires the x64 Windows MSVC SDK"
    );
    let mut cargo = bundle_compiler(root, dir, Target::Windows)?;
    cargo
        .current_dir(windows_compiler_path(dir))
        .args([
            "build",
            "--release",
            "--target",
            WINDOWS_TARGET,
            "--target-dir",
        ])
        .arg(windows_compiler_path(build));
    Ok(cargo)
}

fn windows_compiler_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::{
            ffi::OsString,
            path::{Component, Prefix},
        };

        // MSVC LINK does not accept verbatim paths in all arguments, including
        // the temporary proc-macro files under Cargo's target directory.
        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next() {
            let mut ordinary = match prefix.kind() {
                Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
                Prefix::VerbatimUNC(server, share) => {
                    let mut unc = OsString::from(r"\\");
                    unc.push(server);
                    unc.push(r"\");
                    unc.push(share);
                    PathBuf::from(unc)
                }
                _ => return path.to_path_buf(),
            };
            ordinary.extend(components);
            return ordinary;
        }
    }
    path.to_path_buf()
}

#[cfg(all(test, windows))]
#[test]
fn windows_compiler_paths_drop_verbatim_prefixes() {
    for (input, expected) in [
        (r"\\?\C:\Relay SDK\target", r"C:\Relay SDK\target"),
        (
            r"\\?\UNC\host\share\Relay SDK\target",
            r"\\host\share\Relay SDK\target",
        ),
        (r"C:\Relay SDK\target", r"C:\Relay SDK\target"),
    ] {
        assert_eq!(windows_compiler_path(Path::new(input)), Path::new(expected));
    }
}

fn windows_bundle(
    out: &Path,
    binary: &Path,
    pak: Option<&[u8]>,
    video: Option<&Path>,
    name: &str,
) -> Result<PathBuf> {
    // Stage inside the destination so only a completed archive replaces the old one.
    let stage = tempfile::tempdir_in(out)?;
    fs::copy(binary, stage.path().join("engine.exe"))?;
    fs::write(
        stage.path().join("NanumGothic-OFL.txt"),
        include_bytes!("../../engine/fonts/OFL.txt"),
    )?;
    let mut tar = Command::new("tar.exe");
    tar.current_dir(stage.path())
        .args(["-caf", "game.zip", "engine.exe", "NanumGothic-OFL.txt"]);
    if let Some(pak) = pak {
        fs::write(stage.path().join("game.pak"), pak)?;
        tar.arg("game.pak");
    }
    if let Some(video) = video {
        fs::copy(video, stage.path().join("video.mp4"))?;
        tar.arg("video.mp4");
    }
    execute(&mut tar)?;
    let artifact = out.join(format!("game-{name}-windows-x64.zip"));
    fs::rename(stage.path().join("game.zip"), &artifact)?;
    Ok(artifact)
}

fn desktop_title(title: &str) -> String {
    title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn bundle(
    out: &Path,
    binary: &Path,
    pak: Option<&[u8]>,
    title: &str,
    network: bool,
) -> Result<PathBuf> {
    let name = desktop_title(title);
    let lan = if network {
        "<key>NSLocalNetworkUsageDescription</key><string>Find nearby game rooms and play with other devices on your local network.</string>"
    } else {
        ""
    };
    let app = out.join(format!("{name}.app"));
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::create_dir_all(contents.join("Resources"))?;
    fs::copy(binary, contents.join("MacOS/engine"))?;
    fs::write(
        contents.join("Resources/NanumGothic-OFL.txt"),
        include_bytes!("../../engine/fonts/OFL.txt"),
    )?;
    crate::icon::mac(&contents.join("Resources/Game.icns"), title, pak.is_some())?;
    if let Some(pak) = pak {
        fs::write(contents.join("Resources/game.pak"), pak)?;
    }
    fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>engine</string>
<key>CFBundleIdentifier</key><string>local.relay.game.{:016x}</string>
<key>CFBundleName</key><string>{name}</string>
<key>CFBundleIconFile</key><string>Game.icns</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>NSHighResolutionCapable</key><true/>
{lan}
</dict></plist>
"#,
            engine::assets::id(title)
        ),
    )?;
    execute(
        Command::new("codesign")
            .args(["--force", "--sign", "-", "--timestamp=none"])
            .arg(&app),
    )?;
    Ok(app)
}
fn switch(
    root: &Path,
    out: &Path,
    pak: &Path,
    flat: bool,
    check: bool,
    config: &game::Config,
    video: Option<&Path>,
) -> Result<PathBuf> {
    let webp = has_webp(&fs::read(pak)?)?;
    let mut cross = Command::new(root.join("scripts/arm64.sh"));
    cross
        .current_dir(root)
        .env("ENGINE_2D_ONLY", if flat { "1" } else { "0" })
        .env("ENGINE_WEBP", if webp { "1" } else { "0" });
    execute(&mut cross)?;
    let path = root.join("platform/switch");
    let mut cmd = switch_make(&path);
    let icon = crate::icon::jpeg(root, &config.title, true)?;
    let clean: String = config
        .title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mode = if config.render == Render::Stage {
        "3D"
    } else {
        "2D"
    };
    let suffix = if check { " Check" } else { "" };
    cmd.arg(format!("APP_ICON={}", icon.path().display()))
        .arg(format!("APP_TITLE={clean} {mode}{suffix}"));
    // Make target names cannot contain spaces. The local guest mounts only this checkout.
    let stage = if !pak.starts_with(root) || pak.as_os_str().as_encoded_bytes().contains(&b' ') {
        let file = tempfile::Builder::new()
            .suffix(".pak")
            .tempfile_in(root.join("target"))?;
        fs::copy(pak, file.path())?;
        Some(file)
    } else {
        None
    };
    let pak = stage.as_ref().map_or(pak, |f| f.path());
    // Same workspace and space rules as the package above.
    let movie = video
        .map(|source| -> Result<_> {
            let file = tempfile::Builder::new()
                .suffix(".mp4")
                .tempfile_in(root.join("target"))?;
            fs::copy(source, file.path())?;
            Ok(file)
        })
        .transpose()?;
    if let Some(movie) = &movie {
        cmd.arg(format!("VIDEO={}", movie.path().display()));
    }
    if check {
        cmd.arg("CHECK=1");
    }
    if flat {
        cmd.arg("FLAT=1");
    }
    if webp {
        cmd.arg("WEBP=1");
    }
    execute(
        cmd.current_dir(root)
            .arg("-j4")
            .arg(format!("PAK={}", pak.display())),
    )?;
    let filename = if check {
        "night-relay-check.nro"
    } else {
        "night-relay.nro"
    };
    let artifact = out.join(filename);
    fs::copy(path.join(filename), &artifact)?;
    Ok(artifact)
}
pub fn build(
    target: Target,
    out: &Path,
    bytes: &[u8],
    video: Option<&Path>,
    flat: bool,
    check: bool,
) -> Result<Value> {
    ensure!(
        !check || target == Target::Switch,
        "--hardware-check requires --target switch"
    );
    let root = crate::sdk_root()?;
    let mut project = crate::project::stream(bytes, &Default::default())?;
    let content = project.content().map_err(anyhow::Error::msg)?;
    ensure!(
        !flat || content.config.render == Render::Flat,
        "--only-2d requires --render 2d"
    );
    if flat {
        ensure!(
            content.config.audio != game::Audio::Spatial,
            "--only-2d excludes spatial DSP"
        );
        ensure!(
            !content.has_environment(),
            "--only-2d excludes 3D environment maps"
        );
        ensure!(
            !content.has_surface(),
            "--only-2d excludes 3D material textures"
        );
        ensure!(
            engine::assets::Pack::open(bytes)
                .unwrap()
                .get("model", 0)
                .is_none(),
            "--only-2d excludes feature meshes"
        );
    }
    fs::create_dir_all(out)?;
    let out = out.canonicalize()?;
    // A Mac pack and a Switch pack may select different texture levels
    // and memory caps. Keep Mac data inside the app even for shared --out.
    let (artifact, pak) = match target {
        Target::Macos => {
            let app = mac(&root, &out, bytes, &content.config.title, flat)?;
            if let Some(video) = video {
                add_video(&app, video)?;
            }
            let pak = app.join("Contents/Resources/game.pak");
            (app, Some(pak))
        }
        Target::Windows => {
            let build = root.join("target/bundles");
            let mut cargo = windows_compiler(&root, &root, &build)?;
            cargo.args(["--locked", "-p", "engine-cli"]);
            cargo.args([
                "--no-default-features",
                "--features",
                &player_features(bytes, flat)?,
            ]);
            execute(&mut cargo)?;
            let name = desktop_title(&content.config.title);
            let artifact = windows_bundle(
                &out,
                &build.join(WINDOWS_TARGET).join("release/engine.exe"),
                Some(bytes),
                video,
                &name,
            )?;
            (artifact, None)
        }
        Target::Web | Target::WebLib => {
            let build = root.join("target/bundles");
            let mut cargo = crate::web::compiler(&root, &root, "build", &build)?;
            cargo.args(["--locked", "-p", "web-player"]);
            let mut features = Vec::new();
            if !flat {
                features.extend(["3d", "spatial"]);
            }
            if has_webp(bytes)? {
                features.push("webp");
            }
            cargo.args(["--no-default-features", "--features", &features.join(",")]);
            execute(&mut cargo)?;
            let title = &content.config.title;
            let artifact = crate::web::package(
                target,
                &out,
                &crate::web::module(&build, "web-player"),
                Some(bytes),
                &desktop_title(title),
                title,
            )?;
            (artifact, None)
        }
        Target::Switch | Target::Pak => {
            let pak = out.join("game.pak");
            fs::write(&pak, bytes)?;
            let artifact = if target == Target::Switch {
                switch(&root, &out, &pak, flat, check, &content.config, video)?
            } else {
                pak.clone()
            };
            (artifact, Some(pak))
        }
    };
    let mut result =
        json!({"passed":true,"artifact":artifact,"pack_bytes":bytes.len(),"only_2d":flat});
    if let Some(pak) = pak {
        result["pak"] = json!(pak);
    } else {
        result["pak_entry"] = json!("game.pak");
    }
    Ok(result)
}

fn switch_make(path: &Path) -> Command {
    if std::env::var_os("DEVKITPRO").is_some() {
        let mut cmd = Command::new("make");
        cmd.arg("-C").arg(path);
        cmd
    } else {
        Command::new(path.join("build-local.py"))
    }
}

/// Build a game using the public SDK, independent of the rhythm project's importer.
/// The targets use the same package and have distinct Cargo build directories.
pub fn rust_game(dir: &Path, target: Target, out: &Path) -> Result<Value> {
    let root = crate::sdk_root()?;
    let manifest = dir.join("Cargo.toml").canonicalize()?;
    let table: toml::Value = toml::from_str(&fs::read_to_string(&manifest)?)?;
    let package = table
        .get("package")
        .context("expected a Cargo package with a game binary and staticlib")?;
    let name = package
        .get("name")
        .and_then(|v| v.as_str())
        .context("missing Cargo package name")?;
    ensure!(
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
        "expected an ASCII Cargo package name"
    );
    let title = package
        .get("metadata")
        .and_then(|v| v.get("relay"))
        .and_then(|v| v.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or(name);
    ensure!(!title.trim().is_empty() && title.len() <= 120 && title.chars().all(|c|c.is_alphanumeric() || matches!(c,' '|'_'|'-')), "set package.metadata.relay.title to a short game title with letters, numbers, spaces, hyphens or underscores");
    let build = root.join("target").join("games").join(name);
    fs::create_dir_all(out)?;
    let out = out.canonicalize()?;
    let artifact = match target {
        Target::Pak => anyhow::bail!("standalone Rust games package their own assets"),
        Target::Macos => {
            ensure!(
                cfg!(target_os = "macos"),
                "building a Mac bundle requires macOS"
            );
            execute(
                bundle_compiler(&root, dir, Target::Macos)?
                    .args(["build", "--release", "--bin", name, "--manifest-path"])
                    .arg(&manifest)
                    .arg("--target-dir")
                    .arg(&build),
            )?;
            let network = package
                .get("metadata")
                .and_then(|v| v.get("relay"))
                .and_then(|v| v.get("network"))
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            bundle(
                &out,
                &build.join("release").join(name),
                None,
                title,
                network,
            )?
        }
        Target::Windows => {
            execute(
                windows_compiler(&root, dir, &build)?
                    .args(["--bin", name, "--manifest-path"])
                    .arg(windows_compiler_path(&manifest)),
            )?;
            windows_bundle(
                &out,
                &build
                    .join(WINDOWS_TARGET)
                    .join("release")
                    .join(format!("{name}.exe")),
                None,
                None,
                name,
            )?
        }
        Target::Web | Target::WebLib => {
            execute(
                crate::web::compiler(&root, dir, "build", &build)?
                    .args(["--bin", name, "--manifest-path"])
                    .arg(&manifest),
            )?;
            let wasm = crate::web::module(&build, name);
            crate::web::package(target, &out, &wasm, None, name, title)?
        }
        Target::Switch => {
            execute(
                Command::new(root.join("scripts/arm64.sh"))
                    .current_dir(&root)
                    .env("ENGINE_MANIFEST", &manifest)
                    .env("ENGINE_TARGET_DIR", &build),
            )?;
            let lib = build
                .join("aarch64-unknown-none/release")
                .join(format!("lib{}.a", name.replace('-', "_")));
            ensure!(lib.is_file(), "declare crate-type = [\"rlib\", \"staticlib\"] with the default library name in Cargo.toml");
            let path = root.join("platform/switch");
            let base = format!("game-{name}");
            let mut cmd = switch_make(&path);
            let only_2d = package
                .get("metadata")
                .and_then(|v| v.get("relay"))
                .and_then(|v| v.get("only_2d"))
                .and_then(toml::Value::as_bool)
                .unwrap_or(false);
            if only_2d {
                cmd.arg("FLAT=1");
            }
            let icon = crate::icon::jpeg(&root, title, false)?;
            cmd.arg(format!("APP_ICON={}", icon.path().display()));
            execute(
                cmd.current_dir(&root)
                    .arg("-j4")
                    .arg(format!("GAME_LIB={}", lib.display()))
                    .arg(format!("APP_TITLE={title}"))
                    .arg(format!("TARGET={base}"))
                    .arg(format!("BUILD=build-{base}")),
            )?;
            let output = out.join(format!("{name}.nro"));
            fs::copy(path.join(format!("{base}.nro")), &output)?;
            output
        }
    };
    Ok(json!({"passed":true,"template":"rust","title":title,"artifact":artifact,"package":name}))
}
