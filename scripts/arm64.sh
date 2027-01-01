#!/bin/sh
# Build Rust's core and alloc with PIC. The distributed aarch64-unknown-none
# standard libraries use static relocations that libnx cannot apply to rodata.
set -eu
cd "$(dirname "$0")/.."
export RUSTUP_AUTO_INSTALL=0
host_root=$(rustc +nightly --print sysroot)
source_file=lib/rustlib/src/rust/library/core/src/lib.rs
if [ ! -f "$host_root/$source_file" ]; then
    cached=$(cat .local/nightly-rustc 2>/dev/null || true)
    if [ ! -x "$cached" ] || [ ! -f "$(dirname "$cached")/../$source_file" ] ||
       [ "$("$cached" -V 2>/dev/null || true)" != "$(rustc +nightly -V)" ]; then
        python3 scripts/local-rust-src.py >&2
    fi
    RUSTC=$(cat .local/nightly-rustc)
    export RUSTC
fi
export CARGO_CACHE_RUSTC_INFO=0
# Retain line and column information for panic diagnostics, without embedding
# the build machine's Cargo registry or rust-src paths in the shipped NRO.
export CARGO_TARGET_AARCH64_UNKNOWN_NONE_RUSTFLAGS="-C relocation-model=pic -C target-cpu=cortex-a57 -Zlocation-detail=line,column"
if [ -n "${ENGINE_MANIFEST:-}" ]; then
    exec cargo +nightly build -Zbuild-std=core,alloc --release --lib \
        --manifest-path "$ENGINE_MANIFEST" --target-dir "${ENGINE_TARGET_DIR:?missing output directory}" \
        --target aarch64-unknown-none
fi
features=3d,spatial
if [ "${ENGINE_2D_ONLY:-0}" = 1 ]; then features=""; fi
# Needs the host decoder, so link with make WEBP=1.
if [ "${ENGINE_WEBP:-0}" = 1 ]; then features="$features,webp-host"; fi
cargo +nightly build --locked -Zbuild-std=core,alloc --release --target-dir target -p game --target aarch64-unknown-none --no-default-features --features "$features"
