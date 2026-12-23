# macOS native host

The Rust entry point calls `engine_host_run` on the main thread. The host compiles with ARC and the macOS 14 SDK or later and targets macOS 12 and later. It links AppKit, QuartzCore, CoreVideo, Metal, CoreAudio, AudioToolbox, CoreGraphics and ImageIO. Metal compiles the embedded shaders at runtime.

The AppKit window uses an `NSView` display link on macOS 14 and later. The Core Video fallback follows the window's screen on older systems. The renderer uploads frame data into three reusable slots, and command completion makes each slot available for reuse. A busy GPU can skip a presentation while the game update still runs. The 2D path renders an sRGB texture with nearest sampling and straight alpha. The 3D path adds a depth-tested Cook–Torrance pass, two point lights, directional shadow depth with 3×3 percentage-closer filtering and tone mapping before the overlay. Cached linear and sRGB textures provide albedo, roughness, normals, metallic, emission and alpha cutouts. Cutouts apply to both the world and directional shadow. An optional prefiltered HDR environment atlas supplies diffuse and specular lighting. The shader supports the ABI debug views from albedo and depth through reflection and emission. [Apple's display-link release notes](https://developer.apple.com/documentation/macos-release-notes/appkit-release-notes-for-macos-14)

| Key | Action |
|---|---|
| D, F, J, K | Lanes 1–4 |
| Return | Confirm |
| Esc | Back |
| Space | Pause |
| Tab | Toggle stage |
| W | Toggle wall |
| Command-Q | Quit |

Core Audio requests 48 kHz interleaved stereo float PCM from the engine. `audio_frames` caps each call to the engine mixer. The output device controls its hardware buffer length. The playback timestamp starts from the audio unit's host timestamp and applies the reported output latency. The host releases held keys and stops the unit when the window is minimized, the app loses focus, or the system sleeps. On resume or an output configuration change, the game receives lifecycle events and the host starts a fresh audio clock. Underrun statistics count observable forward sample-time gaps and invalid output buffers. Physical output delay requires a loopback measurement. [Apple's audio timestamp reference](https://developer.apple.com/documentation/coreaudiotypes/audiotimestamp) and [Audio Unit latency reference](https://developer.apple.com/documentation/audiotoolbox/auaudiounit/latency)

## Capture and HDR

Offscreen mode starts at sample zero and advances at 60 Hz. The host mixes up to 800 samples between frames, splitting at scripted input boundaries and stopping at the exclusive PCM end. The last picture can fall exactly at that boundary. The window and output device stay closed. When a capture is requested, the last frame is read back by default. A zero-based capture frame selects an earlier readback and allows the run to continue.

On a compatible screen, live Auto and On modes opt into extended dynamic range with an `RGBA16Float` Metal layer and extended linear sRGB. The host checks potential headroom to choose the layer format and uses current headroom each frame to map highlights. A display without EDR potential uses sRGB SDR. A compatible screen can report current headroom of 1.0 while still accepting an EDR layer. Offscreen On uses the caller's simulated headroom, or 4.0 when absent. Auto uses SDR offscreen. [Apple's guide to EDR tone mapping](https://developer.apple.com/documentation/metal/performing-your-own-tone-mapping)

The PNG is conventional 8-bit sRGB. Float-target PNG previews clamp pixels to SDR before encoding. A PFM stores bottom-up RGB float32 in little-endian order and retains linear values above 1.0 from HDR renders. An SDR PFM linearizes the quantized sRGB target. Requesting both formats uses one GPU readback. Reported peak linear brightness is measured from captured pixels.

A `.gputrace` path requests a programmatic Metal capture for the session. Launch with `MTL_CAPTURE_ENABLED=1` on macOS 14 or later, or enable `MetalCaptureEnabled` in the application's Info.plist. Failed and unavailable captures report an error. [Apple's programmatic capture guide](https://developer.apple.com/documentation/xcode/capturing-a-metal-workload-programmatically)

## Profiling

Native profiling fills the caller's rows in submission order. Frame interval uses successive wall-clock submission starts. CPU time covers update through queue submission, with GPU or drawable wait recorded separately. Update, upload preparation, command encoding and drawable presentation scheduling are measured as separate CPU zones. Offscreen mixing runs after submission and is measured separately. The first frame that uses a pipeline can include its setup cost.

GPU total comes from completed Metal command buffers. The optional split pass mode records separate command buffers for shadow, world and overlay, and adds their active GPU times and any presentation blit to the frame total. Splitting affects resource load and store behavior. It is useful for attributing GPU work, while the combined pass captures the normal render path. Inactive passes and unavailable timings stay zero. Draw and vertex counts come from submitted geometry and overlay work. Uploaded bytes count CPU-written vertex and texture payloads, including first-use fallbacks.

On-device audio timing measures each engine mixer call through a preallocated, lock-free queue. Calls are attributed by completion time to submitted frame intervals, with any shutdown tail collected in the last recorded frame when it fits. The virtual host measures its mixer calls directly. A full queue reports dropped profile events on shutdown. Frame statistics report p95 and p99 across up to the latest 8,192 submitted frames. Process physical footprint, in-use heap bytes and current Metal allocations are distinct metrics. [Apple's Metal timing reference](https://developer.apple.com/documentation/metal/mtlcommandbuffer/gpustarttime) and [GPU allocation reference](https://developer.apple.com/documentation/metal/mtldevice/currentallocatedsize)

## Native tests

```sh
MTL_DEBUG_LAYER=1 MTL_SHADER_VALIDATION=1 platform/macos/test.sh .local/mac-tools/proof
MTL_CAPTURE_ENABLED=1 ENGINE_MAC_TEST_TRACE=1 platform/macos/test.sh .local/mac-tools/trace-enabled
platform/macos/test-device.sh
```

The virtual tests verify deterministic PNG bytes, straight-alpha blending, combined and divided passes, debug views, atlas addressing, environment yaw and roughness, alpha-cutout shadows, HDR PFM values and telemetry. The separate device test emits zero PCM and uses an inactive transparent window. It checks real callback and drawable timing, layer configuration, synthetic process-local key events and simulated focus transitions. Physical brightness, physical output latency, actual device changes and real sleep still need manual testing.
