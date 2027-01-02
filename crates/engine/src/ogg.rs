//! Ogg Opus and Vorbis bytes to 48 kHz stereo float PCM, for Switch games.
//! It uses the FFmpeg that video playback links (see `docs/video.md`), so a
//! build without it, and every other platform, returns `None` from
//! [`Ogg::open`].
//!
//! Short sounds decode in one call with [`decode`]. Read a long one in pieces
//! so a frame is not held up:
//!
//! ```
//! # let bytes: &[u8] = &[];
//! let mut music = Vec::new();
//! if let Some(mut ogg) = engine::ogg::Ogg::open(bytes) {
//!     // Once per tick, until it returns false.
//!     ogg.read_into(&mut music, 48_000);
//! }
//! ```
use alloc::{borrow::Cow, vec::Vec};

#[cfg(target_os = "none")]
mod native {
    use core::ffi::c_void;
    unsafe extern "C" {
        pub fn engine_ogg_open(data: *const u8, length: usize) -> *mut c_void;
        pub fn engine_ogg_read(ogg: *mut c_void, out: *mut f32, frames: usize) -> i64;
        pub fn engine_ogg_close(ogg: *mut c_void);
    }
}
#[cfg(not(target_os = "none"))]
mod native {
    use core::ffi::c_void;
    pub unsafe fn engine_ogg_open(_: *const u8, _: usize) -> *mut c_void {
        core::ptr::null_mut()
    }
    pub unsafe fn engine_ogg_read(_: *mut c_void, _: *mut f32, _: usize) -> i64 {
        -1
    }
    pub unsafe fn engine_ogg_close(_: *mut c_void) {}
}

/// One file being decoded.
pub struct Ogg<'a> {
    raw: core::ptr::NonNull<core::ffi::c_void>,
    /// The decoder points into these bytes. Neither a borrow nor a `Vec`'s
    /// buffer moves when `Ogg` does.
    _data: Cow<'a, [u8]>,
}

impl<'a> Ogg<'a> {
    /// Takes `&[u8]` or `Vec<u8>`. `None` when the bytes are not Ogg Opus or
    /// Vorbis, or this build has no decoder.
    pub fn open(data: impl Into<Cow<'a, [u8]>>) -> Option<Self> {
        let data = data.into();
        // SAFETY: the bytes outlive the decoder, which is closed before them.
        let raw = unsafe { native::engine_ogg_open(data.as_ptr(), data.len()) };
        Some(Self {
            raw: core::ptr::NonNull::new(raw)?,
            _data: data,
        })
    }

    /// Append up to `frames` stereo frames, interleaved left and right. Returns
    /// false once there is nothing more: at the end, or after damaged data or
    /// a failed allocation.
    pub fn read_into(&mut self, pcm: &mut Vec<f32>, frames: usize) -> bool {
        let Some(samples) = frames.checked_mul(2) else {
            return false;
        };
        if pcm.try_reserve(samples).is_err() {
            return false;
        }
        let spare = &mut pcm.spare_capacity_mut()[..samples];
        // SAFETY: spare has room for the given number of stereo frames.
        let read = unsafe {
            native::engine_ogg_read(self.raw.as_ptr(), spare.as_mut_ptr().cast(), frames)
        };
        let Ok(read) = usize::try_from(read) else {
            return false;
        };
        // SAFETY: the decoder initialized that many frames of the spare space.
        unsafe { pcm.set_len(pcm.len() + read * 2) };
        read == frames
    }
}

impl Drop for Ogg<'_> {
    fn drop(&mut self) {
        // SAFETY: closed exactly once.
        unsafe { native::engine_ogg_close(self.raw.as_ptr()) }
    }
}

/// A whole file at once, as interleaved stereo. For key sounds and effects.
pub fn decode(data: &[u8]) -> Option<Vec<f32>> {
    let mut ogg = Ogg::open(data)?;
    let mut pcm = Vec::new();
    while ogg.read_into(&mut pcm, 4096) {}
    (!pcm.is_empty()).then_some(pcm)
}
