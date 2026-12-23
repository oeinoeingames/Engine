#!/bin/sh
# The full Mac build includes the asset, profiling, storage and LAN tools.
set -eu
bundle_root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec "$bundle_root/Night Relay.app/Contents/MacOS/engine" "$@"
