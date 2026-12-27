//! Drive an opted-in Rust game through its own binary. The parent never links
//! the user's game types. Each game chooses its own observable JSON fields.
use crate::{import, package, parent, write_json, Cmd, Target};
use anyhow::{bail, ensure, Context, Result};
use engine::testing::{Request, Tools, Trace};
use serde_json::{json, Value};
use std::{fs, io::Seek, path::Path, process::Command};

pub fn dispatch(dir: &Path, command: Cmd) -> Result<Value> {
    if let Cmd::Build {
        target,
        out,
        only_2d,
        hardware_check,
    } = command
    {
        ensure!(
            !hardware_check && !only_2d,
            "custom Rust games select features in Cargo.toml and provide their own hardware tests"
        );
        validate_levels(dir)?;
        return package::rust_game(dir, target, &out);
    }
    let dir = dir.canonicalize()?;
    let manifest = dir.join("Cargo.toml");
    let spec: toml::Value = toml::from_str(&fs::read_to_string(&manifest)?)?;
    let package = spec
        .get("package")
        .context("expected a Rust game package")?;
    let relay = package.get("metadata").and_then(|m| m.get("relay"));
    let name = package
        .get("name")
        .and_then(toml::Value::as_str)
        .context("no package name")?;
    ensure!(
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
        "invalid game package name"
    );
    let sdk = crate::sdk_root()?;
    let build = sdk.join("target/games").join(name);
    let mut cargo = Command::new("cargo");
    cargo.current_dir(&dir);
    let interactive = matches!(&command, Cmd::Run(a) if !a.headless && !a.offscreen && a.script.is_none() && a.ticks.is_none() && a.capture.is_none() && a.capture_frame.is_none());
    let mut args = match command {
        Cmd::Validate { target } => {
            validate_levels(&dir)?;
            match target {
                Target::Pak => bail!("standalone Rust games own their assets"),
                Target::Macos => package::execute(
                    cargo
                        .args(["check", "--bin", name, "--lib", "--target-dir"])
                        .arg(&build),
                )?,
                Target::Windows => package::execute(
                    cargo
                        .args(["check", "--target", package::WINDOWS_TARGET])
                        .args(["--bin", name, "--lib", "--target-dir"])
                        .arg(&build),
                )?,
                Target::Web | Target::WebLib => package::execute(
                    crate::web::compiler(&sdk, &dir, "check", &build)?
                        .args(["--bin", name, "--lib"]),
                )?,
                Target::Switch => package::execute(
                    Command::new(sdk.join("scripts/arm64.sh"))
                        .env("ENGINE_MANIFEST", &manifest)
                        .env("ENGINE_TARGET_DIR", &build),
                )?,
            }
            return Ok(json!({"passed":true,"package":name,"template":"rust","check":"compile"}));
        }
        Cmd::Replay { file, mut options } => {
            ensure!(options.script.is_none(), "provide one replay path");
            options.script = Some(file);
            options
        }
        Cmd::Test(options) => options,
        Cmd::Run(options) => options,
        _ => bail!("use engine validate, run, build, test or replay for a Rust SDK project"),
    };
    ensure!(!args.device && !args.hide_ui && !args.mute && args.save.is_none() && args.audio_frames.is_none() && args.wav.is_none() && args.frames.is_none(),
        "supported SDK options are --headless, --offscreen, --script, --ticks, --seed, --record, --capture, --capture-frame and opt-in --storage-dir");
    if let Some(path) = &args.storage_dir {
        ensure!(
            relay
                .and_then(|m| m.get("test_storage"))
                .and_then(toml::Value::as_bool)
                == Some(true),
            "--storage-dir requires package.metadata.relay.test_storage = true for an SDK game"
        );
        cargo.env("RELAY_STORAGE_DIR", std::path::absolute(path)?);
    }
    cargo.args(["run", "--quiet"]);
    if args.profiler.profile.is_some() && !cfg!(debug_assertions) {
        cargo.arg("--release");
    }
    cargo
        .args(["--bin", name, "--target-dir"])
        .arg(&build)
        .arg("--");
    if interactive {
        ensure!(
            args.profiler.profile.is_none()
                && args.display.view.is_none()
                && args.display.hdr.is_none()
                && args.display.exposure_ev.is_none()
                && args.display.metal_trace.is_none()
                && args.display.hdr_capture.is_none(),
            "use engine profile or test --offscreen for SDK instrumentation"
        );
        ensure!(
            args.seed.is_none() && args.record.is_none(),
            "use engine test to set a replay seed or record a trace"
        );
        package::execute(&mut cargo)?;
        return Ok(json!({"passed":true,"package":name,"template":"rust"}));
    }
    let default = relay
        .and_then(|m| m.get("test_trace"))
        .and_then(toml::Value::as_str)
        .context(
            "game must opt in with package.metadata.relay.test_trace and handle --engine-test",
        )?;
    let file = if let Some(path) = &args.script {
        path.clone()
    } else {
        import::asset_path(&dir, Path::new(default))?
    };
    let mut trace: Trace =
        serde_json::from_slice(&fs::read(&file).with_context(|| file.display().to_string())?)
            .with_context(|| file.display().to_string())?;
    trace.validate().map_err(anyhow::Error::msg)?;
    let mut prefix = false;
    if let Some(ticks) = args.ticks {
        let ticks = ticks.try_into().context("invalid tick count")?;
        prefix = ticks < trace.ticks;
        trace.ticks = ticks;
        trace
            .events
            .retain(|e| e.sample() <= u64::from(ticks) * engine::time::SAMPLES_PER_TICK);
        trace.checks.retain(|c| c.tick <= u64::from(ticks));
    }
    if let Some(seed) = args.seed {
        trace.seed = seed;
    }
    trace.validate().map_err(anyhow::Error::msg)?;
    let profiling = args.profiler.profile.is_some();
    ensure!(
        profiling
            || (!args.profiler.ram_dump
                && !args.profiler.no_inspection
                && !args.profiler.combined_gpu
                && args.profiler.profile_capacity.is_none()
                && args.profiler.warmup == 0),
        "use the profile command or --profile DIR"
    );
    let temp = profiling.then(tempfile::tempdir).transpose()?;
    let capacity = args
        .profiler
        .profile_capacity
        .unwrap_or(8192)
        .min(trace.ticks as usize + 1);
    ensure!(
        (1..=engine::diagnostics::MAX_FRAMES).contains(&capacity)
            && capacity > args.profiler.warmup as usize,
        "invalid profile capacity or warmup"
    );
    let snapshot = (profiling && !args.profiler.no_inspection).then(|| {
        args.capture_frame
            .map_or(30.min(capacity - 1), |n| n as usize)
    });
    let capture = args.capture.or_else(|| {
        args.capture_frame
            .filter(|_| !profiling && args.display.hdr_capture.is_none())
            .map(|_| "capture.png".into())
    });
    ensure!(
        capture.is_none() || !args.headless,
        "an SDK game PNG capture requires offscreen mode"
    );
    let offscreen = args.offscreen || capture.is_some() || args.display.hdr_capture.is_some();
    args.display.resolve(&Default::default(), !offscreen)?;
    ensure!(
        args.display.id() < engine::host::DEBUG_VIEWS.len() as u32,
        "use dump render for software-only diagnostics"
    );
    let absolute = |path: &Path| -> Result<String> {
        parent(path)?;
        Ok(std::env::current_dir()?
            .join(path)
            .to_str()
            .context("capture path must be UTF-8")?
            .to_owned())
    };
    let tools = Tools {
        profile_dir: temp.as_ref().map(|t| t.path().to_owned()),
        capacity,
        snapshot,
        frame_stream: snapshot.is_some(),
        split_passes: profiling && !args.profiler.combined_gpu,
        debug_view: args.display.id(),
        hdr: args.display.hdr_mode(),
        exposure_ev: args.display.ev(),
        headroom: args.display.hdr_headroom,
        pfm: args
            .display
            .hdr_capture
            .as_deref()
            .map(absolute)
            .transpose()?,
        metal_trace: args
            .display
            .metal_trace
            .as_deref()
            .map(absolute)
            .transpose()?,
    };
    let req = Request {
        trace,
        offscreen,
        capture: capture.as_deref().map(absolute).transpose()?,
        capture_frame: args
            .capture_frame
            .filter(|_| capture.is_some() || tools.pfm.is_some()),
        tools: Some(tools),
    };
    // Cargo may produce diagnostics before the game reads the request.
    // A seekable input avoids backpressure for long recordings.
    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&mut input, &req)?;
    input.rewind()?;
    let output = cargo.arg("--engine-test").stdin(input).output()?;
    let (frame, result) = if let Some(data) = output
        .stdout
        .strip_prefix(engine::testing::FRAME_STREAM_MAGIC)
    {
        ensure!(snapshot.is_some(), "unexpected binary frame");
        let (length, data) = data.split_at_checked(8).context("missing picture length")?;
        let size = usize::try_from(u64::from_le_bytes(length.try_into()?))?;
        let (body, text) = data
            .split_at_checked(size)
            .context("truncated SDK picture")?;
        (Some(crate::profile::snapshot::decode(body)?), text)
    } else {
        (None, output.stdout.as_slice())
    };
    let mut report: Value = serde_json::from_slice(result).with_context(|| {
        format!(
            "game test command failed: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&result[..result.len().min(4096)])
        )
    })?;
    ensure!(
        report.is_object() && report["passed"].as_bool() == Some(output.status.success()),
        "inconsistent test exit code"
    );
    if let Some(record) = args.record {
        write_json(&record, &req.trace)?;
    }
    if let (Some(tmp), Some(dir)) = (temp, args.profiler.profile) {
        if report["complete"] == true {
            let mut profile = crate::profile::load(tmp.path())?;
            profile.title = relay
                .and_then(|m| m.get("title"))
                .and_then(toml::Value::as_str)
                .unwrap_or(name)
                .into();
            profile.warmup = args.profiler.warmup;
            profile.frame_hz = args.profiler.hz;
            profile.inspection_frame = snapshot;
            profile.exposure_ev = args.display.ev();
            profile.hdr_headroom = args.display.hdr_headroom;
            profile.hdr = args.display.hdr.unwrap_or_default();
            profile.view = args.display.view.unwrap_or_else(|| "lit".into());
            let identity = (
                name,
                &req.trace,
                req.capture.is_some(),
                args.display.hdr_capture.is_some(),
                args.display.metal_trace.is_some(),
            );
            profile.workload = Some(format!(
                "{:016x}",
                engine::assets::fingerprint(&serde_json::to_vec(&identity)?)
            ));
            profile.validate().map_err(anyhow::Error::msg)?;
            ensure!(
                frame.as_ref().map(|f| f.index) == snapshot,
                "SDK snapshot does not match the requested frame"
            );
            report["profile"] = crate::profile::report::write(
                &dir,
                profile,
                frame.as_ref(),
                args.profiler.ram_dump,
                None,
            )?;
        }
    }
    report["package"] = json!(name);
    report["validation_scope"] = json!(if prefix { "prefix" } else { "sdk-replay" });
    if prefix {
        report["complete"] = json!(false);
    }
    Ok(report)
}

fn validate_levels(project: &Path) -> Result<()> {
    if crate::level::has_default_index(project) {
        crate::level::check(project)?;
    }
    Ok(())
}
