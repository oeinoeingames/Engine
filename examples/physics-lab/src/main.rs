#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);

fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    if std::env::args().nth(1).as_deref() == Some("--engine-test") {
        return engine::testing::command(
            |_, headless| physics_lab::create(headless),
            |app| app.game.observation(),
        );
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    if physics_lab::run().is_ok() {
        return ExitCode::SUCCESS;
    }
    ExitCode::FAILURE
}
