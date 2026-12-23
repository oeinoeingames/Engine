# Signal Run

This is a standalone Rust game. The engine supplies 60 Hz ticks, input timestamps, a component store, a sprite canvas, audio mixing and native hosts. The four lanes use D, F, J and K on Mac, or Left, Up, X and A on Switch.

Run from this project directory.

```sh
cargo test --lib
cargo run -- --headless
cargo run -- --offscreen signal.png
cargo run --release
engine build --project . --target macos
engine build --project . --target switch
```

The last two commands use the SDK's engine CLI on PATH. Prepare its Switch toolchain as described in the SDK README before building an NRO. The package needs one binary and a static library with the default Cargo names. Its title comes from package.metadata.relay.title.

Edit src/lib.rs for game rules, drawing, the Switch entry point and tests. Edit src/main.rs for the desktop launcher and headless test driver. A generated project's engine dependency uses an absolute path to this SDK checkout. Update Cargo.toml when moving the SDK.
