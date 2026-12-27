#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);

fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--engine-test") {
        return engine::testing::command(
            |_, headless| ui_gallery::create(headless),
            |app| {
                engine::testing::json!({
                    "focus": app.game.focus(),
                    "night": app.game.settings[0],
                    "clouds": app.game.settings[1],
                    "forest": app.game.settings[2],
                    "ripples": app.game.settings[3]
                })
            },
        );
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    if ui_gallery::run().is_ok() {
        return std::process::ExitCode::SUCCESS;
    }
    std::process::ExitCode::FAILURE
}
