//! Silent video on a clock the game owns: song position for a background
//! animation, elapsed time for a cutscene, `time % duration` for a loop.
//! Decoding exists on macOS, Windows, Switch and the web. Elsewhere [`Video::open`]
//! returns `None`, so a game keeps the picture it would draw without a video.
//! On the web the path is a URL and the browser loads it in the background: a
//! missing or unsupported file opens but never produces a picture.
use alloc::vec::Vec;
use core::ffi::CStr;

#[cfg(any(
    target_os = "none",
    all(any(target_os = "macos", windows), feature = "host")
))]
mod native {
    use super::Stats;
    use core::ffi::{c_char, c_void};
    unsafe extern "C" {
        pub fn engine_video_stats(video: *mut c_void, stats: *mut Stats);
        pub fn engine_video_open(path: *const c_char, width: u32, height: u32) -> *mut c_void;
        pub fn engine_video_duration_ns(video: *const c_void) -> u64;
        pub fn engine_video_frame(video: *mut c_void, time_ns: u64, rgba: *mut u8) -> i32;
        pub fn engine_video_close(video: *mut c_void);
    }
}
/// platform/web/host.js decodes with a `<video>` element.
#[cfg(target_family = "wasm")]
mod native {
    use super::Stats;
    use core::ffi::{c_char, c_void};
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        pub fn engine_video_stats(video: *mut c_void, stats: *mut Stats);
        pub fn engine_video_open(path: *const c_char, width: u32, height: u32) -> *mut c_void;
        pub fn engine_video_duration_ns(video: *const c_void) -> u64;
        pub fn engine_video_frame(video: *mut c_void, time_ns: u64, rgba: *mut u8) -> i32;
        pub fn engine_video_close(video: *mut c_void);
    }
}
#[cfg(not(any(
    target_os = "none",
    target_family = "wasm",
    all(any(target_os = "macos", windows), feature = "host")
)))]
mod native {
    use core::ffi::{c_char, c_void};
    pub unsafe fn engine_video_open(_: *const c_char, _: u32, _: u32) -> *mut c_void {
        core::ptr::null_mut()
    }
    pub unsafe fn engine_video_duration_ns(_: *const c_void) -> u64 {
        0
    }
    pub unsafe fn engine_video_frame(_: *mut c_void, _: u64, _: *mut u8) -> i32 {
        -1
    }
    pub unsafe fn engine_video_stats(_: *mut c_void, _: *mut super::Stats) {}
    pub unsafe fn engine_video_close(_: *mut c_void) {}
}

use crate::graphics::{texture_key, Texture};

/// Decoder behind a [`Video`], for on-screen diagnostics.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    decoder: u32,
    /// Smoothed time to produce one picture, away from the game thread.
    pub decode_us: u32,
    pub decoded: u32,
    /// Pictures that were replaced before they could be shown.
    pub skipped: u32,
}
impl Stats {
    pub fn decoder(self) -> &'static str {
        match self.decoder {
            1 => "HW",
            2 => "OS",
            _ => "CPU",
        }
    }
}

pub struct Video {
    raw: core::ptr::NonNull<core::ffi::c_void>,
    pixels: Vec<u32>,
    ready: bool,
    width: u32,
    height: u32,
    key: u64,
    revision: u32,
}
impl Video {
    /// Open a file and scale its frames to `width` by `height`.
    pub fn open(path: &CStr, width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return None;
        }
        let count = width as usize * height as usize;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).ok()?;
        pixels.resize(count, 0);
        // SAFETY: the path is terminated and only borrowed for this call.
        let raw = unsafe { native::engine_video_open(path.as_ptr(), width, height) };
        Some(Self {
            raw: core::ptr::NonNull::new(raw)?,
            pixels,
            ready: false,
            width,
            height,
            key: texture_key(),
            revision: 0,
        })
    }
    /// Zero when the container does not say.
    pub fn duration_ns(&self) -> u64 {
        // SAFETY: raw stays open for the life of self.
        unsafe { native::engine_video_duration_ns(self.raw.as_ptr()) }
    }
    /// The picture last returned by [`Self::frame_at`], ready to draw.
    pub fn texture(&self) -> Option<Texture<'_>> {
        // SAFETY: u32 pixels have no padding and the bytes live with self.
        let bytes = unsafe {
            core::slice::from_raw_parts(self.pixels.as_ptr().cast(), self.pixels.len() * 4)
        };
        self.ready
            .then(|| Texture::new(self.width, self.height, bytes))
            .flatten()
            .map(|texture| texture.keyed(self.key, self.revision).opaque_pixels())
    }
    pub fn stats(&self) -> Stats {
        let mut stats = Stats::default();
        // SAFETY: raw is open and stats has the C layout.
        unsafe { native::engine_video_stats(self.raw.as_ptr(), &mut stats) };
        stats
    }
    /// The picture for `time_ns`, as RGBA pixels in `Canvas` layout. Never waits
    /// for the decoder: a late frame leaves the previous picture in place.
    /// `None` until the first frame arrives and while seeking.
    pub fn frame_at(&mut self, time_ns: u64) -> Option<&[u32]> {
        // SAFETY: the buffer holds the width by height RGBA pixels given to open.
        let result = unsafe {
            native::engine_video_frame(self.raw.as_ptr(), time_ns, self.pixels.as_mut_ptr().cast())
        };
        match result {
            1 => {
                self.ready = true;
                self.revision = self.revision.wrapping_add(1);
            }
            0 => {}
            _ => self.ready = false,
        }
        self.ready.then_some(self.pixels.as_slice())
    }
}
impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: closed exactly once, and no call can overlap an exclusive drop.
        unsafe { native::engine_video_close(self.raw.as_ptr()) }
    }
}
