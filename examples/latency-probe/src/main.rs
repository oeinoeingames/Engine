fn main() {
    #[cfg(any(target_os = "macos", windows))]
    latency_probe::run().expect("desktop device check failed");
    #[cfg(not(any(target_os = "macos", windows)))]
    eprintln!("Build this hardware probe for macOS, Windows or Nintendo Switch.");
}
