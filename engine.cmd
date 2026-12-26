@echo off
rem Keep the caller's directory for engine.toml discovery.
cargo run --release --quiet --locked --manifest-path "%~dp0Cargo.toml" --package engine-cli -- %*
