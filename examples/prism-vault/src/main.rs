#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);

fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    if std::env::args().nth(1).as_deref() == Some("--engine-test") {
        return engine::testing::command(prism_vault::create_replay, |runtime| {
            runtime.game.observation()
        });
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    match prism_vault::run_native(std::env::args_os().skip(1)) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(error) => eprintln!("{error}"),
    }
    ExitCode::FAILURE
}
