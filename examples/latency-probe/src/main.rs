fn main() {
    #[cfg(target_os = "macos")]
    latency_probe::run().expect("macOS device check failed");
    #[cfg(not(target_os = "macos"))]
    eprintln!("Build this hardware probe for macOS or Nintendo Switch.");
}
