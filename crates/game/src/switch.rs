//! No Rust std or separate startup object on Switch. libnx owns process lifetime.
use crate::{Config, Content, Render, Session};
use alloc::boxed::Box;
use core::ptr;
use engine::{
    assets::{PackError, ReadAt},
    host::{run_profiled, FrameSample, Options},
    memory::MIB,
};

unsafe extern "C" {
    fn engine_save_select(slot: u64);
    fn engine_save_read(data: *mut u8, capacity: u32) -> i32;
    fn engine_heap_budget() -> u64;
    fn engine_check_mode() -> u32;
    fn engine_overlay_mode() -> u32;
    fn engine_record_mode() -> u32;
    fn engine_record_write(data: *const u8, count: u32, stage: u32) -> i32;
    fn engine_capture_frame(stage: u32) -> i32;
    fn engine_capture_write(data: *const u8, count: u32, stage: u32, frame: u32) -> i32;
    fn engine_profile_write(data: *const u8, count: u32, stage: u32) -> i32;
    fn engine_metrics_write(data: *const u8, count: u32, stage: u32) -> i32;
    fn engine_switch_timing(
        span: *mut u64,
        p95: *mut u64,
        p99: *mut u64,
        mean: *mut u64,
        max: *mut u64,
    );
    fn engine_peak_heap_bytes() -> u64;
    fn engine_min_render_height() -> u32;
    fn engine_ticks_ns() -> u64;
    fn engine_asset_at(offset: u64, data: *mut u8, n: u32) -> i32;
    fn engine_asset_read(data: *mut u8, capacity: u32) -> i32;
}
fn main_loop() -> Result<(), i32> {
    // Query file size before allocating, including when launched as a low-memory applet.
    let mut available = unsafe { engine_heap_budget() } as usize;
    if available == 0 {
        available = 256 * MIB
    }
    let size = unsafe { engine_asset_read(ptr::null_mut(), 0) };
    if size < 0 {
        return Err(10);
    }
    struct RomFs;
    impl ReadAt for RomFs {
        fn read_exact_at(&mut self, offset: usize, dst: &mut [u8]) -> Result<(), PackError> {
            let n = dst.len().try_into().map_err(|_| PackError::Size)?;
            if unsafe { engine_asset_at(offset as u64, dst.as_mut_ptr(), n) } != 0 {
                return Err(PackError::Io);
            }
            Ok(())
        }
    }
    let mut stream;
    let mut content = if size == 0 {
        Content::demo()
    } else {
        stream = crate::StreamedProject::open(RomFs, size as usize, available).map_err(|_| 11)?;
        stream.content().map_err(|_| 13)?
    };
    content.config.budget_mib = content.config.budget_mib.min((available / MIB) as u32);
    let Config {
        render, budget_mib, ..
    } = content.config;
    let check = unsafe { engine_check_mode() != 0 };
    let store = if check {
        None
    } else {
        Some(engine::storage::Storage::open(&content.storage_name(), 1024 * 1024).map_err(|_| 14)?)
    };
    let mut save = [0; 512];
    let n = if check {
        0
    } else {
        // Configure before the host starts. Only the game thread touches saves.
        unsafe {
            engine_save_select(content.save_slot());
        }
        if let Some(data) = store.as_ref().and_then(|s| s.get("score")) {
            if data.len() > save.len() {
                return Err(14);
            }
            save[..data.len()].copy_from_slice(data);
            data.len() as i32
        } else if store.as_ref().is_some_and(|s| s.generation() > 0) {
            // A removed key must not be resurrected from a legacy save.
            0
        } else {
            // Keep pre-Storage saves readable without rewriting them at launch.
            unsafe { engine_save_read(save.as_mut_ptr(), save.len() as u32) }
        }
    };
    if !(0..=save.len() as i32).contains(&n) {
        return Err(14);
    }
    let trace = check.then(|| {
        let mut trace = crate::perfect(&content, 42);
        if render == Render::Stage {
            let toggle = crate::Event {
                sample: trace.duration / 2,
                action: crate::Button::ToggleWall,
            };
            let index = trace.events.partition_point(|e| e.sample < toggle.sample);
            trace.events.insert(index, toggle);
        }
        trace
    });
    let workload = check.then(|| content.workload_id(trace.as_ref()));
    let profile = content.config.audio;
    let display = content.config.display.clone();
    let title = content.config.title.clone();
    let (mut session, mut audio) =
        Session::new(content, &save[..n as usize], 42, trace, true).map_err(|_| 15)?;
    // Present only when the package was built with a video.
    session.set_video(c"romfs:/video.mp4");
    session.set_frame_graph(unsafe { engine_overlay_mode() != 0 });
    let record = !check && unsafe { engine_record_mode() != 0 };
    if record {
        // Reserve at most 1 MiB of Game::Event data, plus serialization at exit.
        session.record_limited(42, 65_536);
    }
    if let Some(mut store) = store {
        session.save_writer = Some(Box::new(move |s| {
            let bytes = serde_json::to_vec(s).map_err(|_| "save encoding failed")?;
            store
                .put("score", &bytes)
                .map_err(|_| alloc::string::String::from("SD storage write failed"))
        }));
    }
    let options = Options {
        title: c"Night Relay",
        debug_view: display.view_id().unwrap_or(0),
        hdr: display.hdr,
        exposure_ev: display.exposure_ev,
        audio_frames: if profile == crate::Audio::Rhythm {
            240
        } else {
            480
        },
        ..Default::default()
    };
    let stage = u32::from(render == Render::Stage);
    let selected = if check {
        match unsafe { engine_capture_frame(stage) } {
            -1 => None,
            n @ 0..=4095 => Some(n as usize),
            _ => return Err(24),
        }
    } else {
        None
    };
    let count = if check { 4096 } else { 0 };
    let mut samples = alloc::vec![FrameSample::default();count];
    if check {
        session
            .enable_profile(count, selected, false)
            .map_err(|_| 16)?;
    }
    let start = unsafe { engine_ticks_ns() };
    let result = run_profiled(&mut session, &mut audio, options, &mut samples);
    let elapsed = unsafe { engine_ticks_ns() }.saturating_sub(start);
    if check {
        let s = result.unwrap_or_default();
        let complete = session.is_finished()
            && session.checks_run() == 1
            && session.failure.is_none()
            && session.save_error.is_none()
            && result.is_ok();
        let (mut span, mut frame95, mut frame99, mut mean_queue, mut max_queue) = (0, 0, 0, 0, 0);
        // All measurement producers were stopped before engine_host_run returned.
        unsafe {
            engine_switch_timing(
                &mut span,
                &mut frame95,
                &mut frame99,
                &mut mean_queue,
                &mut max_queue,
            )
        };
        let report = serde_json::json!({
            "version":1,"platform":"switch","mode":render,"profile":profile,
            "chart_id":session.save().chart_id,"state":session.snapshot(),"complete":complete,
            "failure":session.failure,"session_error":session.save_error,"host_error":result.err(),"checks":session.checks_run(),
            "inspection_frame":selected,
            "frames":s.frames,"elapsed_ns":elapsed,"audio_frames":s.audio_frames,
            "fps_including_setup":s.frames as f64*1.0e9/elapsed.max(1) as f64,
            "fps":if span>0 {s.frames.saturating_sub(1) as f64 * 1e9/span as f64}else{0.0},
            "frame_span_ns":span, "frame_p95_ns":frame95, "frame_p99_ns":frame99,
            "mean_queue_ns":mean_queue,"max_queue_ns":max_queue,"audio_block":options.audio_frames,
            "cpu_p95_ns":s.cpu_p95_ns,"cpu_p99_ns":s.cpu_p99_ns,
            "min_render_height":unsafe { engine_min_render_height() },
            "gpu_p95_ns":s.gpu_p95_ns,"gpu_p99_ns":s.gpu_p99_ns,
            "heap_peak_bytes":unsafe {engine_peak_heap_bytes()},"budget_mib":budget_mib,
            "heap_limit_bytes":available,"peak_bytes":s.peak_bytes,"gpu_bytes":s.gpu_bytes,
            "device_underruns":s.underruns,"music_underruns":session.audio_underruns(),
            "input_drops":s.input_drops,"rejected_commands":session.rejected_commands(),
        });
        let data = serde_json::to_vec(&report).map_err(|_| 16)?;
        if unsafe {
            engine_metrics_write(
                data.as_ptr(),
                data.len() as u32,
                u32::from(render == Render::Stage),
            )
        } != 0
        {
            return Err(17);
        }
        if s.profile_count > 0 {
            samples.truncate(s.profile_count as usize);
            let (mut details, capture) = session.take_profile();
            details.truncate(samples.len());
            let mut frames = engine::diagnostics::Profile::new(title, "deko3d", samples);
            frames.total_frames = s.frames;
            frames.mode = if render == Render::Stage { "3d" } else { "2d" }.into();
            frames.audio = match profile {
                crate::Audio::Rhythm => "rhythm",
                crate::Audio::Basic => "basic",
                crate::Audio::Spatial => "spatial",
            }
            .into();
            frames.budget_mib = budget_mib;
            frames.details = details;
            frames.gpu_split = true;
            frames.view = display.view;
            frames.exposure_ev = display.exposure_ev;
            frames.hdr = "sdr".into();
            frames.output = "sdr".into();
            frames.output_headroom = Some(1.);
            frames.process_peak_bytes = s.peak_bytes;
            frames.workload = workload;
            frames.input_drops = s.input_drops;
            frames.audio_underruns = s.underruns;
            if let Some(index) = selected {
                // Readback is requested explicitly. Encode and write only after
                // the graphics and audio queues have finished using the frame.
                let capture = capture
                    .filter(|c| c.index == index && index < frames.samples.len())
                    .ok_or(25)?;
                let dump = capture.encode().map_err(|_| 25)?;
                frames.inspection_frame = Some(index);
                frames.dump_id = Some(alloc::format!(
                    "{:016x}",
                    engine::assets::fingerprint(&dump)
                ));
                if unsafe {
                    engine_capture_write(dump.as_ptr(), dump.len() as u32, stage, index as u32)
                } != 0
                {
                    return Err(26);
                }
            }
            frames.normalize_origin();
            frames.validate().map_err(|_| 22)?;
            let data = serde_json::to_vec(&frames).map_err(|_| 22)?;
            if unsafe {
                engine_profile_write(
                    data.as_ptr(),
                    data.len() as u32,
                    u32::from(render == Render::Stage),
                )
            } != 0
            {
                return Err(23);
            }
        }
        if !complete {
            return Err(18);
        }
    }
    result?;
    if record {
        let trace = session.take_recording().ok_or(19)?;
        trace.validate(session.save().chart_id).map_err(|_| 19)?;
        let bytes = serde_json::to_vec(&trace).map_err(|_| 19)?;
        if unsafe {
            engine_record_write(
                bytes.as_ptr(),
                bytes.len() as u32,
                u32::from(render == Render::Stage),
            )
        } != 0
        {
            return Err(20);
        }
    }
    Ok(())
}
engine::switch_entry!(main_loop);
