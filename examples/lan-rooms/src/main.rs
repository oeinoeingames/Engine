#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);
fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("--engine-test") {
        return engine::testing::command(
            |_, headless| lan_rooms::create(headless, true),
            |app| {
                engine::testing::json!({"rooms":app.game.entries().len(),"hosting":app.game.hosting(),
            "peers":app.game.peers(),"replies":app.game.replies})
            },
        );
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    if lan_rooms::run().is_ok() {
        return std::process::ExitCode::SUCCESS;
    }
    std::process::ExitCode::FAILURE
}
