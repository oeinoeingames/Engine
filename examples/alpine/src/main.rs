#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);
fn main() -> std::process::ExitCode {
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    if std::env::args().nth(1).as_deref() == Some("--capture") {
        let args: Vec<_> = std::env::args().skip(2).collect();
        let [w, h, file] = args.as_slice() else {
            return std::process::ExitCode::FAILURE;
        };
        let (Ok(width), Ok(height), Ok(path)) = (
            w.parse::<u32>(),
            h.parse::<u32>(),
            std::ffi::CString::new(file.as_bytes()),
        ) else {
            return std::process::ExitCode::FAILURE;
        };
        let aspect = width as f32 / height as f32;
        if !(1.45..=2.5).contains(&aspect) || width > 8192 || height > 8192 {
            return std::process::ExitCode::FAILURE;
        }
        let (mut game, mut audio) = alpine::create(false);
        game.game.aspect = aspect;
        let options = engine::host::Options {
            width,
            height,
            max_frames: 2,
            offscreen: true,
            capture_path: Some(&path),
            capture_frame: Some(1),
            ..Default::default()
        };
        return match engine::host::run(&mut game, &mut audio, options) {
            Ok(_) => std::process::ExitCode::SUCCESS,
            Err(code) => {
                eprintln!("capture failed {code}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("--engine-test") {
        return engine::testing::command(
            |_, headless| alpine::create(headless),
            |app| {
                let game = &app.game;
                engine::testing::json!({"aa":app.world.anti_aliasing_override(),"pan":game.pan,"zoom":game.zoom,"paused":game.paused,"time":game.time})
            },
        );
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    if alpine::run().is_ok() {
        return std::process::ExitCode::SUCCESS;
    }
    std::process::ExitCode::FAILURE
}
