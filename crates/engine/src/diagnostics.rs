//! Opt-in, bounded profiling for real games and headless tests.
//! Sampling code belongs on the game thread. Audio statistics are provided by
//! the host, never by running the game profiler inside a device callback.
use crate::host::{FrameSample, Picture};
use alloc::{string::String, vec::Vec};
use serde::{Deserialize, Serialize};
mod allocation;
pub use allocation::{Allocations, TrackedAllocator};
mod frame;
#[cfg(feature = "3d")]
pub use frame::vertex;
pub use frame::FrameCapture;

/// A disabled timer makes no clock calls. Durations are always nanoseconds.
#[derive(Clone, Copy)]
pub struct Timer {
    #[cfg(all(feature = "std", not(target_family = "wasm")))]
    start: Option<std::time::Instant>,
    #[cfg(any(
        all(not(feature = "std"), target_os = "none"),
        all(feature = "host", target_family = "wasm")
    ))]
    start: Option<u64>,
}
#[cfg(all(not(feature = "std"), target_os = "none"))]
pub(crate) fn ticks() -> u64 {
    unsafe extern "C" {
        fn engine_ticks_ns() -> u64;
    }
    // SAFETY: platform monotonic clock, no pointer arguments.
    unsafe { engine_ticks_ns() }
}
#[cfg(all(feature = "host", target_family = "wasm"))]
use crate::web::ticks_ns as ticks;
impl Timer {
    pub fn start(_enabled: bool) -> Self {
        Self {
            #[cfg(all(feature = "std", not(target_family = "wasm")))]
            start: _enabled.then(std::time::Instant::now),
            #[cfg(any(
                all(not(feature = "std"), target_os = "none"),
                all(feature = "host", target_family = "wasm")
            ))]
            start: _enabled.then(ticks),
        }
    }
    pub fn elapsed_ns(self) -> u64 {
        #[cfg(all(feature = "std", not(target_family = "wasm")))]
        {
            self.start
                .map_or(0, |start| start.elapsed().as_nanos() as u64)
        }
        #[cfg(any(
            all(not(feature = "std"), target_os = "none"),
            all(feature = "host", target_family = "wasm")
        ))]
        {
            self.start.map_or(0, |start| ticks().saturating_sub(start))
        }
        #[cfg(not(any(
            all(feature = "std", not(target_family = "wasm")),
            all(not(feature = "std"), target_os = "none"),
            all(feature = "host", target_family = "wasm")
        )))]
        {
            0
        }
    }
}

/// A bounded set of user-defined CPU regions with offsets relative to update.
/// Static names avoid allocation while recording. Materialize names after play.
pub struct Zones {
    active: bool,
    origin: Timer,
    frame: u32,
    data: Vec<(u32, &'static str, u64, u64)>,
    limit: usize,
    dropped: usize,
}
impl Zones {
    pub fn new(limit: usize) -> Self {
        Self {
            active: limit != 0,
            origin: Timer::start(false),
            frame: 0,
            data: Vec::with_capacity(limit),
            limit,
            dropped: 0,
        }
    }
    pub fn begin_frame(&mut self, frame: u32) {
        self.active = self.limit != 0;
        self.frame = frame;
        self.origin = Timer::start(self.limit != 0);
    }
    pub(crate) fn end_recording(&mut self) {
        self.active = false;
    }
    pub fn measure<T>(&mut self, name: &'static str, body: impl FnOnce() -> T) -> T {
        if !self.active {
            return body();
        }
        if self.data.len() >= self.limit {
            self.dropped += 1;
            return body();
        }
        let t = self.origin.elapsed_ns();
        let value = body();
        self.data.push((
            self.frame,
            name,
            t,
            self.origin.elapsed_ns().saturating_sub(t),
        ));
        value
    }
    pub fn dropped(&self) -> usize {
        self.dropped
    }
    pub fn drain(&mut self) -> Vec<Marker> {
        self.data
            .drain(..)
            .map(|(frame, name, start_ns, duration_ns)| Marker {
                frame,
                name: name.into(),
                start_ns,
                duration_ns,
            })
            .collect()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Marker {
    pub frame: u32,
    pub name: String,
    pub start_ns: u64,
    pub duration_ns: u64,
}
#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Detail {
    pub sample: u64,
    pub tick: u64,
    pub simulation_ns: u64,
    pub stream_ns: u64,
    pub resources_ns: u64,
    pub scene_ns: u64,
    pub ui_ns: u64,
    pub substep_ns: u64,
    pub snapshot_ns: u64,
    pub view_bytes: u64,
    pub scene_bytes: u64,
    pub vertex_bytes: u64,
    pub map_bytes: u64,
    pub environment_bytes: u64,
    pub model_bytes: u64,
    pub audio_bytes: u64,
    pub cache_bytes: u64,
    pub cache_limit: u64,
    pub evictions: u64,
    pub allocations: u64,
    pub allocated_bytes: u64,
    pub freed_bytes: u64,
    pub rust_live_bytes: u64,
    pub ui_commands: u64,
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Profile {
    pub version: u32,
    pub title: String,
    pub platform: String,
    pub backend: String,
    pub build: String,
    pub mode: String,
    pub audio: String,
    pub view: String,
    /// Identity of assets, configuration and deterministic replay input.
    /// Never includes the contents of saves or arbitrary process memory.
    #[serde(default)]
    pub workload: Option<String>,
    #[serde(default)]
    pub exposure_ev: f32,
    #[serde(default)]
    pub hdr: String,
    #[serde(default)]
    pub hdr_headroom: Option<f32>,
    /// Final output mode selected by the native compositor, distinct from the
    /// user's requested HDR policy. None of these imply measured brightness.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub output_headroom: Option<f32>,
    #[serde(default)]
    pub output_switches: u32,
    /// Host peak may include startup and frames beyond the sample capacity.
    #[serde(default)]
    pub process_peak_bytes: u64,
    /// The one-time CPU copy is part of the cost of the selected frame.
    #[serde(default)]
    pub inspection_frame: Option<usize>,
    /// Fingerprint of the optional frame.ram, to prevent cross-run mixups.
    #[serde(default)]
    pub dump_id: Option<String>,
    pub frame_hz: u32,
    pub budget_mib: u32,
    pub gpu_split: bool,
    pub total_frames: u64,
    pub samples: Vec<FrameSample>,
    #[serde(default)]
    pub details: Vec<Detail>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default)]
    pub warmup: u32,
    #[serde(default)]
    pub audio_underruns: u64,
    #[serde(default)]
    pub input_drops: u64,
}
pub const MAX_FRAMES: usize = 100_000;
impl Profile {
    pub fn new(
        title: impl Into<String>,
        backend: impl Into<String>,
        samples: Vec<FrameSample>,
    ) -> Self {
        Self {
            version: 1,
            title: title.into(),
            backend: backend.into(),
            frame_hz: 60,
            total_frames: samples.len() as u64,
            build: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
            .into(),
            platform: if cfg!(target_os = "none") {
                "switch"
            } else if cfg!(target_os = "macos") {
                "macos"
            } else if cfg!(target_os = "windows") {
                "windows"
            } else if cfg!(target_family = "wasm") {
                "web"
            } else {
                "other"
            }
            .into(),
            view: "lit".into(),
            samples,
            ..Self::default()
        }
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1 {
            return Err("unsupported profile version");
        }
        let n = self.samples.len();
        if n == 0
            || n > MAX_FRAMES
            || self.total_frames < n as u64
            || self.warmup as usize >= n
            || !(1..=1000).contains(&self.frame_hz)
        {
            return Err("invalid profile length, warmup or frame rate");
        }
        if !(-16.0..=16.0).contains(&self.exposure_ev)
            || self
                .hdr_headroom
                .is_some_and(|v| !(1.0..=64.0).contains(&v))
            || self
                .output_headroom
                .is_some_and(|h| !h.is_finite() || h < 1.0)
            || self.inspection_frame.is_some_and(|i| i >= n)
        {
            return Err("invalid exposure, headroom or frame selection");
        }
        if !(self.details.is_empty() || self.details.len() == n)
            || self.markers.iter().any(|m| m.frame as usize >= n)
        {
            return Err("profile details or markers do not match frame count");
        }
        if self
            .samples
            .windows(2)
            .any(|r| r[0].start_ns > r[1].start_ns)
        {
            return Err("non-monotonic profile time");
        }
        Ok(())
    }
    pub fn normalize_origin(&mut self) {
        let first = self.samples.first().map_or(0, |s| s.start_ns);
        for sample in &mut self.samples {
            sample.start_ns = sample.start_ns.saturating_sub(first);
        }
    }
}

/// Records per-frame update details without retaining a borrowed native packet.
/// Optional frame readback is one deep copy, performed on the selected frame.
#[derive(Default)]
pub struct Recorder {
    limit: usize,
    select: Option<usize>,
    virtual_clock: bool,
    rows: Vec<Detail>,
    capture: Option<FrameCapture>,
}
impl Recorder {
    pub fn new(
        limit: usize,
        select: Option<usize>,
        virtual_clock: bool,
    ) -> Result<Self, &'static str> {
        if limit > MAX_FRAMES || select.is_some_and(|i| i >= limit) {
            return Err("invalid profiler capacity or selected frame");
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(limit)
            .map_err(|_| "profiler allocation failed")?;
        Ok(Self {
            limit,
            select,
            virtual_clock,
            rows,
            capture: None,
        })
    }
    pub(crate) fn frame_index(&self) -> u32 {
        self.rows.len() as u32
    }
    pub fn enabled(&self) -> bool {
        self.rows.len() < self.limit
    }
    pub fn substep(&self, now_ns: u64) -> bool {
        self.virtual_clock
            && !crate::time::ns_to_samples(now_ns).is_multiple_of(crate::time::SAMPLES_PER_TICK)
    }
    pub fn add_substep(&mut self, elapsed: u64) {
        if let Some(d) = self.rows.last_mut() {
            d.substep_ns += elapsed;
        }
    }
    pub fn wants_picture(&self) -> bool {
        self.select == Some(self.rows.len())
    }
    pub fn record(&mut self, mut detail: Detail, picture: Option<Picture<'_>>) {
        if !self.enabled() {
            return;
        }
        if self.wants_picture() {
            if let Some(picture) = picture {
                let t = Timer::start(true);
                self.capture = Some(FrameCapture::new(self.rows.len(), detail.sample, picture));
                detail.snapshot_ns = t.elapsed_ns();
            }
        }
        self.rows.push(detail);
    }
    pub fn finish(self) -> (Vec<Detail>, Option<FrameCapture>) {
        (self.rows, self.capture)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regions_are_bounded_and_profiler_rows_align() {
        let mut zones = Zones::new(1);
        zones.begin_frame(0);
        assert_eq!(zones.measure("AI", || 44), 44);
        zones.measure("draw", || ());
        assert_eq!(zones.dropped(), 1);
        let mut p = Profile::new(
            "test",
            "virtual",
            alloc::vec![FrameSample {
                start_ns: 123,
                ..Default::default()
            }],
        );
        p.markers = zones.drain();
        p.normalize_origin();
        assert_eq!(p.samples[0].start_ns, 0);
        assert_eq!(p.markers[0].name, "AI");
        assert!(p.validate().is_ok());
        p.warmup = 1;
        assert!(p.validate().is_err());
        let mut r = Recorder::new(1, Some(0), true).unwrap();
        assert!(r.substep(crate::time::samples_to_ns(127)));
        assert!(!r.substep(crate::time::samples_to_ns(800)));
        r.record(Default::default(), Some(Picture::default()));
        r.record(Default::default(), None);
        let (rows, c) = r.finish();
        assert_eq!(rows.len(), 1);
        assert_eq!(c.unwrap().index, 0);
    }
}
