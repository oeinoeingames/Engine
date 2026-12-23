//! Desktop replay driver shared by Rust SDK games. Only the game's input and
//! clock are driven. State inspection is read-only and runs on assertion ticks.
use crate::{
    audio::AudioRenderer,
    host::{Action, Application, Flow, Input, Picture},
    runtime::{Game, Runtime},
    time::{ns_to_samples, samples_to_ns, SAMPLES_PER_TICK},
};
use serde::{Deserialize, Serialize};
pub use serde_json::{json, Value};
use std::collections::BTreeMap;

fn pressed() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub sample: u64,
    pub action: Action,
    #[serde(default = "pressed")]
    pub down: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub tick: u64,
    pub expect: BTreeMap<String, Value>,
    /// Absolute tolerance for floating-point observations only.
    #[serde(default)]
    pub tolerance: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    pub version: u32,
    pub seed: u64,
    pub ticks: u32,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub checks: Vec<Check>,
}
impl Trace {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1 || !(1..=60 * 60 * 60 * 24).contains(&self.ticks) {
            return Err("expected version 1 and a duration of 1 tick to 24 hours");
        }
        let end = u64::from(self.ticks) * SAMPLES_PER_TICK;
        if self.events.iter().any(|e| e.sample > end)
            || self
                .events
                .windows(2)
                .any(|pair| pair[0].sample > pair[1].sample)
        {
            return Err("events must be sorted and within the replay");
        }
        if self.checks.iter().any(|c| {
            c.tick > self.ticks.into()
                || c.expect.is_empty()
                || !c.tolerance.is_finite()
                || c.tolerance < 0.
        }) || self.checks.windows(2).any(|p| p[0].tick > p[1].tick)
        {
            return Err(
                "expected sorted, nonempty checks with nonnegative tolerance within the replay",
            );
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub trace: Trace,
    #[serde(default)]
    pub offscreen: bool,
    pub capture: Option<String>,
    pub capture_frame: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Tools>,
}

/// Optional binary prefix to the JSON test result. Followed by a little-endian
/// u64 payload length and a portable initialized frame. Used only on opt-in.
pub const FRAME_STREAM_MAGIC: &[u8; 8] = b"RLYPIC01";

/// Optional test-host instrumentation. Never part of a gameplay input trace.
#[derive(Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Tools {
    pub profile_dir: Option<std::path::PathBuf>,
    pub capacity: usize,
    pub snapshot: Option<usize>,
    /// Transfer the picture directly to the owning CLI over stdout so preview
    /// inspection alone never has to create a binary RAM dump on disk.
    pub frame_stream: bool,
    pub split_passes: bool,
    pub debug_view: u32,
    pub hdr: crate::host::HdrMode,
    pub exposure_ev: f32,
    pub headroom: Option<f32>,
    pub pfm: Option<String>,
    pub metal_trace: Option<String>,
}

fn same(left: &Value, right: &Value, tolerance: f64) -> bool {
    if left == right {
        return true;
    }
    if !(left.is_f64() || right.is_f64()) {
        return false;
    }
    match (left.as_f64(), right.as_f64()) {
        (Some(a), Some(b)) => (a - b).abs() <= tolerance,
        _ => false,
    }
}

struct Driver<'a, G, F> {
    app: Runtime<G>,
    inspect: F,
    trace: &'a Trace,
    events: Vec<Input>,
    next_event: usize,
    next_check: usize,
    tick: u64,
    failure: Option<Value>,
}

impl<G: Game, F: Fn(&Runtime<G>) -> Value> Application for Driver<'_, G, F> {
    fn set_presenting(&mut self, present: bool) {
        self.app.set_presenting(present);
    }
    fn update(&mut self, now: u64, _native: &[Input]) -> Flow {
        self.tick = ns_to_samples(now) / SAMPLES_PER_TICK;
        let first = self.next_event;
        while self
            .events
            .get(self.next_event)
            .is_some_and(|e| e.time_ns <= now)
        {
            self.next_event += 1;
        }
        let flow = self.app.update(now, &self.events[first..self.next_event]);
        if flow != Flow::Present {
            self.failure = Some(
                json!({"tick":self.tick,"reason":"unexpected game exit","flow":format!("{flow:?}")}),
            );
            return Flow::Stop;
        }
        while let Some(check) = self
            .trace
            .checks
            .get(self.next_check)
            .filter(|c| c.tick == self.tick)
        {
            let state = (self.inspect)(&self.app);
            for (field, expected) in &check.expect {
                let actual = state.get(field);
                if !actual.is_some_and(|v| same(v, expected, check.tolerance)) {
                    self.failure = Some(
                        json!({"tick":self.tick,"sample":self.tick*SAMPLES_PER_TICK,
                        "field":field,"expected":expected,"actual":actual,"missing":actual.is_none()}),
                    );
                    return Flow::Stop;
                }
            }
            self.next_check += 1;
        }
        Flow::Present
    }
    fn end_sample(&self) -> Option<u64> {
        Some(u64::from(self.trace.ticks) * SAMPLES_PER_TICK)
    }
    fn picture(&self) -> Picture<'_> {
        self.app.picture()
    }
}

/// The factory receives the replay seed and a headless flag. It may allocate
/// graphics only when the second argument is false.
pub fn play<G: Game>(
    request: Request,
    create: impl FnOnce(u64, bool) -> (Runtime<G>, AudioRenderer),
    inspect: impl Fn(&Runtime<G>) -> Value,
) -> Result<Value, String> {
    play_to(request, create, inspect, None)
}

fn play_to<G: Game>(
    request: Request,
    create: impl FnOnce(u64, bool) -> (Runtime<G>, AudioRenderer),
    inspect: impl Fn(&Runtime<G>) -> Value,
    output: Option<&mut dyn std::io::Write>,
) -> Result<Value, String> {
    use crate::host::FrameSample;
    let tools = request.tools.unwrap_or_default();
    let trace = &request.trace;
    trace.validate()?;
    if request.capture_frame.is_some_and(|f| f > trace.ticks)
        || request.capture_frame.is_some() && request.capture.is_none() && tools.pfm.is_none()
        || !request.offscreen
            && (request.capture.is_some() || tools.pfm.is_some() || tools.metal_trace.is_some())
    {
        return Err("capture needs an offscreen frame within the replay".into());
    }
    let limit = if tools.profile_dir.is_some() {
        tools.capacity.min(trace.ticks as usize + 1)
    } else {
        0
    };
    if tools.profile_dir.is_some() && limit == 0 {
        return Err("profile capacity must be positive".into());
    }
    let (mut app, mut audio) = create(trace.seed, !request.offscreen && limit == 0);
    app.enable_profile(limit, tools.snapshot)?;
    let mut samples = Vec::<FrameSample>::with_capacity(limit);
    let mut driver = Driver {
        app,
        inspect,
        trace,
        events: trace
            .events
            .iter()
            .map(|e| Input::new(samples_to_ns(e.sample), e.action, e.down))
            .collect(),
        next_event: 0,
        next_check: 0,
        tick: 0,
        failure: None,
    };
    let metrics = if request.offscreen {
        #[cfg(all(target_os = "macos", feature = "host"))]
        {
            use crate::host::{run_profiled, Options};
            samples.resize(limit, FrameSample::default());
            let path_c = |s: Option<&str>| {
                s.map(std::ffi::CString::new)
                    .transpose()
                    .map_err(|e| e.to_string())
            };
            let pfm = path_c(tools.pfm.as_deref())?;
            let metal_trace = path_c(tools.metal_trace.as_deref())?;
            let path = request
                .capture
                .map(std::ffi::CString::new)
                .transpose()
                .map_err(|e| e.to_string())?;
            let stats = run_profiled(
                &mut driver,
                &mut audio,
                Options {
                    max_frames: trace.ticks + 1,
                    offscreen: true,
                    capture_path: path.as_deref(),
                    capture_frame: request.capture_frame,
                    split_passes: tools.split_passes,
                    hdr_capture_path: pfm.as_deref(),
                    metal_trace_path: metal_trace.as_deref(),
                    hdr: tools.hdr,
                    debug_view: tools.debug_view,
                    exposure_ev: tools.exposure_ev,
                    hdr_headroom: tools.headroom.unwrap_or(4.),
                    ..Default::default()
                },
                &mut samples,
            );
            if driver.failure.is_some() {
                json!({"backend":"metal-offscreen"})
            } else {
                let s = stats.map_err(|code| format!("offscreen host error {code}"))?;
                samples.truncate(s.profile_count as usize);
                json!({"backend":"metal-offscreen","frames":s.frames,"output_mode":s.output_mode,"headroom":s.headroom,"peak_linear":s.peak_linear,"audio_frames":s.audio_frames,
                    "gpu_p95_ns":s.gpu_p95_ns,"cpu_p95_ns":s.cpu_p95_ns,"peak_bytes":s.peak_bytes})
            }
        }
        #[cfg(not(all(target_os = "macos", feature = "host")))]
        return Err("offscreen tests require the macOS host feature".into());
    } else {
        let mut pcm = [0f32; SAMPLES_PER_TICK as usize * 2];
        let mut peak = 0f32;
        let mut mixed = 0;
        let mut previous = 0;
        let start = std::time::Instant::now();
        for tick in 0..=trace.ticks {
            let ns = samples_to_ns(u64::from(tick) * SAMPLES_PER_TICK);
            let active = (tick as usize) < limit;
            let wall = if active {
                start.elapsed().as_nanos() as u64
            } else {
                0
            };
            if driver.update(ns, &[]) != Flow::Present {
                break;
            }
            if active {
                let cpu_ns = (start.elapsed().as_nanos() as u64).saturating_sub(wall);
                let picture = driver.app.picture();
                let (w, h) = picture
                    .overlay
                    .map_or((0, 0), |t| (t.bounds().w, t.bounds().h));
                #[cfg(feature = "3d")]
                let vertices = picture.world.map_or(0, |(_, v)| v.len() as u64);
                #[cfg(not(feature = "3d"))]
                let vertices = 0;
                samples.push(FrameSample {
                    start_ns: wall,
                    interval_ns: if tick == 0 { 0 } else { wall - previous },
                    cpu_ns,
                    update_ns: cpu_ns,
                    render_width: w as u64,
                    render_height: h as u64,
                    vertices,
                    process_bytes: crate::memory::MemorySample::current()
                        .map_or(0, |s| s.footprint as u64),
                    ..Default::default()
                });
                previous = wall;
            }
            if tick == trace.ticks {
                break;
            }
            let timer = crate::diagnostics::Timer::start(active);
            audio.mix(&mut pcm, ns);
            if active {
                let duration = timer.elapsed_ns();
                let last = samples.last_mut().unwrap();
                last.audio_ns = duration;
                last.audio_max_ns = duration;
                last.audio_calls = 1;
                last.audio_frames = SAMPLES_PER_TICK;
            }
            for x in pcm {
                if !x.is_finite() {
                    return Err(format!("non-finite audio at tick {tick}"));
                }
                peak = peak.max(x.abs());
            }
            mixed += SAMPLES_PER_TICK;
        }
        json!({"backend":"virtual","frames":driver.tick+1,"audio_frames":mixed,"peak":peak})
    };
    let complete = driver.tick == u64::from(trace.ticks)
        && driver.next_check == trace.checks.len()
        && driver.next_event == trace.events.len()
        && driver.failure.is_none();
    let state = (driver.inspect)(&driver.app);
    let underruns = driver.app.audio.underrun_frames();
    if let Some(root) = tools.profile_dir.filter(|_| complete) {
        use crate::diagnostics::Profile;
        let (details, capture) = driver.app.take_profile();
        let mut profile = Profile::new(
            "Rust game",
            if request.offscreen {
                "metal-offscreen"
            } else {
                "virtual"
            },
            samples,
        );
        profile.total_frames = driver.tick + 1;
        profile.output = match metrics["output_mode"].as_u64() {
            Some(0) => "sdr",
            Some(1) => "edr",
            Some(2) => "offscreen-float",
            _ => "virtual",
        }
        .into();
        profile.output_headroom = metrics["headroom"].as_f64().map(|s| s as f32);
        profile.process_peak_bytes = metrics["peak_bytes"].as_u64().unwrap_or(0);
        profile.exposure_ev = tools.exposure_ev;
        profile.inspection_frame = capture.as_ref().map(|c| c.index);
        profile.gpu_split = request.offscreen && tools.split_passes;
        profile.details = details;
        profile.audio_underruns = underruns;
        profile.markers = driver.app.game.take_markers();
        profile.markers.retain(|m| (m.frame as usize) < limit);
        profile.mode = if profile.samples.iter().any(|s| s.vertices > 0) {
            "3d"
        } else {
            "2d"
        }
        .into();
        profile.audio = "sdk".into();
        profile.normalize_origin();
        profile.validate()?;
        let json = std::fs::File::create(root.join("profile.json")).map_err(|e| e.to_string())?;
        let mut writer = std::io::BufWriter::new(json);
        serde_json::to_writer(&mut writer, &profile).map_err(|e| e.to_string())?;
        std::io::Write::flush(&mut writer).map_err(|e| e.to_string())?;
        if let Some(frame) = capture {
            let packet = frame.encode()?;
            if tools.frame_stream {
                let writer = output.ok_or("frame stream requires the test command")?;
                writer
                    .write_all(FRAME_STREAM_MAGIC)
                    .and_then(|_| writer.write_all(&(packet.len() as u64).to_le_bytes()))
                    .and_then(|_| writer.write_all(&packet))
                    .map_err(|e| e.to_string())?;
            } else {
                crate::storage::replace_file(&root.join("frame.ram"), &packet)
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(
        json!({"passed":complete && underruns==0,"complete":complete,"engine":env!("CARGO_PKG_VERSION"),
        "seed":trace.seed,"ticks":driver.tick,"simulation_ticks":driver.app.tick_count(),
        "checks":driver.next_check,"checks_expected":trace.checks.len(),"state":state,
        "metrics":metrics,"failure":driver.failure,"music_underrun_frames":underruns}),
    )
}

/// Read one JSON request on stdin and return a single structured test result.
pub fn command<G: Game>(
    create: impl FnOnce(u64, bool) -> (Runtime<G>, AudioRenderer),
    inspect: impl Fn(&Runtime<G>) -> Value,
) -> std::process::ExitCode {
    let result = serde_json::from_reader(std::io::stdin().lock())
        .map_err(|e| e.to_string())
        .and_then(|req| play_to(req, create, inspect, Some(&mut std::io::stdout())))
        .unwrap_or_else(|error| json!({"passed":false,"error":error}));
    println!("{result}");
    if result["passed"] == true {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::{AudioControl, Mixer, Profile},
        runtime::Tick,
        world::World,
    };

    struct Probe {
        seed: u64,
        sample: u64,
        lane: bool,
    }
    impl Game for Probe {
        fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
            if let Some(e) = t.events.last() {
                self.sample = e.sample;
            }
            self.lane = t.buttons.held(Action::Lane2);
            Flow::Present
        }
    }
    fn verify(trace: Value) -> Value {
        let request = serde_json::from_value(json!({"trace":trace})).unwrap();
        play(request, |seed,headless|{
            assert!(headless);
            Runtime::new(Probe{seed,sample:0,lane:false},World::default(),Mixer::new(Profile::Basic),None)
        },|app|json!({"seed":app.game.seed,"sample":app.game.sample,"lane":app.game.lane,"position":0.2999})).unwrap()
    }

    #[test]
    fn subframe_input_and_released_key_are_observable() {
        let result = verify(json!({"version":1,"seed":987,"ticks":3,
            "events":[{"sample":427,"action":"lane2"},{"sample":803,"action":"lane2","down":false}],
            "checks":[{"tick":0,"expect":{"seed":987,"lane":false}},
                {"tick":1,"expect":{"lane":true,"sample":427,"position":0.3},"tolerance":0.001},
                {"tick":2,"expect":{"lane":false,"sample":803}}]}));
        assert_eq!(result["passed"], true);
        assert_eq!(result["metrics"]["audio_frames"], 2400);
    }
    #[test]
    fn missing_state_and_early_exit_fail_at_the_first_tick() {
        let result = verify(
            json!({"version":1,"seed":1,"ticks":3,"checks":[{"tick":1,"expect":{"absent":null}},{"tick":2,"expect":{"lane":true}}]}),
        );
        assert_eq!(result["passed"], false);
        assert_eq!(result["failure"]["missing"], true);
        assert_eq!(result["failure"]["tick"], 1);
        let quit = verify(
            json!({"version":1,"seed":1,"ticks":3,"events":[{"sample":800,"action":"quit"}]}),
        );
        assert_eq!(quit["passed"], false);
        assert_eq!(quit["failure"]["tick"], 1);
        assert!(!same(&json!(1), &json!(2), 2.));
    }
    #[test]
    fn trace_rejects_unsorted_or_unreachable_observations() {
        for trace in [
            json!({"events":[{"sample":800,"action":"lane0"},{"sample":3,"action":"lane1"}]}),
            json!({"events":[{"sample":2401,"action":"lane0"}]}),
            json!({"checks":[{"tick":4,"expect":{"x":1}}]}),
            json!({"checks":[{"tick":0,"expect":{}}]}),
        ] {
            let mut value = json!({"version":1,"ticks":3,"seed":1});
            value
                .as_object_mut()
                .unwrap()
                .extend(trace.as_object().unwrap().clone());
            assert!(serde_json::from_value::<Trace>(value)
                .unwrap()
                .validate()
                .is_err());
        }
    }
}
