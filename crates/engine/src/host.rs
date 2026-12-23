//! Native host boundary. The C renderer borrows all frame data synchronously.
//! Audio runs on a separate callback with no reference to the application.
use crate::graphics::Texture;
use core::ffi::CStr;
pub const ABI: u32 = 6;
pub const MAX_INPUTS: usize = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "testing",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[repr(u32)]
pub enum Action {
    Lane0,
    Lane1,
    Lane2,
    Lane3,
    Confirm,
    Back,
    Pause,
    ToggleStage,
    Quit,
    Suspend,
    Resume,
    ToggleWall,
}
impl Action {
    pub fn from_code(code: u32) -> Option<Self> {
        const VALUES: [Action; 12] = [
            Action::Lane0,
            Action::Lane1,
            Action::Lane2,
            Action::Lane3,
            Action::Confirm,
            Action::Back,
            Action::Pause,
            Action::ToggleStage,
            Action::Quit,
            Action::Suspend,
            Action::Resume,
            Action::ToggleWall,
        ];
        VALUES.get(code as usize).copied()
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Input {
    pub time_ns: u64,
    pub code: u32,
    pub pressed: u32,
}
impl Input {
    pub fn new(time_ns: u64, action: Action, pressed: bool) -> Self {
        Self {
            time_ns,
            code: action as u32,
            pressed: u32::from(pressed),
        }
    }
    pub fn action(self) -> Option<Action> {
        Action::from_code(self.code)
    }
}
#[derive(Default)]
pub struct Picture<'a> {
    pub overlay: Option<Texture<'a>>,
    #[cfg(feature = "3d")]
    pub world: Option<(&'a scene::EngineScene, &'a [scene::EngineVertex])>,
    #[cfg(feature = "3d")]
    pub surface: Option<&'a scene::SurfaceMaps>,
    #[cfg(feature = "3d")]
    pub environment: Option<&'a scene::Environment>,
}
impl<'a> Picture<'a> {
    pub fn overlay(texture: Texture<'a>) -> Self {
        Self {
            overlay: Some(texture),
            #[cfg(feature = "3d")]
            world: None,
            #[cfg(feature = "3d")]
            surface: None,
            #[cfg(feature = "3d")]
            environment: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Present,
    Stop,
    Error,
}
pub trait Application {
    /// The native host sets this before each update. Input and audio can
    /// advance without obtaining a drawable or submitting a GPU frame.
    fn set_presenting(&mut self, _present: bool) {}
    fn update(&mut self, now_ns: u64, events: &[Input]) -> Flow;
    /// Next scheduled input on the virtual 48 kHz timeline. The virtual host
    /// splits audio rendering precisely at this boundary.
    fn next_event_sample(&self) -> Option<u64> {
        None
    }
    /// Exclusive end of offline PCM. The terminal picture can be presented
    /// even when the final tick has no remaining audio to mix.
    fn end_sample(&self) -> Option<u64> {
        None
    }
    fn picture(&self) -> Picture<'_>;
}
/// Native display policy. EDR is selected on a capable Mac display. Switch
/// uses the same linear lighting and tone maps it to an SDR display.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HdrMode {
    Sdr = 0,
    #[default]
    Auto = 1,
    On = 2,
}

/// Stable shader view order, also used by both native hosts.
pub const DEBUG_VIEWS: [&str; 11] = [
    "lit",
    "albedo",
    "normal",
    "roughness",
    "metallic",
    "uv",
    "depth",
    "shadow",
    "reflection",
    "emission",
    "occlusion",
];

/// One submitted frame. Times in nanoseconds, independent memory counters
/// in bytes. Absent or unsupported hardware metrics stay zero.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct FrameSample {
    pub start_ns: u64,
    pub interval_ns: u64,
    pub cpu_ns: u64,
    pub wait_ns: u64,
    pub update_ns: u64,
    pub upload_ns: u64,
    pub encode_ns: u64,
    pub present_ns: u64,
    pub audio_ns: u64,
    pub audio_calls: u64,
    pub audio_max_ns: u64,
    pub audio_frames: u64,
    pub gpu_ns: u64,
    pub shadow_ns: u64,
    pub world_ns: u64,
    pub overlay_ns: u64,
    pub process_bytes: u64,
    pub heap_bytes: u64,
    pub gpu_bytes: u64,
    pub upload_bytes: u64,
    pub vertices: u64,
    pub draws: u64,
    pub render_width: u64,
    pub render_height: u64,
}

#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub width: u32,
    pub height: u32,
    pub max_frames: u32,
    pub audio_frames: u32,
    pub title: &'a CStr,
    pub capture_path: Option<&'a CStr>,
    pub offscreen: bool,
    /// Run a real Mac output device and layer without requesting keyboard focus.
    /// Callers are responsible for providing silent samples during device tests.
    pub background_device: bool,
    pub capture_frame: Option<u32>,
    pub hdr: HdrMode,
    pub exposure_ev: f32,
    /// Target headroom for offscreen HDR only.
    pub hdr_headroom: f32,
    /// Native views 0..=10 match scene::DebugView. Additional CPU views
    /// require the reference renderer.
    pub debug_view: u32,
    pub split_passes: bool,
    pub hdr_capture_path: Option<&'a CStr>,
    pub metal_trace_path: Option<&'a CStr>,
}
impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            max_frames: 0,
            audio_frames: 128,
            title: c"Engine",
            capture_path: None,
            offscreen: false,
            background_device: false,
            capture_frame: None,
            hdr: HdrMode::Auto,
            exposure_ev: 0.,
            hdr_headroom: 4.,
            debug_view: 0,
            split_passes: false,
            hdr_capture_path: None,
            metal_trace_path: None,
        }
    }
}
#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct Stats {
    pub frames: u64,
    pub audio_frames: u64,
    pub underruns: u64,
    pub input_drops: u64,
    pub cpu_p95_ns: u64,
    pub cpu_p99_ns: u64,
    pub gpu_p95_ns: u64,
    pub gpu_p99_ns: u64,
    pub peak_bytes: u64,
    pub gpu_bytes: u64,
    pub output_mode: u32,
    pub profile_count: u32,
    pub headroom: f32,
    pub potential_headroom: f32,
    pub peak_linear: f32,
    pub hdr_switches: u32,
}

#[cfg(any(all(feature = "host", target_os = "macos"), target_os = "none"))]
pub use native::{run, run_profiled};
#[cfg(any(all(feature = "host", target_os = "macos"), target_os = "none"))]
mod native {
    use super::*;
    use audio::AudioRenderer;
    use core::{
        ffi::{c_char, c_void},
        ptr, slice,
    };
    #[cfg(feature = "3d")]
    use scene::EngineScene;
    #[cfg(not(feature = "3d"))]
    #[repr(C)]
    struct EngineScene {
        empty: [u64; 34],
    }
    #[cfg(not(feature = "3d"))]
    impl Default for EngineScene {
        fn default() -> Self {
            Self { empty: [0; 34] }
        }
    }

    #[repr(C)]
    struct RawApp {
        abi: u32,
        size: u32,
        game: *mut c_void,
        audio: *mut c_void,
        update: unsafe extern "C" fn(*mut c_void, u64, *const Input, u32, u32, *mut Frame) -> i32,
        mix: unsafe extern "C" fn(*mut c_void, *mut f32, u32, u64),
    }
    #[repr(C)]
    struct RawOptions {
        width: u32,
        height: u32,
        max_frames: u32,
        audio_frames: u32,
        title: *const c_char,
        capture_path: *const c_char,
        offscreen: u32,
        capture_frame_plus_one: u32,
        samples: *mut FrameSample,
        sample_capacity: u32,
        debug_view: u32,
        hdr: u32,
        exposure_ev: f32,
        hdr_headroom: f32,
        split_passes: u32,
        hdr_capture_path: *const c_char,
        metal_trace_path: *const c_char,
    }
    #[repr(C)]
    struct Frame {
        rgba: *const u8,
        width: u32,
        height: u32,
        scene: EngineScene,
        next_event_sample: u64,
        end_sample_plus_one: u64,
        surface_color: *const u8,
        surface_normal: *const u8,
        surface_width: u32,
        surface_height: u32,
        surface_key: u64,
        surface_aux: *const u8,
        environment: *const u16,
        env_width: u32,
        env_height: u32,
        env_key: u64,
        env_intensity: f32,
        env_yaw: f32,
    }
    const _: () = {
        assert!(size_of::<Frame>() == 376);
        assert!(size_of::<Input>() == 16);
        assert!(size_of::<RawOptions>() == 88);
        assert!(size_of::<RawApp>() == 40);
        assert!(size_of::<Stats>() == 104);
        assert!(size_of::<FrameSample>() == 192);
    };
    unsafe extern "C" {
        fn engine_host_run(
            app: *const RawApp,
            options: *const RawOptions,
            stats: *mut Stats,
        ) -> i32;
    }

    unsafe extern "C" fn update<A: Application>(
        state: *mut c_void,
        t: u64,
        inputs: *const Input,
        count: u32,
        will_present: u32,
        out: *mut Frame,
    ) -> i32 {
        if state.is_null()
            || out.is_null()
            || count as usize > MAX_INPUTS
            || (count > 0 && inputs.is_null())
        {
            return -1;
        }
        // SAFETY: engine_host_run serializes update on the owner thread. The caller
        // passes count events only for the duration of this update.
        let app = unsafe { &mut *state.cast::<A>() };
        let events = if count == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(inputs, count as usize) }
        };
        app.set_presenting(will_present != 0);
        match app.update(t, events) {
            Flow::Stop => return 0,
            Flow::Error => return -1,
            Flow::Present => {}
        }
        let p = if will_present != 0 {
            app.picture()
        } else {
            Picture::default()
        };
        let mut packet = Frame {
            rgba: ptr::null(),
            width: 0,
            height: 0,
            scene: EngineScene::default(),
            next_event_sample: app.next_event_sample().unwrap_or(0),
            end_sample_plus_one: app.end_sample().map_or(0, |n| n.saturating_add(1)),
            surface_color: ptr::null(),
            surface_normal: ptr::null(),
            surface_width: 0,
            surface_height: 0,
            surface_key: 0,
            surface_aux: ptr::null(),
            environment: ptr::null(),
            env_width: 0,
            env_height: 0,
            env_key: 0,
            env_intensity: 0.,
            env_yaw: 0.,
        };
        if let Some(overlay) = p.overlay {
            packet.rgba = overlay.bytes().as_ptr();
            packet.width = overlay.bounds().w as u32;
            packet.height = overlay.bounds().h as u32;
        }
        #[cfg(feature = "3d")]
        if let Some((scene, vertices)) = p.world {
            if scene.vertex_count as usize > vertices.len()
                || !scene.vertex_count.is_multiple_of(3)
                || scene.shadow_size > 2048
                || (scene.shadow_size != 0 && !scene.shadow_size.is_power_of_two())
            {
                return -2;
            }
            packet.scene = *scene;
            packet.scene.vertices = vertices.as_ptr();
            if let Some(maps) = p.surface {
                packet.surface_color = maps.color().as_ptr();
                packet.surface_normal = maps.normal().as_ptr();
                packet.surface_width = maps.width();
                packet.surface_height = maps.height();
                packet.surface_key = maps.key();
                packet.surface_aux = maps.aux().map_or(ptr::null(), <[u8]>::as_ptr);
            }
            if let Some(env) = p.environment {
                packet.environment = env.pixels().as_ptr();
                packet.env_width = env.width();
                packet.env_height = env.height();
                packet.env_key = env.key();
                packet.env_intensity = env.intensity();
                packet.env_yaw = env.yaw();
            }
        }
        // SAFETY: output points to a single host-owned frame. The host consumes the
        // borrowed textures and vertex buffer before re-entering update.
        unsafe { out.write(packet) };
        1
    }
    unsafe extern "C" fn mix(ctx: *mut c_void, pcm: *mut f32, n: u32, t: u64) {
        if ctx.is_null() || pcm.is_null() {
            return;
        }
        // SAFETY: the host serializes mix and provides n writable stereo frames.
        let output = unsafe { slice::from_raw_parts_mut(pcm, n as usize * 2) };
        unsafe { &mut *ctx.cast::<AudioRenderer>() }.mix(output, t);
    }
    /// Run on the main thread. Both host callbacks are stopped before return.
    pub fn run<A: Application>(
        game: &mut A,
        audio: &mut AudioRenderer,
        options: Options<'_>,
    ) -> Result<Stats, i32> {
        run_profiled(game, audio, options, &mut [])
    }
    /// All samples belong to the caller. A full buffer does not end the game.
    /// The host drains pending GPU measurements before returning.
    pub fn run_profiled<A: Application>(
        game: &mut A,
        audio: &mut AudioRenderer,
        options: Options<'_>,
        samples: &mut [FrameSample],
    ) -> Result<Stats, i32> {
        if options.debug_view >= DEBUG_VIEWS.len() as u32
            || !(-16.0..=16.0).contains(&options.exposure_ev)
            || !(1.0..=64.0).contains(&options.hdr_headroom)
        {
            return Err(-1);
        }
        let mut stats = Stats::default();
        let sample_capacity = u32::try_from(samples.len()).map_err(|_| -1)?;
        samples.fill(FrameSample::default());
        let app = RawApp {
            abi: ABI,
            size: size_of::<RawApp>() as u32,
            game: ptr::from_mut(game).cast(),
            audio: ptr::from_mut(audio).cast(),
            update: update::<A>,
            mix,
        };
        let raw = RawOptions {
            width: options.width,
            height: options.height,
            max_frames: options.max_frames,
            audio_frames: options.audio_frames,
            title: options.title.as_ptr(),
            capture_path: options.capture_path.map_or(ptr::null(), CStr::as_ptr),
            offscreen: if options.background_device {
                2
            } else {
                u32::from(options.offscreen)
            },
            capture_frame_plus_one: options.capture_frame.map_or(0, |n| n.saturating_add(1)),
            samples: if samples.is_empty() {
                ptr::null_mut()
            } else {
                samples.as_mut_ptr()
            },
            sample_capacity,
            debug_view: options.debug_view,
            hdr: options.hdr as u32,
            exposure_ev: options.exposure_ev,
            hdr_headroom: options.hdr_headroom,
            split_passes: u32::from(options.split_passes),
            hdr_capture_path: options.hdr_capture_path.map_or(ptr::null(), CStr::as_ptr),
            metal_trace_path: options.metal_trace_path.map_or(ptr::null(), CStr::as_ptr),
        };
        // SAFETY: two disjoint, uniquely borrowed contexts remain alive across all callbacks.
        let result = unsafe { engine_host_run(&app, &raw, &mut stats) };
        if result == 0 {
            Ok(stats)
        } else {
            Err(result)
        }
    }
}

/// Use newlib allocation and a libnx-compatible entry in a freestanding Rust game.
/// The entry function must return Result<(), i32> with a nonzero error code.
#[macro_export]
macro_rules! switch_entry {
    ($entry:path) => {
        #[cfg(target_os = "none")]
        mod __engine_entry {
            use super::*;
            use core::{
                alloc::{GlobalAlloc, Layout},
                ffi::{c_char, c_void},
                panic::PanicInfo,
            };
            unsafe extern "C" {
                fn memalign(alignment: usize, size: usize) -> *mut c_void;
                fn free(ptr: *mut c_void);
                fn abort() -> !;
            }
            struct Newlib;
            #[global_allocator]
            static ALLOC: Newlib = Newlib;
            // SAFETY: all allocations use libnx's newlib heap and matched free.
            unsafe impl GlobalAlloc for Newlib {
                unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                    unsafe {
                        memalign(layout.align().max(size_of::<usize>()), layout.size()).cast()
                    }
                }
                unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
                    unsafe { free(ptr.cast()) }
                }
            }
            #[panic_handler]
            fn panic(_info: &PanicInfo<'_>) -> ! {
                unsafe { abort() }
            }
            #[no_mangle]
            pub extern "C" fn engine_main(_argc: i32, _argv: *mut *mut c_char) -> i32 {
                $entry().err().unwrap_or(0)
            }
        }
    };
}
