#!/bin/sh
set -eu

directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
output=${1:-"$scratch"}
mkdir -p "$output"

xcrun clang -mmacosx-version-min=12.0 -fobjc-arc -fblocks -std=gnu11 \
    -Wall -Wextra -Werror -I"$directory/../../include" \
    "$directory/engine_host.m" "$directory/renderer.m" "$directory/quads.m" "$directory/audio.m" \
    "$directory/test_host.m" -o "$scratch/test_host" \
    -framework AppKit -framework QuartzCore -framework Metal -framework CoreVideo -framework GameController \
    -framework CoreAudio -framework AudioToolbox -framework CoreGraphics -framework ImageIO

"$scratch/test_host" "$output"
