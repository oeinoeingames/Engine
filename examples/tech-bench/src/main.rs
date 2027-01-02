//! `suite [filter]`, `frame <2d|3d|gallery|vector> [--count N] [--frames N] [--capture png]`,
//! `play <2d|3d>`. In a browser the page picks the mode.
use tech_bench::{scenes, suite};

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn mode(args: &[String]) -> (scenes::Mode, usize) {
    let mode = match args.get(1).map(String::as_str) {
        Some("3d") => scenes::Mode::Solid,
        Some("gallery") => scenes::Mode::Gallery,
        Some("vector") => scenes::Mode::Vector,
        _ => scenes::Mode::Flat,
    };
    let default = match mode {
        scenes::Mode::Solid => 600,
        _ => 400,
    };
    let count = flag(args, "--count").map_or(default, |v| v.parse().expect("count"));
    (mode, count)
}

fn percentile(mut values: Vec<f64>, p: usize) -> f64 {
    values.sort_by(f64::total_cmp);
    values
        .get((values.len() * p / 100).min(values.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.0)
}

#[cfg(any(target_os = "macos", windows))]
fn frame(args: &[String]) {
    use engine::host::{run_profiled, FrameSample, Options};
    let (mode, count) = mode(args);
    let frames: u32 = flag(args, "--frames").map_or(360, |v| v.parse().expect("frames"));
    let capture = flag(args, "--capture").map(|p| std::ffi::CString::new(p).expect("path"));
    let (mut game, mut audio) = scenes::create(mode, count);
    let mut samples = vec![FrameSample::default(); frames as usize];
    let stats = run_profiled(
        &mut game,
        &mut audio,
        Options {
            max_frames: frames,
            offscreen: true,
            capture_path: capture.as_deref(),
            capture_frame: capture.is_some().then_some(frames - 1),
            ..Default::default()
        },
        &mut samples,
    )
    .expect("host");
    samples.truncate(stats.profile_count as usize);
    let warm = samples.len().min(60);
    let samples = &samples[warm..];
    println!(
        "scene={} count={count} frames={} vertices={} upload_MB={:.2} draws={} size={}x{}",
        args[1],
        samples.len(),
        samples.last().map_or(0, |s| s.vertices),
        samples.last().map_or(0, |s| s.upload_bytes) as f64 / 1e6,
        samples.last().map_or(0, |s| s.draws),
        samples.last().map_or(0, |s| s.render_width),
        samples.last().map_or(0, |s| s.render_height),
    );
    let show = |name: &str, pick: fn(&FrameSample) -> u64| {
        let v: Vec<f64> = samples.iter().map(|s| pick(s) as f64 * 1e-6).collect();
        println!(
            "{name}\tp50 {:.3}\tp95 {:.3}",
            percentile(v.clone(), 50),
            percentile(v, 95)
        );
    };
    show("cpu", |s| s.cpu_ns);
    show("update", |s| s.update_ns);
    show("upload", |s| s.upload_ns);
    show("encode", |s| s.encode_ns);
    show("gpu", |s| s.gpu_ns);
    show("gpu_shadow", |s| s.shadow_ns);
    show("gpu_world", |s| s.world_ns);
    show("gpu_overlay", |s| s.overlay_ns);
    for (name, v) in [
        ("game.tick", game.game.tick_ms.clone()),
        ("game.prepare3d", game.game.prepare_ms.clone()),
        ("game.draw2d", game.game.draw_ms.borrow().clone()),
    ] {
        let v: Vec<f64> = v.into_iter().skip(60).collect();
        println!(
            "{name}\tp50 {:.3}\tp95 {:.3}",
            percentile(v.clone(), 50),
            percentile(v, 95)
        );
    }
}

fn open(mode: scenes::Mode, count: usize) {
    let (mut game, mut audio) = scenes::create(mode, count);
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    engine::host::run(
        &mut game,
        &mut audio,
        engine::host::Options {
            title: c"Tech Bench",
            ..Default::default()
        },
    )
    .expect("host");
}

fn main() {
    let _ = percentile;
    if cfg!(target_family = "wasm") {
        let (mode, count) = match scenes::page_mode() {
            1 => (scenes::Mode::Flat, 400),
            2 => (scenes::Mode::Solid, 600),
            3 => (scenes::Mode::Gallery, 0),
            4 => (scenes::Mode::Vector, 0),
            _ => (scenes::Mode::Suite, 0),
        };
        return open(mode, count);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("suite") => {
            let filter = args.get(1).filter(|a| !a.starts_with("--")).cloned();
            let budget = flag(&args, "--budget").map_or(500.0, |v| v.parse().expect("budget"));
            println!("{}", suite::HEADER);
            for case in suite::cases() {
                let id = format!("{}/{}", case.group, case.name);
                if filter.as_ref().is_none_or(|f| id.contains(f.as_str())) {
                    println!("{}", suite::run(&case, budget, 0.05).line());
                }
            }
        }
        #[cfg(any(target_os = "macos", windows))]
        Some("frame") => frame(&args),
        Some("play") => {
            let (mode, count) = mode(&args);
            open(mode, count);
        }
        _ => eprintln!("usage: tech-bench suite [filter] | frame <2d|3d> | play <2d|3d>"),
    }
}
