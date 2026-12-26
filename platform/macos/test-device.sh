#!/bin/sh
set -eu
directory=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
xcrun clang -mmacosx-version-min=12.0 -fobjc-arc -fblocks -std=gnu11 \
    -DENGINE_DEVICE_TEST=1 -Wall -Wextra -Werror -I"$directory/../../include" \
    "$directory/engine_host.m" "$directory/renderer.m" "$directory/audio.m" \
    "$directory/test_device.m" -o "$scratch/test_device" \
    -framework AppKit -framework QuartzCore -framework Metal -framework CoreVideo -framework GameController \
    -framework CoreAudio -framework AudioToolbox -framework CoreGraphics -framework ImageIO
if [ "${1:-}" = "--fullscreen" ]; then
    "$scratch/test_device" fullscreen
else
    "$scratch/test_device"
    "$scratch/test_device" keypad
fi
