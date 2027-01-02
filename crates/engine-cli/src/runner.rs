use crate::{import, parent, write_json, RunArgs};
use anyhow::{bail, ensure, Context, Result};
use engine::{
    audio::AudioRenderer,
    host::{Application, Flow, Picture},
    progress::{load_settings, save_settings},
    time::{samples_to_ns, SAMPLES_PER_TICK},
};
use game::{perfect, Content, Replay, Save, Session};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| path.display().to_string())
}
fn default_save(id: u64) -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Library/Application Support/Night Relay")
        .join(format!("{id:016x}.json"))
}
pub fn execute(
    mut content: Content<'_>,
    mut options: RunArgs,
    test: bool,
    offset_override: Option<i32>,
    video: Option<PathBuf>,
) -> Result<Value> {
    ensure!(
        !options.device || cfg!(all(any(target_os = "macos", windows), feature = "host")),
        "--device requires a Windows or macOS host"
    );
    ensure!(
        !options.device || (test && options.script.is_none()),
        "--device is for engine test with generated live input"
    );
    if options.mute || options.device {
        content.config.volume = 0.;
    }
    if options.capture_frame.is_some()
        && options.capture.is_none()
        && options.display.hdr_capture.is_none()
        && options.profiler.profile.is_none()
    {
        options.capture = Some("capture.png".into());
    }
    if let Some(p) = &options.capture {
        parent(p)?;
    }
    ensure!(options.frames != Some(0), "--frames must be positive");
    let seed = options.seed.unwrap_or(42);
    let headless = !options.device
        && !options.offscreen
        && (test || options.headless || options.wav.is_some() || options.capture.is_some());
    options.display.resolve(&content.config.display, headless)?;
    ensure!(
        options.display.hdr_capture.is_none() || options.offscreen,
        "use --offscreen for HDR file readback"
    );
    ensure!(
        options.capture.is_none() || headless || options.offscreen,
        "use --offscreen for a capture"
    );
    let live_trace = options.device.then(|| perfect(&content, seed));
    let mut script = if options.device {
        None
    } else if let Some(path) = &options.script {
        let mut trace: Replay =
            serde_json::from_slice(&read(path)?).with_context(|| path.display().to_string())?;
        if let (Some(offset), Some(info)) = (offset_override, trace.source.as_mut()) {
            info.offset_samples = offset;
        }
        if options.seed.is_some() {
            trace.seed = seed
        }
        Some(trace)
    } else if test {
        Some(perfect(&content, seed))
    } else if headless || options.offscreen {
        let frames = options
            .frames
            .unwrap_or_else(|| options.capture_frame.map_or(1, |n| n.saturating_add(1)));
        Some(Replay::empty(
            frames.saturating_sub(1) as u64 * SAMPLES_PER_TICK,
            seed,
        ))
    } else {
        None
    };
    let mut truncated = false;
    if let Some(ticks) = options.ticks {
        ensure!(ticks > 0, "--ticks must be positive");
        let r = script
            .as_mut()
            .context("--ticks requires a test, replay or virtual clock")?;
        let n = ticks
            .checked_mul(SAMPLES_PER_TICK)
            .context("tick count overflow")?;
        truncated = n < r.duration;
        r.duration = n;
        r.events.retain(|e| e.sample <= n);
        r.checks.retain(|c| c.sample <= n);
    }
    let expected_checks = script
        .as_ref()
        .or(live_trace.as_ref())
        .map_or(0, |r| r.checks.len());
    let scripted = script.is_some();
    let duration = script.as_ref().map_or(0, |r| r.duration);
    if let Some(frame) = options.capture_frame.filter(|_| scripted) {
        ensure!(
            frame as u64 * SAMPLES_PER_TICK <= duration,
            "capture frame exceeds replay duration"
        );
    }
    if headless {
        ensure!(
            options.frames.is_none() || !test,
            "use --ticks to shorten a virtual test"
        );
    }
    let use_default_store = script.is_none()
        && !options.device
        && options.save.is_none()
        && options.storage_dir.is_none();
    let player_settings = cfg!(all(any(target_os = "macos", windows), feature = "host"))
        && !headless
        && !options.offscreen
        && !options.device
        && !options.hide_ui
        && !scripted;
    let store = if let Some(dir) = &options.storage_dir {
        Some(engine::storage::Storage::directory(dir, 1024 * 1024)?)
    } else if use_default_store {
        Some(engine::storage::Storage::open(
            &content.storage_name(),
            1024 * 1024,
        )?)
    } else {
        None
    };
    let legacy_save = || {
        let slot = content.save_slot();
        default_save(if slot == 0 { content.chart_id() } else { slot })
    };
    let save = options
        .save
        .clone()
        .or_else(|| use_default_store.then(legacy_save));
    let legacy_settings_score =
        (player_settings && options.storage_dir.is_none()).then(legacy_save);
    let saved = match (store.as_ref().and_then(|s| s.get("score")), &save) {
        (Some(bytes), _) => bytes.to_vec(),
        (None, Some(f)) if store.as_ref().is_none_or(|s| s.generation() == 0) && f.exists() => {
            read(f)?
        }
        _ => vec![],
    };
    let chart_id = content.chart_id();
    let title = content.config.title.clone();
    let asset_bytes = content.required_bytes();
    let budget_mib = content.config.budget_mib;
    let adaptive = content.config.adaptive_budget;
    let audio = content.config.audio;
    let recording_seed = script.as_ref().map_or(seed, |r| r.seed);
    let config = content.config.clone();
    let workload = options
        .profiler
        .profile
        .as_ref()
        .map(|_| content.workload_id(script.as_ref().or(live_trace.as_ref())));
    let store = store.map(|store| Rc::new(RefCell::new(store)));
    let settings_store = if player_settings {
        if let Some(store) = &store {
            Some(Rc::clone(store))
        } else {
            // A custom score file does not replace the game's settings store.
            let store = engine::storage::Storage::open(&content.storage_name(), 1024 * 1024)?;
            Some(Rc::new(RefCell::new(store)))
        }
    } else {
        None
    };
    let (mut session, mut renderer) = Session::new(
        content,
        &saved,
        seed,
        script,
        !headless || options.capture.is_some() || options.profiler.profile.is_some(),
    )
    .map_err(anyhow::Error::msg)?;
    session.hide_ui = options.hide_ui;
    if let Some(path) = &video {
        let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
        if !session.set_video(&name) && !headless {
            eprintln!(
                "video unavailable, using the still background: {}",
                path.display()
            );
        }
    }
    if options.record.is_some() {
        session.record(recording_seed);
    }
    if let Some(store) = settings_store {
        let mut preferences = load_settings(&store.borrow()).value;
        session.enable_render_settings(preferences.render_resolution, move |resolution| {
            let mut store = store.borrow_mut();
            // Preserve fallback progress when settings make the first commit.
            if store.generation() == 0 {
                if let Some(path) = legacy_settings_score
                    .as_deref()
                    .filter(|path| path.exists())
                {
                    let bytes = read(path).map_err(|e| e.to_string())?;
                    let score = Save::load(&bytes, chart_id);
                    let data = serde_json::to_vec(&score).map_err(|e| e.to_string())?;
                    store.put("score", &data).map_err(|e| e.to_string())?;
                }
            }
            let mut updated = preferences.clone();
            updated.render_resolution = resolution;
            save_settings(&mut store, &updated).map_err(|e| e.to_string())?;
            preferences = updated;
            Ok(())
        });
    }
    if let Some(store) = store {
        session.save_writer = Some(Box::new(move |s: &Save| {
            let data = serde_json::to_vec(s).map_err(|e| e.to_string())?;
            store
                .borrow_mut()
                .put("score", &data)
                .map_err(|e| e.to_string())
        }));
    } else if let Some(path) = save {
        session.save_writer = Some(Box::new(move |s: &Save| {
            write_json(&path, s).map_err(|e| e.to_string())
        }));
    }
    let mut recording = crate::profile::Run::begin(
        &options,
        &config,
        &mut session,
        headless,
        duration,
        workload,
    )?;
    let start = Instant::now();
    let perf = if headless {
        offline(
            &mut session,
            &mut renderer,
            duration,
            &options,
            &mut recording,
        )
    } else {
        native(
            &mut session,
            &mut renderer,
            &options,
            &title,
            live_trace.as_ref(),
            &mut recording,
        )
    };
    let elapsed = start.elapsed().as_secs_f64();
    if let Some(fail) = &session.failure {
        return Ok(
            json!({"passed":false,"code":"assertion","failure":fail,"state":session.snapshot(),"checks":session.checks_run()}),
        );
    }
    if let Some(e) = &session.save_error {
        bail!("session error: {e}")
    }
    let perf = perf?;
    let profile = recording.finish(&mut session, &perf)?;
    let mut checks = session.checks_run();
    if let Some(trace) = &live_trace {
        for check in &trace.checks {
            if let Err(fail) = session.snapshot().check(*check) {
                return Ok(
                    json!({"passed":false,"code":"device_assertion","failure":fail,"state":session.snapshot(),"metrics":perf}),
                );
            }
            checks += 1;
        }
    }
    let (cache_used, cache_limit, evictions) = session.cache_stats();
    let complete = session.is_finished()
        && (!scripted || session.snapshot().sample >= duration)
        && checks == expected_checks;
    let healthy = ["input_drops", "device_underruns"]
        .iter()
        .all(|name| perf.get(name).and_then(Value::as_u64).unwrap_or(0) == 0)
        && session.rejected_commands() == 0
        && session.audio_underruns() == 0;
    let passed = healthy && (!(scripted || options.device) || complete);
    if let Some(path) = &options.record {
        write_json(
            path,
            &session
                .take_recording()
                .context("input recording exceeded available memory")?,
        )?;
    }
    Ok(
        json!({"passed":passed,"validation_scope":if options.device{"device"}else if truncated{"prefix"}else if scripted{"replay"}else{"live"},
        "checks_expected":expected_checks,
        "engine":env!("CARGO_PKG_VERSION"),"source":session.recording_info(),"seed":recording_seed,"chart_id":chart_id,
        "complete":complete&&!truncated,"state":session.snapshot(),"checks":checks,
        "audio":audio,"music_underrun_frames":session.audio_underruns(),"rejected_commands":session.rejected_commands(),
        "view_bytes":session.view_bytes(),"cache":{"used":cache_used,"limit":cache_limit,"evictions":evictions},"working_set_estimate":asset_bytes,"budget_mib":budget_mib,"adaptive_budget":adaptive,
        "elapsed_seconds":elapsed,"metrics":perf,"profile":profile,"view":options.display.view,"exposure_ev":options.display.ev(),
        "hdr":options.display.hdr_mode(),"hdr_capture":options.display.hdr_capture,"metal_trace":options.display.metal_trace,"capture":options.capture,"wav":options.wav,"record":options.record}),
    )
}

fn offline(
    session: &mut Session<'_>,
    audio: &mut AudioRenderer,
    duration: u64,
    options: &RunArgs,
    recording: &mut crate::profile::Run,
) -> Result<Value> {
    let mut file = if let Some(path) = &options.wav {
        parent(path)?;
        Some(hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 48000,
                bits_per_sample: 32,
                sample_format: hound::SampleFormat::Float,
            },
        )?)
    } else {
        None
    };
    let capture = options
        .capture_frame
        .map_or(duration, |n| n as u64 * SAMPLES_PER_TICK);
    let mut pcm = [0.; 1600];
    let mut t = 0u64;
    let mut peak = 0f32;
    let mut energy = 0f64;
    let mut steps = 0;
    let mut frames_rendered = 0u64;
    let mut previous = 0;
    let origin = Instant::now();
    loop {
        let tick = t.is_multiple_of(SAMPLES_PER_TICK);
        let active = recording.limit != 0;
        let recording_tick = active && tick && recording.samples.len() < recording.limit;
        let ns = if recording_tick {
            origin.elapsed().as_nanos() as u64
        } else {
            0
        };
        let flow = if active {
            session.update(samples_to_ns(t), &[])
        } else {
            session.advance_script(t)
        };
        if flow == Flow::Error {
            break;
        }
        if tick {
            frames_rendered += 1;
        }
        if recording_tick && flow == Flow::Present {
            let cpu_ns = (origin.elapsed().as_nanos() as u64).saturating_sub(ns);
            let picture = session.picture();
            let dims = picture
                .overlay
                .map_or([640, 360], |t| [t.bounds().w as u64, t.bounds().h as u64]);
            #[cfg(feature = "3d")]
            let vertices = picture.world.map_or(0, |(_, v)| v.len() as u64);
            #[cfg(not(feature = "3d"))]
            let vertices = 0;
            let footprint = engine::memory::MemorySample::current().map_or(0, |m| m.footprint);
            recording.samples.push(engine::host::FrameSample {
                start_ns: ns,
                interval_ns: if t == 0 { 0 } else { ns - previous },
                cpu_ns,
                update_ns: cpu_ns,
                process_bytes: footprint as u64,
                vertices,
                render_width: dims[0],
                render_height: dims[1],
                ..Default::default()
            });
            previous = ns;
        }
        if let Some(path) = &options.capture {
            if t == capture {
                if !active {
                    session.draw();
                }
                capture_image(session.picture(), path, &options.display)?;
            }
        }
        if t == duration || session.is_finished() {
            break;
        }
        let next_tick = (t / SAMPLES_PER_TICK + 1) * SAMPLES_PER_TICK;
        let boundary = session
            .next_event_sample()
            .unwrap_or(duration)
            .min(duration)
            .min(next_tick);
        ensure!(boundary > t, "virtual clock stalled at sample {t}");
        let frames = (boundary - t) as usize;
        let pcm = &mut pcm[..frames * 2];
        let sample = if frames_rendered as usize <= recording.limit {
            recording.samples.last_mut()
        } else {
            None
        };
        let timer = engine::diagnostics::Timer::start(sample.is_some());
        audio.mix(pcm, samples_to_ns(t));
        if let Some(s) = sample {
            let ns = timer.elapsed_ns();
            s.audio_ns += ns;
            s.audio_max_ns = s.audio_max_ns.max(ns);
            s.audio_calls += 1;
            s.audio_frames += frames as u64;
        }
        for &sample in pcm.iter() {
            peak = peak.max(sample.abs());
            energy += (sample as f64).powi(2);
            if let Some(out) = &mut file {
                out.write_sample(sample)?;
            }
        }
        t += frames as u64;
        steps += 1;
    }
    if let Some(out) = file {
        out.finalize()?
    }
    Ok(
        json!({"backend":"virtual","frames":frames_rendered,"steps":steps,"audio_frames":t,"peak":peak,"rms":(energy/(2*t).max(1) as f64).sqrt()}),
    )
}

fn capture_image(
    picture: Picture<'_>,
    path: &Path,
    _settings: &crate::display::Settings,
) -> Result<()> {
    #[cfg(feature = "3d")]
    if let Some((scene, vertices)) = picture.world {
        let (w, h) = (640, 360);
        let mut reference = engine::scene::ReferenceRenderer::default();
        let mut pixels = reference
            .render_debug(
                scene,
                vertices,
                w,
                h,
                engine::scene::DebugSettings {
                    maps: picture.surface,
                    environment: picture.environment,
                    view: _settings.debug(),
                    exposure_ev: _settings.ev(),
                },
            )
            .map_err(|e| anyhow::anyhow!("reference render failed: {e:?}"))?
            .to_vec();
        if let Some(overlay) = picture.overlay {
            let bounds = overlay.bounds();
            crate::profile::snapshot::combine(
                &mut pixels,
                w,
                h,
                (bounds.w as u32, bounds.h as u32, overlay.bytes()),
            );
        }
        return import::write_png(path, w, h, &pixels);
    }
    let t = picture.overlay.context("no rendered frame")?;
    import::write_png(path, t.bounds().w as u32, t.bounds().h as u32, t.bytes())
}
#[cfg(all(any(target_os = "macos", windows), feature = "host"))]
fn native(
    session: &mut Session<'_>,
    audio: &mut AudioRenderer,
    o: &RunArgs,
    title: &str,
    live_trace: Option<&Replay>,
    recording: &mut crate::profile::Run,
) -> Result<Value> {
    use engine::host::{run_profiled, Options};
    use std::ffi::CString;
    let name = CString::new(title)?;
    let paths = crate::display::Paths::new(o.capture.as_deref(), &o.display)?;
    let max_frames = o.frames.unwrap_or(0);
    let audio_frames = o.audio_frames.unwrap_or(128);
    ensure!(
        (32..=4096).contains(&audio_frames),
        "audio chunk size must be 32–4096"
    );
    let config = Options {
        title: &name,
        offscreen: o.offscreen,
        background_device: o.device,
        max_frames,
        capture_frame: o
            .capture_frame
            .filter(|_| o.capture.is_some() || o.display.hdr_capture.is_some()),
        split_passes: recording.split(),
        audio_frames,
        ..paths.options(&o.display)
    };
    let stats = if let Some(trace) = live_trace {
        let mut driver = DeviceDriver {
            session,
            trace,
            next: 0,
            start: None,
        };
        run_profiled(&mut driver, audio, config, &mut recording.samples)
    } else {
        run_profiled(session, audio, config, &mut recording.samples)
    }
    .map_err(|code| {
        if cfg!(windows) && o.device && code == -5 {
            anyhow::anyhow!("--device requires a working default WASAPI output")
        } else {
            anyhow::anyhow!("native host failed ({code})")
        }
    })?;
    if o.device {
        ensure!(
            stats.frames > 0 && stats.audio_frames > 0,
            "--device requires both graphics frames and audio callbacks"
        );
    }
    recording.samples.truncate(stats.profile_count as usize);
    #[cfg(windows)]
    let backend = engine::host::windows_backend().unwrap_or(if o.offscreen {
        "windows-software"
    } else {
        "windows"
    });
    #[cfg(target_os = "macos")]
    let backend = if o.offscreen {
        "metal-offscreen"
    } else if o.device {
        "macos-device"
    } else {
        "macos"
    };
    #[cfg(windows)]
    if o.device {
        ensure!(
            matches!(backend, "dx12" | "vulkan"),
            "--device requires a Direct3D 12 or Vulkan graphics device"
        );
    }
    let mut metrics = json!({"backend":backend,"frames":stats.frames,"audio_frames":stats.audio_frames,
        "device_underruns":stats.underruns,"input_drops":stats.input_drops,"cpu_p95_ns":stats.cpu_p95_ns,"cpu_p99_ns":stats.cpu_p99_ns,
        "gpu_p95_ns":stats.gpu_p95_ns,"gpu_p99_ns":stats.gpu_p99_ns,"peak_bytes":stats.peak_bytes,"gpu_bytes":stats.gpu_bytes,"display":crate::display::Paths::stats(&stats)});
    if o.device {
        let silent = std::env::var_os("RELAY_AUDIO").is_some_and(|value| value == "silent");
        metrics["audio_backend"] = json!(match (cfg!(windows), silent) {
            (true, true) => "silent",
            (true, false) => "wasapi",
            _ => "coreaudio",
        });
    }
    Ok(metrics)
}
#[cfg(not(all(any(target_os = "macos", windows), feature = "host")))]
fn native(
    _: &mut Session<'_>,
    _: &mut AudioRenderer,
    _: &RunArgs,
    _: &str,
    _: Option<&Replay>,
    _: &mut crate::profile::Run,
) -> Result<Value> {
    bail!("native mode needs a Windows or macOS host. Use --headless")
}

/// Drive the *live* input API using the native presentation timestamp. Never
/// mutate game state, advance a virtual clock or inject system-wide key events.
#[cfg(all(any(target_os = "macos", windows), feature = "host"))]
struct DeviceDriver<'a, 'b> {
    session: &'a mut Session<'b>,
    trace: &'a Replay,
    next: usize,
    start: Option<u64>,
}
#[cfg(all(any(target_os = "macos", windows), feature = "host"))]
impl Application for DeviceDriver<'_, '_> {
    fn set_presenting(&mut self, present: bool) {
        self.session.set_presenting(present);
    }
    fn update(&mut self, now: u64, events: &[engine::host::Input]) -> Flow {
        use engine::host::{Action, Input};
        let start = *self.start.get_or_insert(now);
        let elapsed = now.saturating_sub(start);
        if elapsed > samples_to_ns(self.trace.duration) + 10_000_000_000 {
            return Flow::Error;
        }
        let mut batch = Vec::with_capacity(events.len() + 4);
        batch.extend_from_slice(events);
        let song_start = self.trace.events[1].sample;
        while let Some(e) = self.trace.events.get(self.next) {
            let (at, action) = if self.next < 2 {
                (start + samples_to_ns(e.sample), Action::Confirm)
            } else {
                let Some(anchor) = self.session.playback() else {
                    break;
                };
                let target = e.sample - song_start;
                if target > anchor.sample_at(now).min(anchor.next_sample) {
                    break;
                }
                let delta = (target as i128 - anchor.sample as i128) * 1_000_000_000;
                let at = (anchor.playback_ns as i128 - (-delta).div_euclid(48000))
                    .clamp(0, now as i128) as u64;
                (
                    at,
                    Action::from_code(e.action.lane().unwrap() as u32).unwrap(),
                )
            };
            if at > now {
                break;
            }
            batch.push(Input::new(at, action, true));
            self.next += 1;
        }
        if self.session.snapshot().screen == game::Screen::Results {
            batch.push(Input::new(now, Action::Quit, true));
        }
        batch.sort_by_key(|e| e.time_ns);
        self.session.update(now, &batch)
    }
    fn picture(&self) -> Picture<'_> {
        self.session.picture()
    }
}
