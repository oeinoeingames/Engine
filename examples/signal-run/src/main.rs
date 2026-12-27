#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);
use engine::{
    host::{Action, Application, Input},
    time::samples_to_ns,
};
fn main() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|s| s == "--engine-test") {
        return engine::testing::command(
            |_seed, headless| signal_run::create(headless),
            |app| {
                engine::testing::json!({
                    "caught": app.game.score, "missed": app.game.missed, "lane": app.game.lane
                })
            },
        );
    }
    let headless = args.first().is_some_and(|s| s == "--headless");
    let (mut app, mut audio) = signal_run::create(headless);
    if headless {
        let mut output = [0.; 1600];
        for i in 0..=120 {
            let ns = samples_to_ns(i * 800);
            let press = Input::new(ns, Action::Lane1, true);
            app.update(
                ns,
                if i == 65 {
                    std::slice::from_ref(&press)
                } else {
                    &[]
                },
            );
            audio.mix(&mut output, ns);
        }
        println!(
            "{{\"ticks\":{},\"caught\":{},\"missed\":{}}}",
            app.tick_count(),
            app.game.score,
            app.game.missed
        );
        return std::process::ExitCode::SUCCESS;
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    {
        let capture = (args.first().is_some_and(|s| s == "--offscreen")).then(|| {
            std::ffi::CString::new(args.get(1).map_or("signal.png", String::as_str)).unwrap()
        });
        let options = engine::host::Options {
            title: c"Signal Run",
            offscreen: capture.is_some(),
            capture_path: capture.as_deref(),
            max_frames: if capture.is_some() { 51 } else { 0 },
            ..Default::default()
        };
        engine::host::run(&mut app, &mut audio, options).expect("desktop host failed");
        std::process::ExitCode::SUCCESS
    }
    #[cfg(not(any(target_os = "macos", windows, target_family = "wasm")))]
    panic!("Use --headless or build the Switch static library");
}
