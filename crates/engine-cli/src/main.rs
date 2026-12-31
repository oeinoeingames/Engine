#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);
mod display;
#[cfg(feature = "3d")]
mod environment;
mod icon;
mod import;
mod inspect;
mod level;
#[cfg(feature = "3d")]
mod model;
#[cfg(feature = "3d")]
mod model_source;
mod network;
mod package;
mod profile;
mod project;
mod runner;
mod rust_game;
mod storage;
mod web;

use anyhow::{ensure, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use game::{Audio, Config, Render};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "engine",
    version,
    about = "Build, play and verify a shared macOS / Windows / Switch / web game"
)]
struct Cli {
    /// Project directory containing engine.toml or an SDK Cargo.toml.
    #[arg(long, global = true, conflicts_with = "pak")]
    project: Option<PathBuf>,
    /// Read a compiled package instead of importing source files.
    #[arg(long, global = true)]
    pak: Option<PathBuf>,
    #[arg(long, global = true)]
    json: bool,
    /// Select the Windows graphics backend for interactive play.
    #[arg(long, global = true, value_parser = ["auto", "vulkan", "dx12", "d3d12"])]
    graphics_backend: Option<String>,
    #[command(flatten)]
    overrides: Overrides,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Args, Default)]
struct Overrides {
    #[arg(long,global=true,value_parser=["2d","3d"])]
    render: Option<String>,
    #[arg(long,global=true,value_parser=["basic","spatial","rhythm"])]
    audio: Option<String>,
    #[arg(long,global=true,alias="memory-limit",value_parser=parse_budget)]
    budget_mib: Option<u32>,
    /// Positive values judge input later in the song, in 48 kHz samples.
    #[arg(long, global = true, allow_hyphen_values = true)]
    offset_samples: Option<i32>,
}
fn parse_budget(s: &str) -> Result<u32, String> {
    s.trim_end_matches("MiB")
        .parse()
        .map_err(|_| "expected MiB as an integer".into())
}
impl Overrides {
    fn require_none(&self) -> Result<()> {
        ensure!(self.render.is_none() && self.audio.is_none() && self.budget_mib.is_none() && self.offset_samples.is_none(),
            "configure a Rust game's renderer, audio and memory settings in its own code and Cargo.toml");
        Ok(())
    }
    fn apply(&self, c: &mut Config) -> Result<()> {
        if let Some(v) = &self.render {
            c.render = if v == "3d" {
                Render::Stage
            } else {
                Render::Flat
            }
        }
        if let Some(v) = &self.audio {
            c.audio = match v.as_str() {
                "basic" => Audio::Basic,
                "spatial" => Audio::Spatial,
                _ => Audio::Rhythm,
            }
        }
        if let Some(v) = self.budget_mib {
            c.adaptive_budget = false;
            c.budget_mib = v
        }
        if let Some(v) = self.offset_samples {
            c.offset_samples = v
        }
        c.validate().map_err(anyhow::Error::msg)
    }
}
#[derive(Copy, Clone, ValueEnum, PartialEq, Eq)]
enum Target {
    Macos,
    Windows,
    Switch,
    /// One HTML file that opens directly in a browser.
    Web,
    /// A .wasm file and an ES module for a canvas in your own page.
    WebLib,
    Pak,
}
const DESKTOP_TARGET: &str = if cfg!(windows) { "windows" } else { "macos" };
#[derive(Copy, Clone, ValueEnum)]
enum Template {
    /// A data-driven rhythm game.
    Rhythm,
    /// A standalone Rust arcade game.
    Rust,
    /// A standalone Rust lobby with room discovery, hosting and join.
    Lan,
}
#[derive(Copy, Clone, ValueEnum)]
enum Schema {
    Profile,
    SdkReplay,
    Project,
    Chart,
    Replay,
}

#[derive(Subcommand)]
enum Cmd {
    /// Inspect or update a bounded game storage namespace.
    Storage(storage::Arguments),
    /// Discover LAN rooms, host a session or join a server.
    Net(network::Arguments),
    /// Validate, watch or reimport level content.
    Level(level::Arguments),
    /// Inspect, preview or cook a GLB, glTF or OBJ/MTL model.
    #[cfg(feature = "3d")]
    Model(model::Arguments),
    /// Record a replay with CPU, GPU, memory, audio and frame inspection.
    Profile {
        #[arg(long, default_value = "dist/profile")]
        out: PathBuf,
        #[command(flatten)]
        options: RunArgs,
    },
    /// Build an offline report from an engine profile.
    Analyze(profile::Analyze),
    /// Compare two recordings and optionally apply CI performance limits.
    Compare(profile::Compare),
    /// Inspect, diff or render a frame.ram snapshot.
    Dump(profile::snapshot::Arguments),
    /// Inspect local toolchain availability without installing anything.
    Doctor {
        #[arg(long, value_enum, default_value = DESKTOP_TARGET)]
        target: Target,
    },
    /// Print the versioned JSON Schema for an input document.
    Schema {
        #[arg(value_enum)]
        kind: Schema,
    },
    /// Create a rhythm game, standalone Rust game or playable LAN lobby.
    New {
        dir: PathBuf,
        #[arg(long, value_enum, default_value = "rhythm")]
        template: Template,
    },
    /// Validate all inputs, asset sizes and the memory budget.
    Validate {
        #[arg(long, value_enum, default_value = DESKTOP_TARGET)]
        target: Target,
    },
    /// Run interactively or play inputs from --script.
    Run(RunArgs),
    /// Exercise a chart with perfect input, or use --script. Uses virtual time by default.
    Test(RunArgs),
    /// Replay recorded inputs and evaluate assertions.
    Replay {
        file: PathBuf,
        #[command(flatten)]
        options: RunArgs,
    },
    /// Generate a deterministic perfect-play input trace.
    Autoplay {
        #[arg(long)]
        out: PathBuf,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Produce a .pak, Mac application, Windows ZIP, devkitPro NRO, HTML page or web module.
    Build {
        #[arg(long, value_enum)]
        target: Target,
        #[arg(long, default_value = "dist")]
        out: PathBuf,
        /// Remove the 3D scene crate and make the stage toggle inert.
        #[arg(long)]
        only_2d: bool,
        /// Build a Switch auto-play measurement NRO that never writes player saves.
        #[arg(long)]
        hardware_check: bool,
    },
}
#[derive(Default, Args)]
struct RunArgs {
    #[command(flatten)]
    display: display::Settings,
    #[command(flatten)]
    profiler: profile::ProfileSettings,
    #[arg(long, conflicts_with = "offscreen")]
    headless: bool,
    /// Test Windows or macOS graphics and audio devices with muted, timestamped input.
    #[arg(long, conflicts_with_all = ["offscreen","headless","wav","script","ticks","frames","capture","capture_frame"])]
    device: bool,
    /// Render without a window or audio device (Metal on macOS, software on Windows).
    #[arg(long)]
    offscreen: bool,
    #[arg(long)]
    script: Option<PathBuf>,
    #[arg(long)]
    seed: Option<u64>,
    /// Override the duration of generated input in 60 Hz ticks.
    #[arg(long)]
    ticks: Option<u64>,
    /// Stop native presentation after this many frames.
    #[arg(long)]
    frames: Option<u32>,
    /// Write a PNG. Use --offscreen to render through the platform host.
    #[arg(long)]
    capture: Option<PathBuf>,
    /// Zero-based frame to capture while verifying the full replay.
    #[arg(long)]
    capture_frame: Option<u32>,
    /// Hide the HUD and menus for scene inspection.
    #[arg(long)]
    hide_ui: bool,
    /// Use a legacy score JSON file instead of the game store.
    #[arg(long)]
    save: Option<PathBuf>,
    /// Open this storage directory for a repeatable game test or separate profile.
    #[arg(long, conflicts_with = "save")]
    storage_dir: Option<PathBuf>,
    #[arg(long)]
    record: Option<PathBuf>,
    /// Render a stereo float WAV without a playback device.
    #[arg(long, conflicts_with = "offscreen")]
    wav: Option<PathBuf>,
    #[arg(long)]
    mute: bool,
    #[arg(long)]
    audio_frames: Option<u32>,
}
/// Only the development CLI has access to the SDK checkout. An exported app
/// carries its own package and must never depend on the build machine.
fn sdk_root() -> Result<PathBuf> {
    const SDK: Option<&str> = if option_env!("RELAY_APP_BUNDLE").is_some() {
        None
    } else {
        Some(env!("CARGO_MANIFEST_DIR"))
    };
    let dir = SDK.context("this command requires the source SDK's ./engine executable")?;
    Ok(Path::new(dir).join("../..").canonicalize()?)
}

fn run(cli: Cli) -> Result<Value> {
    if let Some(backend) = &cli.graphics_backend {
        ensure!(cfg!(windows), "--graphics-backend requires Windows");
        std::env::set_var("RELAY_GRAPHICS_BACKEND", backend);
    }
    let overrides = &cli.overrides;
    let command = cli.command.unwrap_or_else(|| Cmd::Run(RunArgs::default()));
    let rust_project = cli
        .project
        .as_deref()
        .filter(|p| !p.join("engine.toml").exists() && p.join("Cargo.toml").is_file());
    let command = match command {
        Cmd::Analyze(args) => return profile::analyze(args),
        Cmd::Compare(args) => return profile::compare(args),
        Cmd::Dump(args) => return profile::snapshot::run(args),
        Cmd::Profile { out, mut options } => {
            ensure!(options.profiler.profile.is_none(), "use profile --out DIR");
            options.profiler.profile = Some(out);
            if !options.device && !options.offscreen && !options.headless && options.wav.is_none() {
                options.offscreen = cfg!(all(any(target_os = "macos", windows), feature = "host"));
            }
            if rust_project.is_none()
                && !options.device
                && options.ticks.is_none()
                && options.script.is_none()
                && options.wav.is_none()
            {
                options.ticks = Some(180);
            }
            Cmd::Test(options)
        }
        other => other,
    };
    #[cfg(feature = "3d")]
    if let Cmd::Model(options) = command {
        return model::run(options);
    }
    if let Cmd::Net(options) = command {
        return network::run(options);
    }
    if let Cmd::Storage(options) = command {
        return storage::run(options);
    }
    if let Cmd::Level(options) = command {
        ensure!(cli.pak.is_none(), "level commands require a source project");
        return level::run(cli.project.as_deref(), options, cli.json);
    }
    if let Cmd::Doctor { target } = command {
        return inspect::doctor(target);
    }
    if let Cmd::Schema { kind } = command {
        return inspect::schema(kind);
    }
    if let Cmd::New { dir, template } = command {
        return project::new(&dir, overrides, template);
    }
    if let Some(root) = rust_project {
        overrides.require_none()?;
        return rust_game::dispatch(root, command);
    }
    let switch = matches!(
        command,
        Cmd::Build {
            target: Target::Switch,
            ..
        } | Cmd::Validate {
            target: Target::Switch
        }
    );
    let file = cli.pak.clone().or_else(|| {
        if cli.project.is_none() {
            project::embedded()
        } else {
            None
        }
    });
    let video = project::video(cli.project.as_deref(), cli.pak.as_deref())?;
    let mut stream;
    let mut compiled;
    let data;
    let content = if let Some(path) =
        file.filter(|_| !matches!(command, Cmd::Validate { .. } | Cmd::Build { .. }))
    {
        let file = fs::File::open(&path).with_context(|| path.display().to_string())?;
        let total = file.metadata()?.len() as usize;
        let limit = overrides
            .budget_mib
            .map_or(usize::MAX, |n| n as usize * engine::memory::MIB);
        stream = game::StreamedProject::open(file, total, limit).map_err(anyhow::Error::msg)?;
        let mut content = stream.content().map_err(anyhow::Error::msg)?;
        overrides.apply(&mut content.config)?;
        content.validate().map_err(anyhow::Error::msg)?;
        content
    } else {
        data = project::load(
            cli.project.as_deref(),
            cli.pak.as_deref(),
            overrides,
            switch,
        )?;
        match command {
            Cmd::Validate { .. } => return project::validate(&data, overrides),
            Cmd::Build {
                target,
                out,
                only_2d,
                hardware_check,
            } => {
                return package::build(
                    target,
                    &out,
                    &data,
                    video.as_deref(),
                    only_2d,
                    hardware_check,
                )
            }
            _ => {}
        }
        compiled = project::stream(&data, overrides)?;
        compiled.content().map_err(anyhow::Error::msg)?
    };
    match command {
        Cmd::New { .. }
        | Cmd::Validate { .. }
        | Cmd::Build { .. }
        | Cmd::Schema { .. }
        | Cmd::Profile { .. }
        | Cmd::Analyze(_)
        | Cmd::Compare(_)
        | Cmd::Dump(_)
        | Cmd::Storage(_)
        | Cmd::Net(_)
        | Cmd::Level(_)
        | Cmd::Doctor { .. } => unreachable!(),
        #[cfg(feature = "3d")]
        Cmd::Model(_) => unreachable!(),
        Cmd::Run(options) => {
            runner::execute(content, options, false, overrides.offset_samples, video)
        }
        Cmd::Test(options) => {
            runner::execute(content, options, true, overrides.offset_samples, video)
        }
        Cmd::Replay { file, mut options } => {
            ensure!(
                options.script.is_none(),
                "use either --script or the replay path"
            );
            options.script = Some(file);
            runner::execute(content, options, true, overrides.offset_samples, video)
        }
        Cmd::Autoplay { out, seed } => {
            let trace = game::perfect(&content, seed);
            write_json(&out, &trace)?;
            Ok(json!({"passed":true,"trace":out,"events":trace.events.len()}))
        }
    }
}
fn parent(path: &Path) -> Result<&Path> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
    Ok(dir)
}
fn write_json(path: &Path, data: &impl serde::Serialize) -> Result<()> {
    use std::io::Write;
    let dir = parent(path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, data)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)
        .with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}
fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) if error.use_stderr() && std::env::args_os().any(|x| x == "--json") => {
            println!(
                "{}",
                json!({"passed":false,"code":"arguments","error":error.to_string()})
            );
            return ExitCode::from(2);
        }
        Err(e) => e.exit(),
    };
    let compact = cli.json;
    let result = run(cli)
        .unwrap_or_else(|e| json!({"passed":false,"code":"engine","error":format!("{e:#}")}));
    let success = result.get("passed") == Some(&Value::Bool(true));
    if compact {
        println!("{result}")
    } else {
        println!("{}", serde_json::to_string_pretty(&result).unwrap())
    }
    if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
