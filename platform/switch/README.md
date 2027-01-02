# Night Relay on Nintendo Switch

See the [build and hardware checklist](../../docs/switch.md) for the complete CLI flow.

The libnx host calls the shared Rust game's `engine_main`. It presents at 1280 × 720 (or the size the game asks for, see below) using deko3d with an optional Cook–Torrance world pass, a depth-map shadow pass, and straight-alpha sRGB UI compositing with nearest sampling. The 48 kHz stereo audout worker clips and converts the game's floating-point PCM to signed 16-bit samples. Input polling runs on its own thread using the same monotonic clock as the application and audio timestamps.

## Handheld and dock resolution

`engine::host::docked()` reports the dock (`None` off Switch). A game picks a size for each mode with `engine::display::DockProfile` and returns it from `render_resolution`:

```rust
fn render_resolution(&self) -> Option<(u32, u32)> {
    self.profile.current() // DockProfile { auto: true, handheld: (960, 540), docked: (1280, 720) }
}
```

With `auto` off the `handheld` size is used in both modes. The host recreates the swapchain when the height changes, up to 1080; the width is always 16:9. The 3D pass stays at 720 or below and is scaled up, while 2D draws at the output size.

## Build

With devkitPro installed, install its `switch-dev` group and ensure `DEVKITPRO` is set. Build the shared game's Switch archive first. Run the following from the repository root.

```sh
scripts/arm64.sh
make -C platform/switch DEVKITPRO="$DEVKITPRO"
make -C platform/switch DEVKITPRO="$DEVKITPRO" PAK="$PWD/dist/game.pak"
```

The default archive is `target/aarch64-unknown-none/release/libgame.a`. Override it with an absolute `GAME_LIB` path when needed. The integrated game's archive can include Zig objects. An independent object can be supplied as `ZIG_OBJ`. The optional `PAK` file is packaged as `romfs:/game.pak`. The game artifact is `platform/switch/night-relay.nro`, with a sibling ELF, linker map and symbol listing.

On Apple silicon, the local launcher provides the same build with the official arm64 Linux image and Apple's Virtualization framework. It downloads and checksums the toolchain layers, vfkit and Alpine boot files into `.local/devkitpro` on the first run. It shares this workspace with a short-lived guest and returns the guest's make status. Toolchain layers take about 650 MiB to download and additional local space to extract. The full toolchain uses Python 3.12 or newer. Paths for `PAK`, `GAME_LIB` and `ZIG_OBJ` must be within this workspace. Relative paths are interpreted from the caller's directory. The guest serial log is `.local/devkitpro/guest.log`.

```sh
platform/switch/build-local.py -j4
platform/switch/build-local.py -j4 PAK=dist/game.pak
platform/switch/build-local.py SMOKE=1
```

Use `CHECK=1` with a game pack to enable automatic playback and produce either `sdmc:/switch/night-relay-2d.json` or `sdmc:/switch/night-relay-3d.json`. Build both with `scripts/package.sh switch`, then launch the two Check builds on the console. The measurement builds leave player scores untouched. To record a normal session, put a single 1 in `sdmc:/switch/night-relay.record` before starting the example. On exit, the host writes `night-relay-2d-input.json` or `night-relay-3d-input.json` beside the marker. See the hardware checklist for replay commands.

A package with WebP textures needs both `ENGINE_WEBP=1 scripts/arm64.sh` and `make WEBP=1`, which links the decoder in `webp.c` with devkitPro's `libwebp`. `engine build --target switch` sets both when the package needs them.

Use `ENGINE_2D_ONLY=1 scripts/arm64.sh` with `FLAT=1` to remove the stage and spatial mixer. Rebuild the full archive before a full link. The world pass scales between 720, 540, 450 and 360 pixels vertically, keeping the 720p UI sharp. Six GPU samples over 28 ms reduce resolution and 120 samples under 16 ms restore one step. A change triggers a 30-frame cooldown.

The smoke target builds `platform/switch/night-relay-smoke.nro` from a C game entry with the same graphics, audio and input host. It draws an atlas-textured triangle with an alpha cutout and environment reflections, composites a translucent UI, requests eight profiling rows, and plays a quiet test tone. It exits after 300 frames or when B is pressed. The native devkitPro command also accepts `SMOKE=1`.

## Controller and lifecycle

| Button | Action |
| --- | --- |
| Left, Up, X, A | The four lanes in that order |
| Plus | Confirm |
| Minus | Pause |
| B | Back |
| ZR | Toggle stage mode |
| ZL | Toggle occluding wall |
| L + R | Quit (not for physical-input games, which get L and R themselves; use HOME) |

The host emits suspend and resume events around focus loss or a system resume notification. It stops the audio thread before delivering suspend and starts a new playback queue after resume. Bundled game saves go to `sdmc:/switch/night-relay.save` using a flushed temporary file. Other game and chart combinations use a hashed slot. The previous save can be recovered from a sibling backup if a replacement is interrupted.

## Rendering

The stage accepts whole repeating textures and per-surface atlas tiles with repeat or clamp addressing. Its sRGB color map carries roughness in alpha, the linear normal map carries metallic in alpha, and the optional sRGB emissive map carries opacity in alpha. An alpha cutoff applies to both stage and shadow rendering.

The renderer reads an optional linear RGBA16Float equirectangular atlas with six roughness levels. A scene without an environment asset uses the built-in lighting gradients. Debug views show albedo, normals, roughness, metallic, UV, depth, shadow visibility, reflection, or emission. Exposure applies to the lit scene before SDR tone mapping. Switch output reports SDR even with an HDR request. The environment asset retains its HDR radiance for lighting, and display headroom is reported as 1.

## Measurements

The host records CPU thread time and GPU timestamp deltas for aggregate percentiles over up to 2,048 recent frames. For frame-by-frame profiling, supply a fixed `EngineSample` array and capacity to the host. Rows report wall-clock frame timing with update, staging, encoding, presentation submission and wait times, plus separate process, heap and explicit deko3d allocation counts. Upload bytes count bytes copied from engine memory, without alignment padding. Vertex counts describe the input world mesh. Draw counts include the shadow, world, optional world upscale and UI draws that are submitted.

GPU totals use deko3d timestamps. Opt-in split-pass profiling puts completion boundaries around the shadow, world and overlay passes, which can affect throughput. The host reads these timestamps after the fence and writes them to their original submission rows. Unavailable timings and disabled passes remain zero. Audio profiling records mix callback times through a bounded lock-free queue and leaves an overrun interval blank. Underflow counts detect an emptied audout software submission queue. Display timing, thermal frame budgets, suspend/resume behavior and input-to-audio latency require hardware measurements.

The smoke target was built with GCC 15.2.0, libnx 4.12.0, deko3d 0.5.0 and UAM 1.1.0 using the [official devkitPro image](https://hub.docker.com/r/devkitpro/devkita64) and [vfkit](https://github.com/crc-org/vfkit).
