fn main() {
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    latency_probe::run().expect("desktop device check failed");
    #[cfg(not(any(target_os = "macos", windows, target_family = "wasm")))]
    eprintln!("Build this hardware probe for macOS, Windows or Nintendo Switch.");
}
