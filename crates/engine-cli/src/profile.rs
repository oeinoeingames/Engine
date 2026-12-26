mod layers;
// Host-side metrics, frame inspection and offline reports.
pub(crate) mod report;
pub(crate) mod snapshot;
mod stats;
use crate::RunArgs;
use anyhow::{ensure, Context, Result};
use clap::Args;
use engine::{
    diagnostics::{Profile, MAX_FRAMES},
    host::FrameSample,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Args, Default)]
pub(crate) struct ProfileSettings {
    /// Export profile.json, report.html, frames.csv and a Chrome trace.
    #[arg(long, value_name = "DIR")]
    pub profile: Option<PathBuf>,
    /// Include a selected frame's initialized binary buffers in frame.ram.
    #[arg(long)]
    pub ram_dump: bool,
    /// Skip frame inspection and its one-time copy cost.
    #[arg(long, conflicts_with = "ram_dump")]
    pub no_inspection: bool,
    /// Keep normal Metal command buffers together. Disables GPU pass attribution.
    #[arg(long)]
    pub combined_gpu: bool,
    /// Bound the number of recorded frames. A full buffer does not stop play.
    #[arg(long)]
    pub profile_capacity: Option<usize>,
    /// Exclude N leading frames from percentiles, keeping all raw data.
    #[arg(long, default_value_t = 0)]
    pub warmup: u32,
    /// Frame budget in Hz.
    #[arg(long, default_value_t = 60)]
    pub hz: u32,
}
#[derive(Args)]
pub(crate) struct Analyze {
    /// Exported profile.json or a Switch .profile.json file.
    input: PathBuf,
    #[arg(long, default_value = "dist/analysis")]
    out: PathBuf,
    #[arg(long)]
    warmup: Option<u32>,
    #[arg(long)]
    hz: Option<u32>,
    /// Optional .ram capture from the same recording.
    #[arg(long)]
    dump: Option<PathBuf>,
}
#[derive(Args)]
pub(crate) struct Compare {
    baseline: PathBuf,
    candidate: PathBuf,
    /// Fail if CPU or GPU p95 increases by more than this percentage.
    #[arg(long)]
    max_regression: Option<f64>,
    /// Fail if peak process footprint grows by more than this many MiB.
    #[arg(long)]
    max_growth_mib: Option<f64>,
    /// Show different workloads side by side. Performance gates still require a matching workload.
    #[arg(long)]
    allow_mismatch: bool,
}
pub(crate) fn load(input: &Path) -> Result<Profile> {
    let path = if input.is_dir() {
        input.join("profile.json")
    } else {
        input.to_path_buf()
    };
    ensure!(
        path.metadata()
            .with_context(|| path.display().to_string())?
            .len()
            <= 192 << 20,
        "profile is larger than 192 MiB"
    );
    let mut profile: Profile = serde_json::from_slice(&fs::read(&path)?)
        .with_context(|| format!("decoding {}", path.display()))?;
    profile.validate().map_err(anyhow::Error::msg)?;
    profile.normalize_origin();
    Ok(profile)
}
pub(crate) fn analyze(args: Analyze) -> Result<Value> {
    let mut p = load(&args.input)?;
    p.warmup = args.warmup.unwrap_or(p.warmup);
    p.frame_hz = args.hz.unwrap_or(p.frame_hz);
    p.validate().map_err(anyhow::Error::msg)?;
    let regions = args.dump.as_deref().map(snapshot::describe).transpose()?;
    if let (Some(id), Some(data)) = (&p.dump_id, &regions) {
        ensure!(
            data["fingerprint"] == *id,
            "dump fingerprint does not match this recording"
        );
    }
    let frame = args.dump.as_deref().map(snapshot::read).transpose()?;
    if let Some(f) = &frame {
        ensure!(
            p.inspection_frame.is_none_or(|i| i == f.index)
                && f.index < p.samples.len()
                && p.details.get(f.index).is_none_or(|d| f.sample == d.sample),
            "dump does not match the selected profile frame"
        );
    }
    report::write(&args.out, p, frame.as_ref(), false, regions)
}
pub(crate) fn compare(args: Compare) -> Result<Value> {
    let a = load(&args.baseline)?;
    let b = load(&args.candidate)?;
    let matched = a.title == b.title
        && a.mode == b.mode
        && a.audio == b.audio
        && a.backend == b.backend
        && a.build == b.build
        && a.gpu_split == b.gpu_split
        && a.platform == b.platform
        && a.view == b.view
        && a.frame_hz == b.frame_hz
        && a.warmup == b.warmup
        && a.workload == b.workload
        && a.exposure_ev == b.exposure_ev
        && a.hdr == b.hdr
        && a.output == b.output
        && a.output_headroom == b.output_headroom
        && a.output_switches == b.output_switches
        && a.hdr_headroom == b.hdr_headroom
        && a.inspection_frame == b.inspection_frame
        && a.budget_mib == b.budget_mib
        && a.samples.len() == b.samples.len()
        && a.samples
            .iter()
            .zip(&b.samples)
            .all(|(x, y)| x.render_width == y.render_width && x.render_height == y.render_height);
    if args.max_regression.is_some() || args.max_growth_mib.is_some() {
        ensure!(
            a.workload.is_some() && b.workload.is_some(),
            "profiling gates require recorded workloads"
        );
    }
    ensure!(matched || (args.allow_mismatch && args.max_regression.is_none() && args.max_growth_mib.is_none()),
        "profiles differ in workload, mode, backend, timing policy or sample count. Use --allow-mismatch for inspection");
    for n in [args.max_regression, args.max_growth_mib]
        .into_iter()
        .flatten()
    {
        ensure!(n.is_finite() && n >= 0., "invalid regression threshold");
    }
    let sa = stats::summary(&a);
    let sb = stats::summary(&b);
    let mut changes = json!({});
    let mut failures = Vec::new();
    for key in [
        "cpu_ns",
        "gpu_ns",
        "wait_ns",
        "update_ns",
        "simulation_ns",
        "scene_ns",
        "ui_ns",
        "stream_ns",
        "shadow_ns",
        "world_ns",
        "overlay_ns",
        "audio_max_ns",
        "allocations",
        "upload_bytes",
        "process_bytes",
        "heap_bytes",
        "gpu_bytes",
        "view_bytes",
    ] {
        let column = if key.ends_with("bytes") && key != "upload_bytes" {
            "max_all"
        } else {
            "p95"
        };
        let before = sa["metrics"][key][column].as_f64().unwrap_or(0.);
        let after = sb["metrics"][key][column].as_f64().unwrap_or(0.);
        let change = (before > 0.).then(|| (after - before) * 100. / before);
        changes[key] = json!({"stat":column,"before":before,"after":after,"delta":after-before,"percent":change});
        if matches!(key, "gpu_ns" | "cpu_ns")
            && args.max_regression.is_some_and(|limit| {
                let required = key == "cpu_ns" || a.backend != "virtual";
                required && (before <= 0. || after <= 0. || change.is_some_and(|v| v > limit))
            })
        {
            failures.push(key);
        }
        if key == "process_bytes"
            && args.max_growth_mib.is_some_and(|limit| {
                before == 0. || after == 0. || after - before > limit * 1048576.
            })
        {
            failures.push(key);
        }
    }
    Ok(
        json!({"passed":failures.is_empty(),"matched":matched,"failures":failures,"metrics":changes}),
    )
}

pub(crate) struct Run {
    pub samples: Vec<FrameSample>,
    pub limit: usize,
    info: Profile,
    root: Option<PathBuf>,
    selected: Option<usize>,
    dump: bool,
}
impl Run {
    pub fn begin(
        o: &RunArgs,
        c: &game::Config,
        session: &mut game::Session<'_>,
        headless: bool,
        duration: u64,
        workload: Option<String>,
    ) -> Result<Self> {
        let args = &o.profiler;
        let root = args.profile.clone();
        let active = root.is_some();
        ensure!(
            active
                || !(args.ram_dump
                    || args.no_inspection
                    || args.combined_gpu
                    || args.warmup > 0
                    || args.profile_capacity.is_some()),
            "profiling options require the profile command or --profile DIR"
        );
        let virtual_clock = headless || o.offscreen;
        let max = if virtual_clock {
            (duration.div_ceil(engine::time::SAMPLES_PER_TICK) + 1) as usize
        } else {
            MAX_FRAMES
        };
        let cap = args.profile_capacity.unwrap_or(8192);
        let limit = if active {
            cap.min(max)
                .min(o.frames.map_or(usize::MAX, |n| n as usize))
        } else {
            0
        };
        let mut selected = None;
        if let Some(dir) = &root {
            ensure!(
                (1..=MAX_FRAMES).contains(&cap) && limit > args.warmup as usize,
                "invalid profiler capacity or warmup"
            );
            ensure!(
                (1..=1000).contains(&args.hz),
                "frame budget must be in 1..1000 Hz"
            );
            fs::create_dir_all(dir)?;
            if !args.no_inspection {
                selected = Some(o.capture_frame.map_or(30.min(limit - 1), |n| n as usize));
            }
            session
                .enable_profile(limit, selected, virtual_clock)
                .map_err(anyhow::Error::msg)?;
        }
        let backend = if headless {
            "virtual"
        } else if cfg!(windows) {
            if o.offscreen {
                "windows-software"
            } else {
                "windows"
            }
        } else if o.offscreen {
            "metal-offscreen"
        } else if o.device {
            "macos-device"
        } else {
            "macos"
        };
        let mut info = Profile::new(c.title.clone(), backend, Vec::new());
        info.audio = serde_json::to_value(c.audio)?
            .as_str()
            .unwrap_or_default()
            .into();
        info.mode = serde_json::to_value(c.render)?
            .as_str()
            .unwrap_or_default()
            .into();
        info.warmup = args.warmup;
        info.frame_hz = args.hz;
        info.budget_mib = c.budget_mib;
        info.gpu_split = cfg!(target_os = "macos") && active && !headless && !args.combined_gpu;
        info.view = o.display.view.clone().unwrap_or_else(|| "lit".into());
        info.exposure_ev = o.display.ev();
        info.hdr = o.display.hdr.clone().unwrap_or_default();
        info.hdr_headroom = o.display.hdr_headroom;
        info.workload = workload.map(|id| {
            // Include optional I/O and timing-sensitive runtime choices.
            let settings = (
                id,
                o.hide_ui,
                o.audio_frames.unwrap_or(128),
                o.capture.is_some(),
                o.display.hdr_capture.is_some(),
                o.display.metal_trace.is_some(),
                o.wav.is_some(),
                o.record.is_some(),
                o.save.is_some(),
            );
            format!(
                "{:016x}",
                engine::assets::fingerprint(&serde_json::to_vec(&settings).unwrap())
            )
        });
        let mut samples = Vec::with_capacity(limit);
        if !headless {
            samples.resize(limit, FrameSample::default());
        }
        Ok(Self {
            samples,
            limit,
            root,
            selected,
            info,
            dump: args.ram_dump,
        })
    }
    #[cfg(all(any(target_os = "macos", windows), feature = "host"))]
    pub fn split(&self) -> bool {
        self.info.gpu_split
    }
    pub fn finish(self, session: &mut game::Session<'_>, perf: &Value) -> Result<Value> {
        let Some(root) = self.root else {
            return Ok(Value::Null);
        };
        let (mut details, frame) = session.take_profile();
        let mut p = self.info;
        if let Some(backend) = perf["backend"].as_str() {
            p.backend = backend.into();
        }
        p.samples = self.samples;
        p.total_frames = perf["frames"].as_u64().unwrap_or(p.samples.len() as u64);
        p.samples.truncate(p.total_frames as usize);
        details.truncate(p.samples.len());
        p.details = details;
        p.inspection_frame = frame.as_ref().map(|f| f.index);
        p.output = perf["display"]["output"]
            .as_str()
            .unwrap_or("virtual")
            .into();
        p.output_headroom = perf["display"]["headroom"].as_f64().map(|v| v as f32);
        p.output_switches = perf["display"]["switches"].as_u64().unwrap_or(0) as u32;
        p.process_peak_bytes = perf["peak_bytes"].as_u64().unwrap_or(0);
        p.input_drops = perf["input_drops"].as_u64().unwrap_or(0);
        p.audio_underruns = perf["device_underruns"].as_u64().unwrap_or(0);
        p.validate().map_err(anyhow::Error::msg)?;
        p.normalize_origin();
        ensure!(
            self.selected.is_none() || frame.is_some() || !self.dump,
            "selected RAM frame was never presented"
        );
        report::write(&root, p, frame.as_ref(), self.dump, None)
    }
}
