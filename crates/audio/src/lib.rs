#![no_std]

//! Fixed-capacity audio mixer with a single game-thread producer and audio-thread renderer.

extern crate alloc;

use alloc::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::ptr::NonNull;

pub const SPATIAL_AVAILABLE: bool = cfg!(feature = "spatial");
pub const SAMPLE_RATE: u32 = 48_000;
pub const MUSIC_CAPACITY: usize = 8_192;
pub const EMITTER_CAPACITY: u32 = 16;

/// Independent spatial sources. Slot zero is also used by set_spatial and
/// schedule with Bus::Spatial. The caller controls the lifetime of each slot.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Emitter(u32);
impl Emitter {
    pub const fn new(index: u32) -> Option<Self> {
        if index < EMITTER_CAPACITY {
            Some(Self(index))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Profile {
    Basic = 0,
    Spatial = 1,
    Rhythm = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Bus {
    Music = 0,
    Effects = 1,
    Spatial = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClipId(u32);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spatial {
    /// Distance in listener-relative game units. Zero gives full gain.
    pub distance: f32,
    /// Listener-relative direction, from left (-1) to right (1).
    pub pan: f32,
    /// Obstruction measured on the game thread, from clear (0) to blocked (1).
    pub occlusion: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Playback {
    /// Song sample scheduled in the first frame of the most recent audio block.
    pub sample: u64,
    /// Host monotonic presentation timestamp of that frame.
    pub playback_ns: u64,
    /// First song sample after the most recent block. Equal to sample while paused.
    pub next_sample: u64,
    pub paused: bool,
    /// Changes when the renderer applies a transport reset.
    pub generation: u32,
}

impl Playback {
    /// Maps a host input timestamp to the song timeline using the current anchor.
    pub fn sample_at(&self, time_ns: u64) -> u64 {
        if self.paused {
            return self.sample;
        }
        let time_delta = i128::from(time_ns) - i128::from(self.playback_ns);
        let sample_delta = (time_delta * i128::from(SAMPLE_RATE)).div_euclid(1_000_000_000);
        (i128::from(self.sample) + sample_delta).clamp(0, i128::from(u64::MAX)) as u64
    }
}

/// Owns a mixer before its game and audio endpoints are moved to their threads.
pub struct Mixer {
    shared: Shared,
}

impl Mixer {
    pub fn new(profile: Profile) -> Self {
        let (size, align) = unsafe { (engine_audio_size(), engine_audio_alignment()) };
        let layout = Layout::from_size_align(size, align).expect("valid audio state layout");
        let Some(state) = NonNull::new(unsafe { alloc_zeroed(layout) }.cast()) else {
            handle_alloc_error(layout);
        };
        unsafe { engine_audio_init(state.as_ptr(), profile as u32) };
        Self {
            shared: Shared {
                state,
                layout,
                clips: Vec::new(),
            },
        }
    }

    /// Registers fully decoded interleaved stereo PCM for the lifetime of the mixer.
    /// Returns None for empty, incomplete, or over-capacity input.
    pub fn add_clip(&mut self, mut pcm: Vec<f32>) -> Option<ClipId> {
        if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
            return None;
        }
        self.shared.clips.try_reserve(1).ok()?;
        for sample in &mut pcm {
            *sample = finite(*sample).clamp(-1.0, 1.0);
        }

        let id = unsafe {
            engine_audio_register(self.shared.state.as_ptr(), pcm.as_ptr(), pcm.len() / 2)
        };
        if id == u32::MAX {
            return None;
        }
        self.shared.clips.push(pcm);
        Some(ClipId(id))
    }

    pub fn split(self) -> (AudioControl, AudioRenderer) {
        let shared = Arc::new(self.shared);
        (AudioControl(Arc::clone(&shared)), AudioRenderer(shared))
    }
}

/// Single producer. Commands are applied in submission order at callback boundaries.
pub struct AudioControl(Arc<Shared>);

impl AudioControl {
    /// Immutable allocated mixer state and loaded PCM, excluding allocator metadata.
    pub fn resident_bytes(&self) -> usize {
        self.0.layout.size()
            + self.0.clips.capacity() * size_of::<Vec<f32>>()
            + self
                .0
                .clips
                .iter()
                .map(|samples| samples.capacity() * size_of::<f32>())
                .sum::<usize>()
    }

    /// Schedules the first clip sample on the given song sample.
    ///
    /// Commands that arrive after their target sample play as soon as possible.
    /// False means the clip, bus, or available command/voice slots rejected the request.
    pub fn schedule(&mut self, clip: ClipId, sample: u64, bus: Bus, gain: f32, pan: f32) -> bool {
        self.send(Command {
            clip: clip.0,
            bus: bus as u32,
            sample,
            gain: volume(gain),
            pan: balance(pan),
            ..Command::new(CommandKind::Schedule)
        })
    }

    /// Writes consecutive music frames from the start of the current song.
    ///
    /// Returns the number of input frames accepted. Retry any remaining frames later.
    /// On starvation the transport advances through silence, and the renderer drops
    /// any subsequently supplied frames whose scheduled time already passed.
    pub fn write_music(&mut self, pcm: &[f32]) -> usize {
        if !pcm.len().is_multiple_of(2) {
            return 0;
        }
        unsafe { engine_audio_write_music(self.0.state.as_ptr(), pcm.as_ptr(), pcm.len() / 2) }
    }

    /// Marks the last accepted music frame as end of stream. Retry if the queue is full.
    pub fn finish_music(&mut self) -> bool {
        self.send(Command::new(CommandKind::FinishMusic))
    }

    pub fn set_spatial(&mut self, spatial: Spatial) -> bool {
        self.set_emitter(Emitter::default(), spatial)
    }

    /// Route this voice through a separate distance, pan and occlusion state.
    pub fn schedule_at(&mut self, emitter: Emitter, clip: ClipId, sample: u64, gain: f32) -> bool {
        self.send(Command {
            value: emitter.0,
            clip: clip.0,
            bus: Bus::Spatial as u32,
            sample,
            gain: volume(gain),
            ..Command::new(CommandKind::Schedule)
        })
    }

    pub fn set_emitter(&mut self, emitter: Emitter, spatial: Spatial) -> bool {
        self.send(Command {
            value: emitter.0,
            distance: finite(spatial.distance).max(0.0),
            pan: balance(spatial.pan),
            occlusion: finite(spatial.occlusion).clamp(0.0, 1.0),
            ..Command::new(CommandKind::SetSpatial)
        })
    }

    pub fn set_bus(&mut self, bus: Bus, gain: f32, pan: f32) -> bool {
        self.send(Command {
            bus: bus as u32,
            gain: volume(gain),
            pan: balance(pan),
            ..Command::new(CommandKind::SetBus)
        })
    }

    pub fn set_volume(&mut self, gain: f32) -> bool {
        self.send(Command {
            gain: volume(gain),
            ..Command::new(CommandKind::SetVolume)
        })
    }

    pub fn set_muted(&mut self, muted: bool) -> bool {
        self.send(Command {
            value: u32::from(muted),
            ..Command::new(CommandKind::SetMuted)
        })
    }

    pub fn set_paused(&mut self, paused: bool) -> bool {
        self.send(Command {
            value: u32::from(paused),
            ..Command::new(CommandKind::SetPaused)
        })
    }

    /// Resets the song clock and clears pending/current clips and the music stream.
    ///
    /// The new stream can accept writes immediately, subject to space in the ring.
    pub fn reset(&mut self) -> bool {
        self.seek(0)
    }

    /// Flush previously scheduled audio and start a fresh generation at an
    /// audible sample offset. Subsequent stream writes begin at that offset.
    pub fn seek(&mut self, sample: u32) -> bool {
        self.send(Command {
            value: sample,
            ..Command::new(CommandKind::Reset)
        })
    }

    /// Returns the most recently published coherent host/sample anchor, if available.
    pub fn playback(&self) -> Option<Playback> {
        let mut state = PlaybackRaw::default();
        let available = unsafe { engine_audio_playback(self.0.state.as_ptr(), &mut state) };
        (available != 0).then_some(Playback {
            sample: state.sample,
            playback_ns: state.playback_ns,
            next_sample: state.next_sample,
            paused: state.paused != 0,
            generation: state.generation,
        })
    }

    /// Cumulative missing music frames during playback since the mixer was created.
    pub fn underrun_frames(&self) -> u64 {
        unsafe { engine_audio_underruns(self.0.state.as_ptr()) }
    }

    fn send(&mut self, command: Command) -> bool {
        unsafe { engine_audio_command(self.0.state.as_ptr(), &command) != 0 }
    }
}

/// Single consumer. Move this to the serialized host audio callback.
pub struct AudioRenderer(Arc<Shared>);

impl AudioRenderer {
    /// Writes complete interleaved stereo frames. An odd trailing sample is cleared.
    pub fn mix(&mut self, pcm: &mut [f32], playback_ns: u64) {
        if !pcm.len().is_multiple_of(2) {
            let last = pcm.len() - 1;
            pcm[last] = 0.0;
        }
        unsafe {
            engine_audio_mix(
                self.0.state.as_ptr(),
                pcm.as_mut_ptr(),
                pcm.len() / 2,
                playback_ns,
            )
        };
    }
}

fn finite(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

fn volume(gain: f32) -> f32 {
    finite(gain).clamp(0.0, 4.0)
}

fn balance(pan: f32) -> f32 {
    finite(pan).clamp(-1.0, 1.0)
}

struct Shared {
    state: NonNull<c_void>,
    layout: Layout,
    clips: Vec<Vec<f32>>,
}

// The unique endpoints restrict each Zig writer to the corresponding SPSC role.
// Shared reads in Zig are atomic. Clip data is immutable after the mixer is split.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe { dealloc(self.state.as_ptr().cast(), self.layout) };
    }
}

#[repr(C)]
struct Command {
    kind: CommandKind,
    clip: u32,
    bus: u32,
    value: u32,
    sample: u64,
    gain: f32,
    pan: f32,
    distance: f32,
    occlusion: f32,
}

#[repr(u32)]
enum CommandKind {
    Schedule = 0,
    FinishMusic = 1,
    SetSpatial = 2,
    SetBus = 3,
    SetVolume = 4,
    SetMuted = 5,
    SetPaused = 6,
    Reset = 7,
}

impl Command {
    fn new(kind: CommandKind) -> Self {
        Self {
            kind,
            clip: 0,
            bus: 0,
            value: 0,
            sample: 0,
            gain: 0.0,
            pan: 0.0,
            distance: 0.0,
            occlusion: 0.0,
        }
    }
}

#[derive(Default)]
#[repr(C)]
struct PlaybackRaw {
    sample: u64,
    playback_ns: u64,
    next_sample: u64,
    paused: u32,
    generation: u32,
}

extern "C" {
    fn engine_audio_size() -> usize;
    fn engine_audio_alignment() -> usize;
    fn engine_audio_init(state: *mut c_void, profile: u32);
    fn engine_audio_register(state: *mut c_void, pcm: *const f32, frames: usize) -> u32;
    fn engine_audio_command(state: *mut c_void, command: *const Command) -> u32;
    fn engine_audio_write_music(state: *mut c_void, pcm: *const f32, frames: usize) -> usize;
    fn engine_audio_playback(state: *mut c_void, out: *mut PlaybackRaw) -> u32;
    fn engine_audio_underruns(state: *mut c_void) -> u64;
    fn engine_audio_mix(state: *mut c_void, pcm: *mut f32, frames: usize, playback_ns: u64);
}

/// Entry points for the browser host, which mixes in an AudioWorklet through a second
/// instance of the module. `state` is the mixer state of `EngineApp::audio`, or a copy
/// of it in the worklet's memory. platform/web/host.js is the only caller.
#[cfg(target_family = "wasm")]
mod web {
    use super::*;

    unsafe extern "C" {
        fn engine_audio_link_cursors(state: *const c_void, out: *mut u32);
        fn engine_audio_link_commands(state: *const c_void, from: u32, out: *mut u8) -> u32;
        fn engine_audio_link_music(state: *const c_void, from: u32, out: *mut u8) -> u32;
        fn engine_audio_link_push(
            state: *mut c_void,
            commands: *const u8,
            command_count: u32,
            frames: *const u8,
            frame_count: u32,
        );
        fn engine_audio_link_status(state: *const c_void, out: *mut u8);
        fn engine_audio_link_accept(state: *mut c_void, status: *const u8);
        fn engine_audio_link_clip(state: *const c_void, id: u32, out: *mut usize) -> u32;
        fn engine_audio_link_set_clip(state: *mut c_void, id: u32, pcm: *const f32);
    }

    // `EngineApp::audio` points at the `AudioRenderer`, which the host only sees as
    // a pointer, so it asks for the mixer state behind it.
    unsafe fn state(renderer: *const AudioRenderer) -> *mut c_void {
        unsafe { &*renderer }.0.state.as_ptr()
    }

    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_state(renderer: *const AudioRenderer) -> *mut c_void {
        unsafe { state(renderer) }
    }
    #[no_mangle]
    extern "C" fn engine_web_audio_size() -> usize {
        unsafe { engine_audio_size() }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_mix(
        state: *mut c_void,
        pcm: *mut f32,
        frames: usize,
        playback_ns: u64,
    ) {
        unsafe { engine_audio_mix(state, pcm, frames, playback_ns) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_cursors(state: *const c_void, out: *mut u32) {
        unsafe { engine_audio_link_cursors(state, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_commands(
        state: *const c_void,
        from: u32,
        out: *mut u8,
    ) -> u32 {
        unsafe { engine_audio_link_commands(state, from, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_music(
        state: *const c_void,
        from: u32,
        out: *mut u8,
    ) -> u32 {
        unsafe { engine_audio_link_music(state, from, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_push(
        state: *mut c_void,
        commands: *const u8,
        command_count: u32,
        frames: *const u8,
        frame_count: u32,
    ) {
        unsafe { engine_audio_link_push(state, commands, command_count, frames, frame_count) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_status(state: *const c_void, out: *mut u8) {
        unsafe { engine_audio_link_status(state, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_accept(state: *mut c_void, status: *const u8) {
        unsafe { engine_audio_link_accept(state, status) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_clip(
        state: *const c_void,
        id: u32,
        out: *mut usize,
    ) -> u32 {
        unsafe { engine_audio_link_clip(state, id, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_set_clip(state: *mut c_void, id: u32, pcm: *const f32) {
        unsafe { engine_audio_link_set_clip(state, id, pcm) }
    }
}
