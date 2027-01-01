# Audio runtime

The Zig 0.17.1 mixer outputs 48 kHz interleaved stereo float PCM. The Rust
`audio` crate owns mixer and clip memory. Cargo builds and links the Zig
archive using `ZIG` or the Zig executable on `PATH`.

Create a `Mixer` and register decoded stereo clips before calling
`split`. Keep the control endpoint on the game thread and move the renderer
to the serialized host audio callback. The game thread decodes and fills the
music ring. The renderer accepts the host's presentation timestamp for each
block and publishes a coherent song sample anchor for input timestamps.

At startup or restart, pause while priming the stream if playback must begin
at song sample zero. A reset discards older music and clips at the next audio
block boundary. Writes for the restarted transport may use any free capacity
before that block. The game thread retries partial writes and calls
`finish_music` after sending the last source frame. Missing frames during a
stream produce silence at their original positions. The audio clock continues
and late source frames are skipped. During pause, audio is silent and the song
sample stays fixed.

The command queue holds 1,024 commands. Up to 256 voices sound or wait at once,
and one more replaces the oldest. There are 32 clips registered before the split
and 8,192 loaded later, released together. The stream buffers 8,192
music frames. The control endpoint reports backpressure when a queue is full.
Commands present at callback entry can schedule clips on individual samples
within the block. Late clip commands start at the first available sample.

Music and effects have independent linear gain and stereo balance. In the
spatial profile, the spatial bus also applies distance attenuation,
listener-relative balance, and an occlusion low-pass filter with smoothed
coefficients. The basic and rhythm profiles use a render path with spatial DSP
compiled out. Clipping uses a hard output clamp. The callback performs no
allocation, file access, decoding, or lock acquisition.

In a browser the renderer runs in an AudioWorklet with its own memory. The
`engine_audio_link_*` functions copy new commands and music frames into a second
state there, and copy the consumer cursors and clock anchor back.

```sh
cargo test -p audio --release
zig test runtime/audio/mixer.zig -O ReleaseFast
```

The offline tests check mixer timing, clock anchors, pause and restart, ring
wrap, underrun recovery, spatial attenuation, and filter response. Physical
device latency requires loopback measurements from the native host.
