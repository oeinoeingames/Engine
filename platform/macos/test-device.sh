#!/bin/sh
set -eu
directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
xcrun clang -mmacosx-version-min=12.0 -fobjc-arc -fblocks -std=gnu11 \
    -DENGINE_DEVICE_TEST=1 -Wall -Wextra -Werror -I"$directory/../../include" \
    "$directory/engine_host.m" "$directory/renderer.m" "$directory/audio.m" \
    "$directory/test_device.m" -o "$scratch/test_device" \
    -framework AppKit -framework QuartzCore -framework Metal -framework CoreVideo \
    -framework CoreAudio -framework AudioToolbox -framework CoreGraphics -framework ImageIO
"$scratch/test_device"
