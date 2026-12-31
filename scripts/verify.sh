#!/bin/sh
# Source-level checks. No renderer or audio hardware needed on non-Mac hosts.
set -eu
cd "$(dirname "$0")/.."
mkdir -p .local
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
zig_exe=${ZIG:-zig}
cargo fmt --all -- --check
"$zig_exe" fmt --check runtime/*.zig runtime/audio/*.zig
"$zig_exe" test runtime/core.zig
"$zig_exe" test runtime/audio/mixer.zig -O ReleaseFast
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --locked
cargo clippy --locked -p engine-cli --no-default-features --all-targets -- -D warnings
cargo clippy --locked -p engine-cli --no-default-features --features host --all-targets -- -D warnings
cargo test --locked -p engine-cli --no-default-features --features host
cargo test --locked -p audio --no-default-features
cargo test --locked -p game --no-default-features --features std --lib
cargo test --locked -p engine --no-default-features --features std
cargo run --locked -p signal-run -- --headless
cargo run --locked -p signal-run --features stage,spatial -- --headless
cc -Wall -Wextra -Werror -std=c11 tests/resolution.c -o "$scratch"/resolution
"$scratch"/resolution
cc -Wall -Wextra -Werror -std=gnu11 tests/storage.c platform/switch/storage.c -o "$scratch"/storage
(cd "$scratch" && ./storage)
cc -Wall -Wextra -Werror -std=gnu11 tests/network.c platform/switch/network.c -o "$scratch"/network
"$scratch"/network
python3 -m unittest discover -s tests -v
if [ "$(uname -s)" = Darwin ]; then
    MTL_DEBUG_LAYER=1 MTL_SHADER_VALIDATION=1 platform/macos/test.sh .local/host-proof
    # The renderer that ships on Windows, run on this Mac's GPU.
    cargo test --locked --manifest-path tests/render/Cargo.toml
fi
cargo build --locked --release -p engine-cli
target/release/engine test --project examples/signal-run --headless --record "$scratch"/sdk-trace.json --json
if [ "$(uname -s)" = Darwin ]; then
    target/release/engine replay "$scratch"/sdk-trace.json --project examples/signal-run --offscreen --json
fi
target/release/engine validate --target switch --budget-mib 2048 --json
target/release/engine test --headless --seed 42 --ticks 3600 --json
