#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);
fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--engine-test") {
        return engine::testing::command(
            |_, headless| observatory::create(headless),
            |app| {
                let game = &app.game;
                engine::testing::json!({"light":game.light, "speed":game.speed,
                    "paused":game.clock.paused(), "position":game.clock.time(),
                    "hud":game.hud, "angle":game.angle, "clip":game.clip_time(), "flare":game.flare()})
            },
        );
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    if observatory::run().is_ok() {
        return std::process::ExitCode::SUCCESS;
    }
    std::process::ExitCode::FAILURE
}
