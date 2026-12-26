#!/bin/sh
# Create the playable game, stage, minimal 2D build and SDK examples.
set -eu
cd "$(dirname "$0")/.."
case "${1:-macos}" in
    macos|switch) hosts="${1:-macos}" ;;
    all) hosts="macos switch" ;;
    *) echo "usage: scripts/package.sh [macos|switch|all]" >&2; exit 2 ;;
esac
cargo build --release -p engine-cli --locked
package_game() { target/release/engine build --json --target "$host" "$@"; }
for host in $hosts; do
    # Build the full static library last for the shared ARM64 test vector.
    package_game --only-2d --out dist/lean
    package_game --out dist
    package_game --render 3d --audio spatial --out dist/stage
    if [ "$host" = switch ]; then
        package_game --hardware-check --out dist/check-2d
        package_game --render 3d --audio spatial --hardware-check --out dist/check-3d
    fi
    package_game --project examples/orrery --out dist/orrery
    for sample in signal-run latency-probe lan-rooms observatory alpine ui-gallery; do
        package_game --project "examples/$sample" --out dist/sdk
    done
    if [ "$host" = macos ]; then
        for sample in lantern-trail prism-vault; do
            package_game --project "examples/$sample" --out dist/sdk
        done
    fi
    if [ "$host" = switch ]; then
        if [ -z "${DEVKITPRO:-}" ]; then
            platform/switch/build-local.py -j4 SMOKE=1
            platform/switch/build-local.py check-arm64 PAK=dist/game.pak STAGE_PAK=dist/stage/game.pak
            mkdir -p dist/proof
            for mode in 2d 3d; do
                cp "platform/switch/build-arm/captured-$mode.json" "dist/proof/arm-$mode.json"
                target/release/engine replay "dist/proof/arm-$mode.json" --pak dist/game.pak --json > "dist/proof/arm-result-$mode.json"
            done
            python3 tests/arm_results.py dist/proof
        else
            make -C platform/switch -j4 SMOKE=1
        fi
        cp platform/switch/night-relay-smoke.nro dist/
        python3 scripts/inspect_nro.py dist
    fi
done
