#![no_std]

//! Fixed-capacity audio mixer with a single game-thread producer and audio-thread renderer.

extern crate alloc;

use alloc::alloc::{alloc_zeroed, dealloc, handle_alloc_error, Layout};
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::ptr::NonNull;

pub const SPATIAL_AVAILABLE: bool = cfg!(feature = "spatial");
pub const SAMPLE_RATE: u32 = 48_000;
pub const MUSIC_CAPACITY: usize = 8_192;
pub const EMITTER_CAPACITY: u32 = 16;
/// Clips that can sound or wait to sound at once.
pub const VOICE_CAPACITY: usize = 256;
/// Clips [`AudioControl::load_clip`] can hold, including released ones not yet freed.
pub const CLIP_CAPACITY: usize = 8_192;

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
                loaded: UnsafeCell::new(Loaded::default()),
            },
        }
    }

    /// Registers fully decoded interleaved stereo PCM for the lifetime of the mixer.
    /// Returns None for empty, incomplete, or over-capacity input.
    /// Use [`AudioControl::load_clip`] for clips that change while the game runs.
    pub fn add_clip(&mut self, mut pcm: Vec<f32>) -> Option<ClipId> {
        if !prepare(&mut pcm) {
            return None;
        }
        self.shared.clips.try_reserve(1).ok()?;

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
    /// Allocated mixer state and held PCM, excluding allocator metadata.
    pub fn resident_bytes(&self) -> usize {
        // SAFETY: only this endpoint touches the loaded clips, and changes need &mut.
        let loaded = unsafe { &*self.0.loaded.get() };
        let held = |clips: &Vec<Vec<f32>>| {
            clips.capacity() * size_of::<Vec<f32>>()
                + clips
                    .iter()
                    .map(|samples| samples.capacity() * size_of::<f32>())
                    .sum::<usize>()
        };
        self.0.layout.size()
            + held(&self.0.clips)
            + held(&loaded.clips)
            + loaded.retired.iter().map(|r| held(&r.clips)).sum::<usize>()
    }

    /// Takes interleaved stereo PCM at [`SAMPLE_RATE`] while the mixer runs. The audio
    /// callback neither allocates nor locks for it. Returns None for empty or incomplete
    /// input, or when [`CLIP_CAPACITY`] loaded clips are already held.
    ///
    /// Play it with [`AudioControl::schedule`]; sample 0 means the next audio block.
    /// It stays until [`AudioControl::unload_clips`].
    pub fn load_clip(&mut self, mut pcm: Vec<f32>) -> Option<ClipId> {
        if !prepare(&mut pcm) {
            return None;
        }
        self.reclaim();
        let state = self.0.state.as_ptr();
        let loaded = self.loaded();
        loaded.clips.try_reserve(1).ok()?;
        // SAFETY: the PCM stays in place until the renderer has consumed its release.
        let id = unsafe { engine_audio_load(state, pcm.as_ptr(), pcm.len() / 2) };
        if id == u32::MAX {
            return None;
        }
        loaded.clips.push(pcm);
        Some(ClipId(id))
    }

    /// Releases every clip from [`AudioControl::load_clip`]. Their voices stop at the next
    /// audio block and their ids are refused from now on. Clips from [`Mixer::add_clip`]
    /// are unaffected. The memory is returned by a later call on this endpoint, once the
    /// renderer has seen the release. False means the command queue is full.
    pub fn unload_clips(&mut self) -> bool {
        self.reclaim();
        if self.loaded().retired.try_reserve(1).is_err()
            || !self.send(Command::new(CommandKind::Unload))
        {
            return false;
        }
        let state = self.0.state.as_ptr();
        // SAFETY: plain counters of the shared state.
        let (command, loads) = unsafe {
            (
                engine_audio_command_write(state),
                engine_audio_loaded(state),
            )
        };
        let loaded = self.loaded();
        let clips = core::mem::take(&mut loaded.clips);
        loaded.retired.push_back(Retired {
            command,
            loads,
            clips,
        });
        true
    }

    fn loaded(&mut self) -> &mut Loaded {
        // SAFETY: this is the only endpoint that reaches the cell, borrowed mutably.
        unsafe { &mut *self.0.loaded.get() }
    }

    // Frees released clips that the renderer can no longer be reading.
    fn reclaim(&mut self) {
        let state = self.0.state.as_ptr();
        let loaded = self.loaded();
        while let Some(retired) = loaded.retired.front() {
            // SAFETY: plain counters of the shared state.
            if (unsafe { engine_audio_command_read(state) }.wrapping_sub(retired.command) as i32)
                < 0
            {
                break;
            }
            unsafe { engine_audio_release(state, retired.loads) };
            loaded.retired.pop_front();
        }
    }

    /// Schedules the first clip sample on the given song sample.
    ///
    /// Commands that arrive after their target sample play as soon as possible, so
    /// sample 0 starts on the first frame of the next audio block.
    /// Up to [`VOICE_CAPACITY`] clips sound or wait at once. One more cuts off the one
    /// scheduled longest ago, taking a waiting one only if none is sounding.
    /// While paused nothing sounds: voices hold their place and new ones start on resume.
    /// False means the clip, bus, or a full command queue rejected the request.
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
        self.reclaim();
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

    /// Resets the song clock and stops every pending and sounding clip and the music
    /// stream. Loaded clips stay loaded, and later calls play them as usual.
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
        self.reclaim();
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

fn prepare(pcm: &mut [f32]) -> bool {
    if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
        return false;
    }
    for sample in pcm {
        *sample = finite(*sample).clamp(-1.0, 1.0);
    }
    true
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
    /// Reached only through `AudioControl`. It lives here so that dropping that
    /// endpoint does not free PCM the renderer still reads.
    loaded: UnsafeCell<Loaded>,
}

#[derive(Default)]
struct Loaded {
    clips: Vec<Vec<f32>>,
    retired: VecDeque<Retired>,
}

struct Retired {
    /// The renderer is done with these once it has read this many commands.
    command: u32,
    /// Loads up to here give their slots back.
    loads: u32,
    clips: Vec<Vec<f32>>,
}

// The unique endpoints restrict each Zig writer to the corresponding SPSC role.
// Shared reads in Zig are atomic. Clip data is immutable while the renderer can read it.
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
    Unload = 9,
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
    fn engine_audio_load(state: *mut c_void, pcm: *const f32, frames: usize) -> u32;
    fn engine_audio_loaded(state: *const c_void) -> u32;
    fn engine_audio_release(state: *mut c_void, loads: u32);
    fn engine_audio_command_read(state: *const c_void) -> u32;
    fn engine_audio_command_write(state: *const c_void) -> u32;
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
        fn engine_audio_link_clips(state: *const c_void, out: *mut u32);
        fn engine_audio_link_clip(state: *const c_void, slot: u32, out: *mut usize);
        fn engine_audio_link_set_clip(
            state: *mut c_void,
            slot: u32,
            pcm: *const f32,
            frames: usize,
        );
        fn engine_audio_link_unloaded(state: *const c_void) -> u32;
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
    unsafe extern "C" fn engine_web_audio_clips(state: *const c_void, out: *mut u32) {
        unsafe { engine_audio_link_clips(state, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_clip(state: *const c_void, slot: u32, out: *mut usize) {
        unsafe { engine_audio_link_clip(state, slot, out) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_set_clip(
        state: *mut c_void,
        slot: u32,
        pcm: *const f32,
        frames: usize,
    ) {
        unsafe { engine_audio_link_set_clip(state, slot, pcm, frames) }
    }
    #[no_mangle]
    unsafe extern "C" fn engine_web_audio_unloaded(state: *const c_void) -> u32 {
        unsafe { engine_audio_link_unloaded(state) }
    }
}
