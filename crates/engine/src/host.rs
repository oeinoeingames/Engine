//! Native host boundary. The C renderer borrows all frame data synchronously.
//! Audio runs on a separate callback with no reference to the application.
use crate::graphics::Texture;
use core::ffi::CStr;
use core::sync::atomic::{AtomicBool, Ordering};
pub const ABI: u32 = 9;
/// Whether this platform's renderer draws `Picture::effects`. Elsewhere the
/// list is ignored, so a game that needs the light must draw its own version.
pub const EFFECTS: bool = cfg!(all(
    feature = "3d",
    any(target_os = "macos", windows, target_os = "none")
));
/// Whether this host draws `Picture::quads` on the GPU instead of a
/// CPU-rasterized overlay. A deferred canvas keeps its draw commands for such a
/// host (see [`crate::graphics::Canvas::set_deferred`]); elsewhere it
/// rasterizes to pixels as before. The Switch (deko3d), macOS (Metal) and
/// Windows (wgpu) hosts always consume the commands. A web page says before the
/// game starts whether its browser can draw them.
pub fn gpu_quads() -> bool {
    cfg!(any(target_os = "none", target_os = "macos", windows))
        || cfg!(target_family = "wasm") && WEB_QUADS.load(Ordering::Relaxed)
}
/// Set by `engine_web_gpu_quads` on a web page.
pub(crate) static WEB_QUADS: AtomicBool = AtomicBool::new(false);
/// Longest `Picture::effects` a host accepts.
pub const MAX_EFFECTS: usize = 65536;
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
    // Sent only when Options::keypad is set.
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Control,
    MoveUp,
    MoveLeft,
    MoveDown,
    MoveRight,
    TurnLeft,
    TurnRight,
}
impl Action {
    pub fn from_code(code: u32) -> Option<Self> {
        const VALUES: [Action; 29] = [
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
            Action::Digit0,
            Action::Digit1,
            Action::Digit2,
            Action::Digit3,
            Action::Digit4,
            Action::Digit5,
            Action::Digit6,
            Action::Digit7,
            Action::Digit8,
            Action::Digit9,
            Action::Control,
            Action::MoveUp,
            Action::MoveLeft,
            Action::MoveDown,
            Action::MoveRight,
            Action::TurnLeft,
            Action::TurnRight,
        ];
        VALUES.get(code as usize).copied()
    }
}
/// Physical keyboard positions using USB HID keyboard-page usage IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Key {
    A = 4,
    B = 5,
    C = 6,
    D = 7,
    E = 8,
    F = 9,
    G = 10,
    H = 11,
    I = 12,
    J = 13,
    K = 14,
    L = 15,
    M = 16,
    N = 17,
    O = 18,
    P = 19,
    Q = 20,
    R = 21,
    S = 22,
    T = 23,
    U = 24,
    V = 25,
    W = 26,
    X = 27,
    Y = 28,
    Z = 29,
    Digit1 = 30,
    Digit2 = 31,
    Digit3 = 32,
    Digit4 = 33,
    Digit5 = 34,
    Digit6 = 35,
    Digit7 = 36,
    Digit8 = 37,
    Digit9 = 38,
    Digit0 = 39,
    Enter = 40,
    Escape = 41,
    Backspace = 42,
    Tab = 43,
    Space = 44,
    Minus = 45,
    Equal = 46,
    BracketLeft = 47,
    BracketRight = 48,
    Backslash = 49,
    Semicolon = 51,
    Quote = 52,
    Backquote = 53,
    Comma = 54,
    Period = 55,
    Slash = 56,
    CapsLock = 57,
    F1 = 58,
    F2 = 59,
    F3 = 60,
    F4 = 61,
    F5 = 62,
    F6 = 63,
    F7 = 64,
    F8 = 65,
    F9 = 66,
    F10 = 67,
    F11 = 68,
    F12 = 69,
    PrintScreen = 70,
    ScrollLock = 71,
    Pause = 72,
    Insert = 73,
    Home = 74,
    PageUp = 75,
    Delete = 76,
    End = 77,
    PageDown = 78,
    ArrowRight = 79,
    ArrowLeft = 80,
    ArrowDown = 81,
    ArrowUp = 82,
    NumLock = 83,
    NumpadDivide = 84,
    NumpadMultiply = 85,
    NumpadSubtract = 86,
    NumpadAdd = 87,
    NumpadEnter = 88,
    Numpad1 = 89,
    Numpad2 = 90,
    Numpad3 = 91,
    Numpad4 = 92,
    Numpad5 = 93,
    Numpad6 = 94,
    Numpad7 = 95,
    Numpad8 = 96,
    Numpad9 = 97,
    Numpad0 = 98,
    NumpadDecimal = 99,
    IntlBackslash = 100,
    ContextMenu = 101,
    NumpadEqual = 103,
    F13 = 104,
    F14 = 105,
    F15 = 106,
    F16 = 107,
    F17 = 108,
    F18 = 109,
    F19 = 110,
    F20 = 111,
    F21 = 112,
    F22 = 113,
    F23 = 114,
    F24 = 115,
    NumpadComma = 133,
    IntlRo = 135,
    IntlYen = 137,
    KanaMode = 144,
    Eisu = 145,
    LeftControl = 224,
    LeftShift = 225,
    LeftAlt = 226,
    LeftMeta = 227,
    RightControl = 228,
    RightShift = 229,
    RightAlt = 230,
    RightMeta = 231,
}
/// Mouse buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}
/// Gamepad face buttons are named by their physical positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GamepadButton {
    South,
    East,
    West,
    North,
    LeftShoulder,
    RightShoulder,
    Back,
    Start,
    LeftStick,
    RightStick,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
}
/// Stick axes have positive Y up and triggers are nonnegative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GamepadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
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
    /// Decode the opt-in native physical input stream.
    pub fn physical(self) -> Option<crate::actions::PhysicalInput> {
        use crate::actions::{Control, DeviceId, PhysicalInput};

        let kind = self.code & 0xffff_0000;
        let id = self.code as u16;
        let device = DeviceId(u32::from(id >> 8));
        let button = id as u8;
        let down = if self.pressed == 0 { 0 } else { i16::MAX };
        Some(match kind {
            0x0200_0000 if id != 0 => PhysicalInput::Value {
                device: DeviceId(0),
                control: Control::Keyboard(id),
                value: down,
            },
            0x0201_0000 if id <= MouseButton::Middle as u16 => PhysicalInput::Value {
                device: DeviceId(1),
                control: Control::MouseButton(button),
                value: down,
            },
            0x0202_0000
                if (2..=5).contains(&device.0) && button <= GamepadButton::DpadRight as u8 =>
            {
                PhysicalInput::Value {
                    device,
                    control: Control::GamepadButton(button),
                    value: down,
                }
            }
            0x0203_0000
                if (2..=5).contains(&device.0) && button <= GamepadAxis::RightTrigger as u8 =>
            {
                PhysicalInput::Value {
                    device,
                    control: Control::GamepadAxis(button),
                    value: (self.pressed as i16).max(-i16::MAX),
                }
            }
            0x0204_0000 if (2..=5).contains(&device.0) && button == 0 => {
                PhysicalInput::Connected(device)
            }
            0x0205_0000 if (2..=5).contains(&device.0) && button == 0 => {
                PhysicalInput::Disconnected(device)
            }
            0x0206_0000 if id == 0 => PhysicalInput::Reset,
            0x020d_0000 if id == 0 => PhysicalInput::Wheel {
                x: i32::from(self.pressed as i16),
                y: i32::from((self.pressed >> 16) as i16),
            },
            _ => return None,
        })
    }
    /// Decode the absolute cursor and touch contacts of a physical-input game.
    /// The host sends positions as 0..=65535 fractions of the picture, which
    /// map to pixels `0..width` and `0..height` of the given logical extent.
    pub fn pointer(self, width: u32, height: u32) -> Option<crate::actions::PhysicalInput> {
        use crate::actions::PhysicalInput;

        let kind = self.code & 0xffff_0000;
        let id = self.code as u16;
        if self.code == 0x0208_0000 {
            return Some(PhysicalInput::PointerLeft);
        }
        if width == 0 || height == 0 {
            return None;
        }
        let axis = |n: u32, size: u32| {
            (u64::from(n) * u64::from(size) / 65535).min(u64::from(size) - 1) as i32
        };
        let x = axis(self.pressed & 0xffff, width);
        let y = axis(self.pressed >> 16, height);
        let phase = match kind {
            0x0207_0000 if id == 0 => return Some(PhysicalInput::Pointer { x, y }),
            0x0209_0000 => PointerPhase::Down,
            0x020a_0000 => PointerPhase::Move,
            0x020b_0000 => PointerPhase::Up,
            0x020c_0000 => PointerPhase::Cancel,
            _ => return None,
        };
        Some(PhysicalInput::Touch {
            id: u8::try_from(id).ok()?,
            phase,
            x,
            y,
        })
    }
    /// Decode relative pointer motion into two physical sources. Positive Y is down.
    pub fn physical_motion(self) -> Option<[crate::actions::PhysicalInput; 2]> {
        use crate::actions::{Control, DeviceId, PhysicalInput};

        let UiInput::Look { x, y } = self.ui()? else {
            return None;
        };
        Some([(0, x), (1, y)].map(|(axis, value)| PhysicalInput::Value {
            device: DeviceId(1),
            control: Control::MouseMotion(axis),
            value,
        }))
    }
}
impl Action {
    /// Keypad digit 0..=9 for the opt-in keypad actions.
    pub fn digit(self) -> Option<u8> {
        let n = (self as u32).wrapping_sub(Action::Digit0 as u32);
        (n < 10).then_some(n as u8)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerPhase {
    Move,
    Down,
    Up,
    Cancel,
}
/// Pointer coordinates span 0..=65535. The runtime converts resize events
/// from physical to logical units before passing them to a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiInput {
    Pointer {
        id: u16,
        phase: PointerPhase,
        x: u16,
        y: u16,
    },
    Navigate(Direction),
    Activate,
    Cancel,
    Resize {
        width: u16,
        height: u16,
    },
    /// Relative pointer motion in points, sent only with Options::mouse_look.
    Look {
        x: i16,
        y: i16,
    },
}
impl Input {
    pub fn ui(self) -> Option<UiInput> {
        let (x, y) = (self.pressed as u16, (self.pressed >> 16) as u16);
        if self.code >> 24 != 1 {
            return None;
        }
        let id = (self.code >> 8) as u16;
        Some(match self.code as u8 {
            n @ 0..=3 => UiInput::Pointer {
                id,
                phase: [
                    PointerPhase::Move,
                    PointerPhase::Down,
                    PointerPhase::Up,
                    PointerPhase::Cancel,
                ][n as usize],
                x,
                y,
            },
            _ if id != 0 => return None,
            n @ 4..=7 if self.pressed != 0 => UiInput::Navigate(
                [
                    Direction::Left,
                    Direction::Right,
                    Direction::Up,
                    Direction::Down,
                ][n as usize - 4],
            ),
            8 if self.pressed != 0 => UiInput::Activate,
            9 if x > 0 && y > 0 => UiInput::Resize {
                width: x,
                height: y,
            },
            10 => UiInput::Look {
                x: x as i16,
                y: y as i16,
            },
            _ => return None,
        })
    }
}
#[derive(Default)]
pub struct Picture<'a> {
    pub overlay: Option<Texture<'a>>,
    /// Draw these in place of the overlay's pixels. See `Canvas::set_deferred`.
    pub quads: Option<&'a [crate::graphics::Quad]>,
    #[cfg(feature = "3d")]
    pub world: Option<(&'a scene::EngineScene, &'a [scene::EngineVertex])>,
    #[cfg(feature = "3d")]
    pub surface: Option<&'a scene::SurfaceMaps>,
    #[cfg(feature = "3d")]
    pub environment: Option<&'a scene::Environment>,
    /// Lights over `world`, drawn in order. See [`EFFECTS`].
    #[cfg(feature = "3d")]
    pub effects: &'a [scene::Effect],
    /// Leading vertices of `world` that renderers may keep between frames.
    #[cfg(feature = "3d")]
    pub fixed: Option<scene::FixedVertices>,
}
impl<'a> Picture<'a> {
    pub fn overlay(texture: Texture<'a>) -> Self {
        Self {
            overlay: Some(texture),
            quads: None,
            #[cfg(feature = "3d")]
            world: None,
            #[cfg(feature = "3d")]
            surface: None,
            #[cfg(feature = "3d")]
            environment: None,
            #[cfg(feature = "3d")]
            effects: &[],
            #[cfg(feature = "3d")]
            fixed: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Present,
    Stop,
    Error,
}
/// Native cursor displayed over the focused game window on macOS, Windows and the web.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    IBeam,
    Crosshair,
    ResizeHorizontal,
    ResizeVertical,
    Hidden,
}

pub trait Application {
    /// The native host sets this before each update. Input and audio can
    /// advance without obtaining a drawable or submitting a GPU frame.
    fn set_presenting(&mut self, _present: bool) {}
    fn update(&mut self, now_ns: u64, events: &[Input]) -> Flow;
    /// Request physical gameplay controls from the native host.
    fn physical_input(&self) -> bool {
        false
    }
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
    /// Return the cursor to use after this update. Active mouse look hides it.
    fn cursor(&self) -> Cursor {
        Cursor::Arrow
    }
    /// Allow an interactive native host to capture the pointer when mouse look is enabled.
    fn pointer_captured(&self) -> bool {
        true
    }
    /// Set the internal render extent of a live macOS, Windows, Switch or browser game.
    /// `None` keeps the host default. Switch uses the height only, up to 1080
    /// (see `crate::display::DockProfile`). Desktop hosts take 640×360 to 7680×4320,
    /// the browser host only the 16:9 sizes of `display::resolutions(None)` it
    /// knows. The canvas is stretched over this extent, so give it the same
    /// shape (see `crate::display::expand`). The host fits the image to the
    /// window, and virtual captures and inactive device tests use their own extent.
    fn render_resolution(&self) -> Option<(u32, u32)> {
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
    pub ui: bool,
    /// Send digits, Control, WASD and Q/E instead of the lane keys. A Mac without a
    /// keypad uses `,` `kl;` `iop` `890` for `0` `123` `456` `789`.
    pub keypad: bool,
    /// Hide and hold the pointer while the window is active and report relative
    /// motion as UiInput::Look. Requires `ui`. Available on desktop hosts.
    pub mouse_look: bool,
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
            ui: false,
            keypad: false,
            mouse_look: false,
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

#[cfg(any(
    all(
        feature = "host",
        any(target_os = "macos", windows, target_family = "wasm")
    ),
    target_os = "none"
))]
pub use native::{run, run_profiled};

/// The monitor holding the game window. Call it during an update; `None` in a
/// browser, on Switch or without a window.
pub fn display() -> Option<crate::display::Display> {
    #[cfg(all(feature = "host", any(target_os = "macos", windows)))]
    {
        native::display()
    }
    #[cfg(not(all(feature = "host", any(target_os = "macos", windows))))]
    None
}

/// Whether a Switch is in its dock. `None` on every other platform.
pub fn docked() -> Option<bool> {
    #[cfg(target_os = "none")]
    {
        Some(native::docked())
    }
    #[cfg(not(target_os = "none"))]
    None
}

/// Native pixel size of the window, under the same conditions as [`display`].
pub fn window_pixels() -> Option<(u32, u32)> {
    #[cfg(all(feature = "host", any(target_os = "macos", windows)))]
    {
        native::window_pixels()
    }
    #[cfg(not(all(feature = "host", any(target_os = "macos", windows))))]
    None
}

/// Returns the graphics backend selected by the last interactive Windows host on this thread.
#[cfg(all(windows, feature = "host"))]
pub fn windows_backend() -> Option<&'static str> {
    crate::windows_gpu::active_backend()
}
#[cfg(any(
    all(
        feature = "host",
        any(target_os = "macos", windows, target_family = "wasm")
    ),
    target_os = "none"
))]
mod native {
    use super::*;
    #[cfg(windows)]
    mod windows_render {
        include!("windows_render.rs");
    }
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
        #[cfg(not(target_family = "wasm"))]
        empty: [u64; 34],
        #[cfg(target_family = "wasm")]
        empty: [u32; 67],
    }
    #[cfg(not(feature = "3d"))]
    impl Default for EngineScene {
        fn default() -> Self {
            Self {
                #[cfg(not(target_family = "wasm"))]
                empty: [0; 34],
                #[cfg(target_family = "wasm")]
                empty: [0; 67],
            }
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
        ui: u32,
        keypad: u32,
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
        effects: *const c_void,
        effect_count: u32,
        fixed_vertices: u32,
        view_ranges: *const c_void,
        shadow_ranges: *const c_void,
        view_range_count: u32,
        shadow_range_count: u32,
        fixed_key: u64,
        quads: *const crate::graphics::Quad,
        quad_count: u32,
        quad_reserved: u32,
    }
    /// Main-thread state behind the update callback.
    struct Context<'a, A> {
        game: &'a mut A,
        #[cfg(all(feature = "3d", any(target_os = "macos", windows, target_os = "none")))]
        plan: scene::DrawPlan,
    }
    const _: () = {
        assert!(size_of::<Input>() == 16);
        #[cfg(target_pointer_width = "64")]
        {
            assert!(size_of::<Frame>() == 440);
            assert!(size_of::<RawOptions>() == 96);
            assert!(size_of::<RawApp>() == 40);
        }
        // platform/web/host.js reads these offsets.
        #[cfg(target_family = "wasm")]
        {
            use core::mem::offset_of;
            assert!(size_of::<EngineScene>() == 268);
            assert!(size_of::<Frame>() == 408);
            assert!(offset_of!(Frame, scene) == 12);
            assert!(offset_of!(Frame, surface_color) == 296);
            assert!(offset_of!(Frame, surface_key) == 312);
            assert!(offset_of!(Frame, environment) == 324);
            assert!(offset_of!(Frame, env_key) == 336);
            assert!(offset_of!(Frame, env_yaw) == 348);
            assert!(offset_of!(Frame, quads) == 392);
            assert!(offset_of!(Frame, quad_count) == 396);
            assert!(size_of::<RawOptions>() == 76);
            assert!(offset_of!(RawOptions, debug_view) == 40);
            assert!(offset_of!(RawOptions, exposure_ev) == 48);
            assert!(offset_of!(RawOptions, ui) == 68);
            assert!(size_of::<RawApp>() == 24);
            assert!(offset_of!(RawApp, update) == 16);
        }
        #[cfg(feature = "3d")]
        assert!(size_of::<scene::Effect>() == 64);
        assert!(size_of::<Stats>() == 104);
        assert!(size_of::<FrameSample>() == 192);
    };
    #[cfg_attr(target_family = "wasm", link(wasm_import_module = "env"))]
    unsafe extern "C" {
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        fn engine_host_set_cursor(cursor: u32);
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        fn engine_host_set_pointer_captured(captured: u32);
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        fn engine_host_set_render_resolution(width: u32, height: u32);

        #[cfg(not(target_os = "macos"))]
        fn engine_host_run(
            app: *const RawApp,
            options: *const RawOptions,
            stats: *mut Stats,
        ) -> i32;
        #[cfg(target_os = "macos")]
        fn engine_host_run_with_resolution(
            app: *const RawApp,
            options: *const RawOptions,
            stats: *mut Stats,
            width: u32,
            height: u32,
        ) -> i32;
    }

    #[cfg(target_os = "none")]
    unsafe extern "C" {
        fn engine_host_set_render_resolution(width: u32, height: u32);
        fn engine_host_docked() -> i32;
    }

    #[cfg(target_os = "none")]
    pub(super) fn docked() -> bool {
        // SAFETY: a plain query of the applet's operation mode.
        unsafe { engine_host_docked() != 0 }
    }

    #[cfg(any(target_os = "macos", windows))]
    unsafe extern "C" {
        fn engine_host_display_modes(pairs: *mut u32, capacity: u32) -> u32;
        fn engine_host_window_pixels(width: *mut u32, height: *mut u32);
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn display() -> Option<crate::display::Display> {
        let mut pairs = [0u32; 512];
        // SAFETY: the host writes at most the given number of pairs.
        let count = unsafe { engine_host_display_modes(pairs.as_mut_ptr(), 256) } as usize;
        let mut sizes = pairs.chunks_exact(2).take(count).map(|p| (p[0], p[1]));
        let native = sizes.next()?;
        Some(crate::display::Display {
            native,
            modes: sizes.collect(),
        })
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn window_pixels() -> Option<(u32, u32)> {
        let (mut width, mut height) = (0, 0);
        // SAFETY: both pointers are valid for the duration of the call.
        unsafe { engine_host_window_pixels(&mut width, &mut height) };
        (width != 0 && height != 0).then_some((width, height))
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
        let context = unsafe { &mut *state.cast::<Context<'_, A>>() };
        let app = &mut *context.game;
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
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        // SAFETY: this callback runs synchronously on the native window's owner thread.
        unsafe {
            engine_host_set_cursor(app.cursor() as u32);
            engine_host_set_pointer_captured(u32::from(app.pointer_captured()));
            let (width, height) = app.render_resolution().unwrap_or_default();
            engine_host_set_render_resolution(width, height);
        }
        #[cfg(target_os = "none")]
        // SAFETY: this callback runs synchronously on the host's main thread.
        unsafe {
            let (width, height) = app.render_resolution().unwrap_or_default();
            engine_host_set_render_resolution(width, height);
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
            effects: ptr::null(),
            effect_count: 0,
            fixed_vertices: 0,
            view_ranges: ptr::null(),
            shadow_ranges: ptr::null(),
            view_range_count: 0,
            shadow_range_count: 0,
            fixed_key: 0,
            quads: ptr::null(),
            quad_count: 0,
            quad_reserved: 0,
        };
        if let Some(overlay) = p.overlay {
            packet.rgba = overlay.bytes().as_ptr();
            packet.width = overlay.bounds().w as u32;
            packet.height = overlay.bounds().h as u32;
            if let Some(quads) = p.quads {
                packet.rgba = ptr::null();
                packet.quads = quads.as_ptr();
                packet.quad_count = quads.len() as u32;
            }
        }
        #[cfg(feature = "3d")]
        if let Some((scene, vertices)) = p.world {
            if scene.vertex_count as usize > vertices.len()
                || !scene.vertex_count.is_multiple_of(3)
                || scene.shadow_size > 2048
                || (scene.shadow_size != 0 && !scene.shadow_size.is_power_of_two())
                || p.effects.len() > MAX_EFFECTS
            {
                return -2;
            }
            packet.scene = *scene;
            packet.scene.vertices = vertices.as_ptr();
            // The web host draws and uploads everything.
            #[cfg(any(target_os = "macos", windows, target_os = "none"))]
            {
                let plan = &mut context.plan;
                plan.update(scene, vertices, p.fixed);
                packet.view_ranges = plan.view().as_ptr().cast();
                packet.view_range_count = plan.view().len() as u32;
                packet.shadow_ranges = plan.shadow().as_ptr().cast();
                packet.shadow_range_count = plan.shadow().len() as u32;
                if let Some(fixed) = p
                    .fixed
                    .filter(|fixed| fixed.count <= scene.vertex_count as usize)
                {
                    packet.fixed_vertices = fixed.count as u32;
                    packet.fixed_key = fixed.key;
                }
            }
            if EFFECTS && !p.effects.is_empty() {
                packet.effects = p.effects.as_ptr().cast();
                packet.effect_count = p.effects.len() as u32;
            }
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
    ///
    /// In a browser this call never returns on success. It hands the borrowed
    /// game to the page's event loop, so code after it does not run and the
    /// game's own destructors are skipped when the page stops it.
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
        let physical_input = game.physical_input();
        #[cfg(target_os = "macos")]
        let resolution = game.render_resolution();
        let mut context = Context {
            game,
            #[cfg(all(feature = "3d", any(target_os = "macos", windows, target_os = "none")))]
            plan: Default::default(),
        };
        let app = RawApp {
            abi: ABI,
            size: size_of::<RawApp>() as u32,
            game: ptr::from_mut(&mut context).cast(),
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
            ui: u32::from(options.ui),
            keypad: u32::from(options.keypad)
                | (u32::from(options.mouse_look) << 1)
                | (u32::from(physical_input) << 2),
        };
        #[cfg(windows)]
        crate::windows_gpu::reset_backend();
        #[cfg(not(target_os = "macos"))]
        // SAFETY: two disjoint, uniquely borrowed contexts remain alive across all callbacks.
        let result = unsafe { engine_host_run(&app, &raw, &mut stats) };
        #[cfg(target_os = "macos")]
        let result = {
            let mut raw = raw;
            let (width, height) = if raw.offscreen == 0 {
                resolution.unwrap_or_default()
            } else {
                if let Some((w, h)) = resolution {
                    raw.width = w;
                    raw.height = h;
                }
                (0, 0)
            };
            // SAFETY: two disjoint, uniquely borrowed contexts remain alive across all callbacks.
            unsafe { engine_host_run_with_resolution(&app, &raw, &mut stats, width, height) }
        };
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

#[cfg(test)]
mod tests {
    use super::{Action, GamepadAxis, Input, Key, PointerPhase};
    use crate::actions::{
        ActionId, ActionMapper, Binding, BindingSource, ContextId, Control, DeviceId, PhysicalInput,
    };

    fn input(code: u32, pressed: u32) -> Input {
        Input {
            time_ns: 13,
            code,
            pressed,
        }
    }

    #[test]
    fn physical_events_map_usb_keys_and_release_axes_on_disconnect() {
        let run = ActionId(1);
        let steer = ActionId(2);
        let context = ContextId(1);
        let key = Control::Keyboard(Key::W as u16);
        let axis = Control::GamepadAxis(GamepadAxis::LeftY as u8);
        let mut mapper =
            ActionMapper::new(
                [(run, key), (steer, axis)].map(|(action, control)| Binding {
                    context,
                    action,
                    slot: 0,
                    source: BindingSource::button(control),
                }),
            );
        mapper.set_context(Some(context));
        mapper.begin_tick();
        let assert_value = |mapper: &ActionMapper, action, value| {
            assert_eq!(mapper.value(action), value);
        };
        let key_down = input(0x0200_0000 | Key::W as u32, 1);
        assert_eq!(key_down.action(), None);
        assert_eq!(
            key_down.physical(),
            Some(PhysicalInput::Value {
                device: DeviceId(0),
                control: key,
                value: i16::MAX,
            })
        );
        mapper.ingest(key_down.physical().unwrap());
        assert_value(&mapper, run, i16::MAX);
        let pad_axis = 0x0203_0200 | GamepadAxis::LeftY as u32;
        for value in [1024i16, -4096, 0, i16::MIN] {
            mapper.ingest(input(pad_axis, u32::from(value as u16)).physical().unwrap());
            assert_value(&mapper, steer, value.max(-i16::MAX));
        }
        mapper.ingest(input(0x0205_0200, 0).physical().unwrap());
        assert_value(&mapper, steer, 0);
        assert_value(&mapper, run, i16::MAX);
        assert!(mapper.released(steer));
        mapper.ingest(input(0x0204_0200, 1).physical().unwrap());
        mapper.ingest(input(pad_axis, 1024).physical().unwrap());
        assert_value(&mapper, steer, 1024);
        mapper.ingest(input(0x0206_0000, 0).physical().unwrap());
        assert_value(&mapper, run, 0);
        assert_value(&mapper, steer, 0);
        assert_eq!(Input::new(0, Action::Lane0, true).physical(), None);
    }

    #[test]
    fn absolute_pointer_maps_the_picture_to_logical_pixels() {
        let at = |x: u32, y: u32| input(0x0207_0000, x | (y << 16)).pointer(1920, 1080);
        let pointer = |x, y| Some(PhysicalInput::Pointer { x, y });
        assert_eq!(at(0, 0), pointer(0, 0));
        assert_eq!(at(32768, 32768), pointer(960, 540));
        assert_eq!(at(65535, 65535), pointer(1919, 1079));
        assert_eq!(
            input(0x0208_0000, 0).pointer(1920, 1080),
            Some(PhysicalInput::PointerLeft)
        );
        assert_eq!(input(0x0207_0000, 0).pointer(0, 0), None);
        assert_eq!(input(0x0207_0000, 0).physical(), None);
        assert_eq!(input(0x0207_0000, 0).ui(), None);
        assert_eq!(input(0x0207_0000, 0).action(), None);
        for (code, phase) in [
            (0x0209_0003, PointerPhase::Down),
            (0x020a_0003, PointerPhase::Move),
            (0x020b_0003, PointerPhase::Up),
            (0x020c_0003, PointerPhase::Cancel),
        ] {
            assert_eq!(
                input(code, 32768 | (32768 << 16)).pointer(1920, 1080),
                Some(PhysicalInput::Touch {
                    id: 3,
                    phase,
                    x: 960,
                    y: 540
                })
            );
            assert_eq!(input(code, 0).physical(), None);
            assert_eq!(input(code, 0).ui(), None);
        }
    }

    #[test]
    fn wheel_packs_two_signed_axes() {
        let packed = u32::from((-30_i16) as u16) | (u32::from((-240_i16) as u16) << 16);
        assert_eq!(
            input(0x020d_0000, packed).physical(),
            Some(PhysicalInput::Wheel { x: -30, y: -240 })
        );
        assert_eq!(input(0x020d_0000, packed).ui(), None);
    }

    #[test]
    fn relative_motion_shares_the_ui_event_layout() {
        let event = input(0x0100_000a, (u32::from((-47_i16) as u16) << 16) | 12);
        assert_eq!(
            event.physical_motion(),
            Some(
                [(0, 12), (1, -47)].map(|(axis, value)| PhysicalInput::Value {
                    device: DeviceId(1),
                    control: Control::MouseMotion(axis),
                    value,
                })
            )
        );
        assert_eq!(event.physical(), None);
    }
}
