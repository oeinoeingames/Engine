use crate::{create, PrismVault};
use engine::{
    host,
    runtime::Runtime,
    testing::{self, Check, Trace, TraceEvent, Value},
};
use std::{collections::VecDeque, ffi::CString, path::PathBuf};

#[derive(Default)]
struct Options {
    input: Option<PathBuf>,
    recording: Option<PathBuf>,
    capture: Option<CString>,
    frame: Option<u32>,
    offscreen: bool,
    background_device: bool,
}

impl Options {
    fn parse(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(flag) = arguments.next() {
            let mut next = || {
                arguments
                    .next()
                    .ok_or_else(|| format!("missing value for {}", flag.to_string_lossy()))
            };
            match flag.to_str() {
                Some("--play-actions") => options.input = Some(next()?.into()),
                Some("--record-actions") => options.recording = Some(next()?.into()),
                Some("--capture") => {
                    let path = next()?
                        .into_string()
                        .map_err(|_| "capture path must be UTF-8")?;
                    options.capture =
                        Some(CString::new(path).map_err(|_| "capture path contains NUL")?);
                }
                Some("--capture-frame") => {
                    options.frame = Some(
                        next()?
                            .to_string_lossy()
                            .parse()
                            .map_err(|_| "invalid capture frame")?,
                    );
                }
                Some("--offscreen") => options.offscreen = true,
                Some("--background-device") => options.background_device = true,
                _ => return Err(format!("unknown option {}", flag.to_string_lossy())),
            }
        }
        if options.input.is_some() && options.recording.is_some() {
            return Err("choose live recording or replay".into());
        }
        if options.input.is_none() && (options.offscreen || options.background_device) {
            return Err("offscreen and background-device modes require --play-actions".into());
        }
        Ok(options)
    }
}

pub(crate) struct Replay {
    pub end: u64,
    checks: VecDeque<Check>,
    passed: usize,
    failure: Option<Value>,
}

impl PrismVault {
    pub(crate) fn check_native_replay(&mut self, tick: u64) {
        let expecting = self.native_replay.as_ref().is_some_and(|replay| {
            replay.failure.is_none()
                && replay
                    .checks
                    .front()
                    .is_some_and(|check| check.tick == tick)
        });
        if !expecting {
            return;
        }
        let state = self.observation();
        let replay = self.native_replay.as_mut().expect("live replay check");
        while replay
            .checks
            .front()
            .is_some_and(|check| check.tick == tick)
        {
            let check = replay.checks.pop_front().expect("next live replay check");
            for (field, expected) in check.expect {
                let actual = state.get(&field);
                let matches = actual.is_some_and(|actual| {
                    actual == &expected
                        || ((actual.is_f64() || expected.is_f64())
                            && actual
                                .as_f64()
                                .zip(expected.as_f64())
                                .is_some_and(|(a, b)| (a - b).abs() <= check.tolerance))
                });
                if !matches {
                    replay.failure = Some(serde_json::json!({
                        "tick": tick, "field": field, "expected": expected, "actual": actual,
                    }));
                    return;
                }
            }
            replay.passed += 1;
        }
    }
}

fn install_trace(app: &mut Runtime<PrismVault>, trace: &Trace) -> Result<(), String> {
    trace.validate()?;
    if trace.version != 2 {
        return Err("native gameplay expects a v2 mapped trace".into());
    }
    let changes = trace
        .events
        .iter()
        .filter_map(|event| match event {
            TraceEvent::Mapped(event) => Some(event.into()),
            TraceEvent::Legacy(_) => None,
        })
        .collect();
    app.set_action_replay(changes)?;
    app.game.native_replay = Some(Replay {
        end: u64::from(trace.ticks),
        checks: trace.checks.clone().into(),
        passed: 0,
        failure: None,
    });
    app.game.check_native_replay(0);
    Ok(())
}

pub fn run_native(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<(), String> {
    let options = Options::parse(arguments)?;
    let trace: Option<Trace> = options
        .input
        .as_ref()
        .map(|path| -> Result<Trace, String> {
            let bytes = std::fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
            serde_json::from_slice(&bytes).map_err(|err| format!("{}: {err}", path.display()))
        })
        .transpose()?;
    let (mut app, mut audio) = create(false, trace.is_some());
    if let Some(trace) = &trace {
        install_trace(&mut app, trace)?;
    }
    if options.recording.is_some() {
        app.start_action_recording();
    }
    let mut samples = trace.as_ref().map_or_else(Vec::new, |trace| {
        vec![host::FrameSample::default(); trace.ticks.saturating_mul(4).min(100_000) as usize]
    });
    let stats = host::run_profiled(
        &mut app,
        &mut audio,
        host::Options {
            title: c"Prism Vault",
            ui: true,
            keypad: true,
            mouse_look: true,
            offscreen: options.offscreen,
            background_device: options.background_device,
            capture_path: options.capture.as_deref(),
            capture_frame: options.frame,
            ..Default::default()
        },
        &mut samples,
    )
    .map_err(|err| format!("Prism Vault host error {err}"))?;
    if let Some(path) = &options.recording {
        testing::write_action_recording(path, 17, &mut app)?;
    }
    if let Some(trace) = &trace {
        let mut render_extents = Vec::new();
        for sample in &samples {
            let extent = [sample.render_width, sample.render_height];
            if extent[0] > 0 && extent[1] > 0 && render_extents.last() != Some(&extent) {
                render_extents.push(extent);
            }
        }
        let state = app.game.observation();
        let complete = app.tick_count() >= u64::from(trace.ticks);
        let validation = app.game.native_replay.as_ref().expect("live replay");
        let checks_passed = validation.passed == trace.checks.len() && validation.failure.is_none();
        #[cfg(windows)]
        let backend = host::windows_backend().unwrap_or("windows");
        #[cfg(target_os = "macos")]
        let backend = "metal";
        #[cfg(target_family = "wasm")]
        let backend = "webgl2";
        println!(
            "{}",
            serde_json::json!({
                "complete": complete, "ticks": app.tick_count().min(u64::from(trace.ticks)),
                "passed": complete && checks_passed, "checks": validation.passed,
                "checks_expected": trace.checks.len(), "failure": validation.failure,
                "state": state, "metrics": {
                    "backend": backend, "frames": stats.frames, "audio_frames": stats.audio_frames,
                    "underruns": stats.underruns, "input_drops": stats.input_drops,
                    "cpu_p95_ns": stats.cpu_p95_ns, "gpu_p95_ns": stats.gpu_p95_ns,
                    "peak_bytes": stats.peak_bytes, "gpu_bytes": stats.gpu_bytes,
                    "render_extents": render_extents,
                }
            })
        );
        if !complete {
            return Err("native playback ended before the final tick".into());
        }
        if !checks_passed {
            return Err("native playback state assertions failed".into());
        }
    }
    Ok(())
}
