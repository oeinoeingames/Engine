use engine::{
    host::{self, Action, Application, Flow, Input, Picture},
    runtime::Runtime,
    testing::{self, Trace, TraceEvent},
    time::{ns_to_samples, samples_to_ns, SAMPLES_PER_TICK},
};
use lantern_trail::LanternTrail;
use std::{ffi::CString, fs, path::PathBuf, process::ExitCode};

#[derive(Default)]
pub struct Launch {
    pub capture: Option<PathBuf>,
    pub frame: Option<u32>,
    pub record: Option<PathBuf>,
    pub replay: Option<PathBuf>,
    pub background_device: bool,
}

impl Launch {
    pub fn run(self, storage: engine::storage::Storage) -> Result<ExitCode, String> {
        if self.frame.is_some() && self.capture.is_none() {
            return Err("--capture-frame requires --capture".into());
        }
        let capture = self
            .capture
            .as_ref()
            .map(|p| {
                p.to_str()
                    .ok_or("capture path must be UTF-8")
                    .and_then(|p| CString::new(p).map_err(|_| "invalid capture path"))
            })
            .transpose()?;
        let options = host::Options {
            title: c"Lantern Trail",
            capture_path: capture.as_deref(),
            capture_frame: self.frame,
            background_device: self.background_device,
            ..Default::default()
        };
        let (mut app, mut audio) = lantern_trail::create(false, storage)?;
        if let Some(path) = self.replay {
            if self.record.is_some() {
                return Err("choose either --record-actions or --play-actions".into());
            }
            let trace: Trace = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            trace.validate()?;
            let mut replay = LiveReplay::new(app, trace)?;
            let mut samples = vec![
                host::FrameSample::default();
                replay.trace.ticks.saturating_mul(4).min(16_384) as usize + 1
            ];
            let stats = host::run_profiled(&mut replay, &mut audio, options, &mut samples)
                .map_err(|error| format!("Lantern Trail host failed ({error})"))?;
            let passed = replay.failure.is_none()
                && replay.app.tick_count() == u64::from(replay.trace.ticks);
            #[cfg(windows)]
            let backend = host::windows_backend().unwrap_or("unknown");
            #[cfg(target_os = "macos")]
            let backend = "metal";
            #[cfg(target_family = "wasm")]
            let backend = "webgl2";
            let mut render_extents = Vec::new();
            for frame in samples.iter().take(stats.profile_count as usize) {
                let extent = [frame.render_width, frame.render_height];
                if extent[0] > 0 && extent[1] > 0 && render_extents.last() != Some(&extent) {
                    render_extents.push(extent);
                }
            }
            let display = testing::json!({
                "backend":backend, "frames":stats.frames, "audio_frames":stats.audio_frames,
                "underruns":stats.underruns, "input_drops":stats.input_drops,
                "gpu_p95_ns":stats.gpu_p95_ns, "cpu_p95_ns":stats.cpu_p95_ns, "peak_bytes":stats.peak_bytes,
                "render_extents":render_extents, "canvas_extents":replay.canvas_extents,
            });
            println!(
                "{}",
                testing::json!({
                    "passed": passed, "complete": passed, "ticks": replay.app.tick_count(), "failure": replay.failure,
                    "state": replay.app.game.inspect(), "display": display,
                })
            );
            return Ok(if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        if self.record.is_some() {
            app.start_action_recording();
        }
        host::run(&mut app, &mut audio, options)
            .map_err(|error| format!("Lantern Trail host failed ({error})"))?;
        if let Some(path) = self.record {
            testing::write_action_recording(&path, 0, &mut app)?;
        }
        Ok(ExitCode::SUCCESS)
    }
}

struct LiveReplay {
    app: Runtime<LanternTrail>,
    trace: Trace,
    start: Option<u64>,
    previous_tick: Option<u64>,
    next_check: usize,
    failure: Option<testing::Value>,
    presenting: bool,
    canvas_extents: Vec<[i32; 2]>,
}

impl LiveReplay {
    fn new(mut app: Runtime<LanternTrail>, trace: Trace) -> Result<Self, String> {
        if trace.version != 2 {
            return Err("--play-actions requires an action trace with version 2".into());
        }
        app.set_action_replay(
            trace
                .events
                .iter()
                .filter_map(|event| match event {
                    TraceEvent::Mapped(event) => Some(event.into()),
                    TraceEvent::Legacy(_) => None,
                })
                .collect(),
        )?;
        Ok(Self {
            app,
            trace,
            start: None,
            previous_tick: None,
            next_check: 0,
            failure: None,
            presenting: true,
            canvas_extents: Vec::new(),
        })
    }
}

impl Application for LiveReplay {
    fn set_presenting(&mut self, presenting: bool) {
        self.presenting = presenting;
    }

    fn update(&mut self, now: u64, inputs: &[Input]) -> Flow {
        let limit = u64::from(self.trace.ticks);
        if self.failure.is_some()
            || self.previous_tick == Some(limit)
            || inputs
                .iter()
                .any(|input| input.action() == Some(Action::Quit))
        {
            return Flow::Stop;
        }
        let start = *self.start.get_or_insert(now);
        let end = (ns_to_samples(now.saturating_sub(start)) / SAMPLES_PER_TICK).min(limit);
        let next = self.previous_tick.map_or(0, |t| t + 1);
        for tick in next..=end {
            self.app.set_presenting(self.presenting && tick == end);
            let ns = samples_to_ns(tick * SAMPLES_PER_TICK);
            if self.app.update(ns, &[]) != Flow::Present {
                return Flow::Stop;
            }
            self.previous_tick = Some(tick);
            while let Some(check) = self
                .trace
                .checks
                .get(self.next_check)
                .filter(|check| check.tick == tick)
            {
                let state = self.app.game.inspect();
                for (field, expected) in &check.expect {
                    let actual = state.get(field);
                    let tolerated = (actual
                        .and_then(testing::Value::as_f64)
                        .zip(expected.as_f64()))
                    .is_some_and(|(a, b)| (a - b).abs() <= check.tolerance);
                    if actual != Some(expected) && !tolerated {
                        self.failure = Some(
                            testing::json!({"tick":tick,"field":field,"expected":expected,"actual":actual}),
                        );
                        return Flow::Stop;
                    }
                }
                self.next_check += 1;
            }
        }
        if self.presenting {
            if let Some(overlay) = self.app.picture().overlay {
                let bounds = overlay.bounds();
                let extent = [bounds.w, bounds.h];
                if self.canvas_extents.last() != Some(&extent) {
                    self.canvas_extents.push(extent);
                }
            }
        }
        Flow::Present
    }

    fn render_resolution(&self) -> Option<(u32, u32)> {
        self.app.render_resolution()
    }

    fn picture(&self) -> Picture<'_> {
        self.app.picture()
    }
}
