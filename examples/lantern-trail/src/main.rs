#[global_allocator]
static ALLOCATOR: engine::diagnostics::TrackedAllocator<std::alloc::System> =
    engine::diagnostics::TrackedAllocator(std::alloc::System);

use engine::storage::Storage;
use lantern_trail::STORAGE_BUDGET;
use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

fn store(directory: Option<&Path>, testing: bool) -> Result<Storage, String> {
    let result = if let Some(dir) = directory {
        Storage::directory(dir, STORAGE_BUDGET)
    } else if testing {
        Storage::memory(STORAGE_BUDGET)
    } else {
        Storage::open("lantern-trail", STORAGE_BUDGET)
    };
    result.map_err(|error| format!("Lantern Trail storage: {error}"))
}

fn main() -> ExitCode {
    match execute() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn execute() -> Result<ExitCode, String> {
    let mut args = std::env::args_os().skip(1);
    let mut directory = std::env::var_os("RELAY_STORAGE_DIR").map(PathBuf::from);
    let mut engine_test = false;
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    let mut desktop = desktop::Launch::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--engine-test") => engine_test = true,
            Some("--storage-dir") => {
                directory = Some(args.next().ok_or("expected storage directory")?.into())
            }
            #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
            Some("--record-actions") => {
                desktop.record = Some(args.next().ok_or("expected recording path")?.into())
            }
            #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
            Some("--play-actions") => {
                desktop.replay = Some(args.next().ok_or("expected trace path")?.into())
            }
            #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
            Some("--capture") => {
                desktop.capture = Some(args.next().ok_or("expected PNG path")?.into())
            }
            #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
            Some("--capture-frame") => {
                desktop.frame = Some(
                    args.next()
                        .and_then(|n| n.to_str()?.parse().ok())
                        .ok_or("expected frame number")?,
                );
            }
            #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
            Some("--background-device") => desktop.background_device = true,
            _ => {
                return Err(format!(
                    "unknown Lantern Trail option {}",
                    arg.to_string_lossy()
                ))
            }
        }
    }
    if engine_test {
        // Verify content and storage up front so file diagnostics reach the CLI.
        let storage = store(directory.as_deref(), true)?;
        let loaded = lantern_trail::create(true, storage)?;
        return Ok(engine::testing::command(
            move |_seed, headless| {
                if headless {
                    loaded
                } else {
                    lantern_trail::create(
                        false,
                        store(directory.as_deref(), true).expect("verified storage"),
                    )
                    .expect("verified content")
                }
            },
            |app| app.game.inspect(),
        ));
    }
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    {
        let storage = store(directory.as_deref(), desktop.replay.is_some())?;
        desktop.run(storage)
    }
    #[cfg(not(any(target_os = "macos", windows, target_family = "wasm")))]
    Err(
        "interactive launch requires macOS or Windows. Use an SDK replay with --engine-test."
            .into(),
    )
}

#[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
mod desktop;
