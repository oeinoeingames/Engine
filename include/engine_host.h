#ifndef ENGINE_HOST_H
#define ENGINE_HOST_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
#define ENGINE_ABI 9
#define ENGINE_SAMPLE_RATE 48000
#define ENGINE_MAX_INPUTS 64
enum EngineAction {
    ENGINE_LANE_0 = 0, ENGINE_LANE_1, ENGINE_LANE_2, ENGINE_LANE_3,
    ENGINE_CONFIRM, ENGINE_BACK, ENGINE_PAUSE, ENGINE_TOGGLE_STAGE,
    ENGINE_QUIT, ENGINE_SUSPEND, ENGINE_RESUME, ENGINE_TOGGLE_WALL,
    /* Sent only with EngineOptions.keypad. */
    ENGINE_DIGIT_0, ENGINE_DIGIT_9 = ENGINE_DIGIT_0 + 9, ENGINE_CONTROL,
    ENGINE_MOVE_UP, ENGINE_MOVE_LEFT, ENGINE_MOVE_DOWN, ENGINE_MOVE_RIGHT,
    ENGINE_TURN_LEFT, ENGINE_TURN_RIGHT
};
/* UI events share the event timeline. Pointer id in bits 8..23 (0 for mouse).
   pressed packs normalized x in low 16 bits and y in high 16, origin top left.
   Resize packs physical width and height instead. */
enum EngineUiEvent {
    ENGINE_UI_MOVE = 0x1000000, ENGINE_UI_DOWN, ENGINE_UI_UP, ENGINE_UI_CANCEL,
    ENGINE_UI_LEFT, ENGINE_UI_RIGHT, ENGINE_UI_UPWARD, ENGINE_UI_DOWNWARD,
    ENGINE_UI_ACTIVATE, ENGINE_UI_RESIZE,
    /* Signed 16-bit relative motion in points, x low and y (down) high. */
    ENGINE_UI_LOOK
};
/* Opt-in physical input. Key codes are USB HID keyboard-page usages.
   For pad events the device ID is in bits 8..15 (2 through 5).
   Axis values are signed 16-bit in pressed, with positive Y up and triggers
   at 0..32767. Keyboard (device 0) and mouse (device 1) are implicit. */
enum EnginePhysicalEvent {
    ENGINE_PHYSICAL_KEY = 0x02000000,
    ENGINE_PHYSICAL_MOUSE = 0x02010000,
    ENGINE_PHYSICAL_PAD_BUTTON = 0x02020000,
    ENGINE_PHYSICAL_PAD_AXIS = 0x02030000,
    ENGINE_PHYSICAL_CONNECTED = 0x02040000,
    ENGINE_PHYSICAL_DISCONNECTED = 0x02050000,
    ENGINE_PHYSICAL_RESET = 0x02060000,
    /* Absolute cursor while the game has released pointer capture. pressed packs
       x (low 16 bits) and y (high 16) as 0..65535 across the game's picture,
       origin top left. LEFT reports a cursor outside it. Sent on change. */
    ENGINE_PHYSICAL_POINTER = 0x02070000,
    ENGINE_PHYSICAL_POINTER_LEFT = 0x02080000,
    /* Touch and pen contacts, whether or not the pointer is captured. Contact id
       in bits 0..7, position packed like POINTER. */
    ENGINE_PHYSICAL_TOUCH_DOWN = 0x02090000,
    ENGINE_PHYSICAL_TOUCH_MOVE = 0x020a0000,
    ENGINE_PHYSICAL_TOUCH_UP = 0x020b0000,
    ENGINE_PHYSICAL_TOUCH_CANCEL = 0x020c0000,
    /* Wheel over the picture while the pointer is not captured. Signed 16-bit
       x (low, positive right) and y (high, positive scrolls down), 120 a notch. */
    ENGINE_PHYSICAL_WHEEL = 0x020d0000
};
enum EnginePhysicalPadButton {
    ENGINE_PAD_SOUTH, ENGINE_PAD_EAST, ENGINE_PAD_WEST, ENGINE_PAD_NORTH,
    ENGINE_PAD_LEFT_SHOULDER, ENGINE_PAD_RIGHT_SHOULDER, ENGINE_PAD_BACK, ENGINE_PAD_START,
    ENGINE_PAD_LEFT_STICK, ENGINE_PAD_RIGHT_STICK, ENGINE_PAD_UP, ENGINE_PAD_DOWN,
    ENGINE_PAD_LEFT, ENGINE_PAD_RIGHT, ENGINE_PAD_BUTTON_COUNT
};
enum EnginePhysicalPadAxis {
    ENGINE_PAD_LEFT_X, ENGINE_PAD_LEFT_Y, ENGINE_PAD_RIGHT_X, ENGINE_PAD_RIGHT_Y,
    ENGINE_PAD_LEFT_TRIGGER, ENGINE_PAD_RIGHT_TRIGGER, ENGINE_PAD_AXIS_COUNT
};
#define ENGINE_PHYSICAL_PAD_COUNT 4
typedef struct EngineEvent {
    uint64_t time_ns; /* monotonic, same origin as now_ns and playback_ns */
    uint32_t action, pressed;
} EngineEvent;
/* Flattened world-space triangles. Linear RGB, [0,1] roughness and metallic.
   Matrices column-major, column vectors. NDC x/y -1..1, top +Y, z 0..1. */
typedef struct EngineVertex {
    float position[3], roughness;
    float normal[3], metallic;
    float albedo[3], emissive;
    float tangent[3], handedness;
    /* mapped: 0 off, 1 whole repeat, 2/3 tile repeat/clamp,
       4/5 tile repeat/clamp with XY normal and ambient visibility in B,
       6 planar reflection tile (Metal wave time in tangent.x) */
    float uv[2], mapped, occlusion;
    float uv_rect[4]; /* normalized atlas xy origin + zw span */
    float emission[3], alpha_cutoff; /* RGB additive radiance. 0 cutoff = opaque. */
} EngineVertex;
typedef struct EnginePointLight {
    float position[3], radius;
    float color[3], intensity;
} EnginePointLight;
/* Glow drawn over the lit world and below the overlay. Equal start and end make
   a disc facing the camera, otherwise a flat-ended line. Coverage is
   intensity * (1 - distance / radius)^2. Metal, Vulkan and Direct3D 12 only, other hosts ignore it. */
typedef struct EngineEffect {
    float start[3], radius; /* world units */
    float end[3], intensity;
    float color[3], opacity; /* sRGB. opacity 0 adds light, 1 blends over */
    float softness; /* world units over which a nearer surface hides it */
    float min_screen, max_screen; /* radius limits / frame height, 0 max = none */
    float reserved;
} EngineEffect;
#define ENGINE_MAX_EFFECTS 65536
enum EngineAntiAliasing { ENGINE_AA_OFF=0, ENGINE_AA_FXAA=1, ENGINE_AA_MSAA_2X=2, ENGINE_AA_MSAA_4X=4 };
typedef struct EngineScene {
    const EngineVertex *vertices;
    uint32_t vertex_count; /* zero disables the 3D pass */
    uint32_t shadow_size; /* 0 disables, otherwise power of two <=2048 */
    float view_projection[16], light_view_projection[16];
    float eye[3], ambient;
    float to_light[3], intensity;
    float light_color[3], reserved; /* EngineAntiAliasing, 0 default */
    float clear_rgb[3], pad; /* sRGB */
    EnginePointLight points[2];
} EngineScene;
/* A run of whole triangles in EngineScene.vertices. */
typedef struct EngineRange { uint32_t first, count; } EngineRange;
typedef struct EngineRect { int32_t x, y, w, h; } EngineRect;
/* A rectangle of `tint` (pixels null), or the `source` part of an RGBA8
   straight-alpha image stretched to `dest` with nearest sampling and multiplied
   by `tint`. Canvas pixels, clipped to `clip`, drawn in array order with "over"
   on the stored sRGB values. flags: 1 mirrors x, 2 mirrors y, 0x400 adds
   light instead, (SrcAlpha, One). A nonzero key
   names the image: upload again only when revision or size changes.
   Flag 0x800 is an anti-aliased solid shape (no pixels): dest holds its bounds,
   source, pitch and height its geometry in sixteenths of a pixel. A box is
   source = centre and half size, pitch = corner radius, height = stroke width
   (0 fills), turned by flags >> 16 in 65536ths of a turn, clockwise. With flag
   0x1000 it is a triangle: source = two corners, (pitch, height) = the third,
   and bits 16..18 anti-alias the sides 0-1, 1-2, 2-0.
   Flag 0x2000 turns a sprite about the middle of dest by flags >> 16. */
typedef struct EngineQuad {
    const uint8_t *pixels;
    uint64_t key;
    uint32_t revision, pitch, height, tint;
    EngineRect source, dest, clip;
    uint32_t flags, order;
} EngineQuad;
typedef struct EngineFrame {
    /* RGBA8 straight-alpha sRGB, tightly packed top-left, nearest overlay, may be null.
       Pointers remain valid until next update. Composite after optional 3D pass. */
    const uint8_t *rgba;
    uint32_t width, height;
    EngineScene scene;
    uint64_t next_event_sample; /* virtual host only, 0 if none */
    uint64_t end_sample_plus_one; /* exclusive PCM boundary + 1, 0 if unbounded */
    /* Optional repeating, tightly packed RGBA8 maps. RGB color is sRGB, all
       other channels linear. A = roughness (color), metallic (normal).
       The immutable pair has a nonzero key for native texture reuse. */
    const uint8_t *surface_color, *surface_normal;
    uint32_t surface_width, surface_height;
    uint64_t surface_key;
    const uint8_t *surface_aux; /* optional sRGB emission + linear opacity */
    const uint16_t *environment; /* little-endian RGBA16Float, w by 2*h atlas */
    uint32_t env_width, env_height; /* base image, w = 2*h */
    uint64_t env_key;
    float env_intensity, env_yaw; /* linear scale, radians */
    const EngineEffect *effects; /* drawn in order, only with a 3D pass */
    uint32_t effect_count;
    /* Leading vertices that keep their contents while the key and count stay the
       same. A renderer that still holds them can skip their upload. */
    uint32_t fixed_vertices;
    /* Runs that may reach the camera or the shadow map, in vertex order.
       A null pointer means every vertex. */
    const EngineRange *view_ranges, *shadow_ranges;
    uint32_t view_range_count, shadow_range_count;
    uint64_t fixed_key;
    /* When not null, draw these over a width x height canvas in place of rgba.
       The Switch (deko3d), macOS (Metal), Windows (wgpu) and web (WebGL2)
       hosts read them. Valid until next update. */
    const EngineQuad *quads;
    uint32_t quad_count, quad_reserved;
} EngineFrame;
typedef struct EngineApp {
    uint32_t abi, size;
    void *game; /* main-thread only */
    void *audio; /* serialized real-time callbacks only */
    /* Return 0 to stop, 1 to continue, negative on error. will_present is
       0 for audio substeps and updates without a drawable. Those updates
       advance state but must not append a profiling row or retain a picture. */
    int32_t (*update)(void *game, uint64_t now_ns, const EngineEvent *events,
                      uint32_t count, uint32_t will_present, EngineFrame *out);
    /* Interleaved stereo float32, 48000 Hz. playback_ns estimates presentation of first frame. */
    void (*mix)(void *audio, float *pcm, uint32_t frames, uint64_t playback_ns);
} EngineApp;
enum EngineDebugView {
    ENGINE_VIEW_LIT, ENGINE_VIEW_ALBEDO, ENGINE_VIEW_NORMAL, ENGINE_VIEW_ROUGHNESS,
    ENGINE_VIEW_METALLIC, ENGINE_VIEW_UV, ENGINE_VIEW_DEPTH, ENGINE_VIEW_SHADOW,
    ENGINE_VIEW_REFLECTION, ENGINE_VIEW_EMISSION, ENGINE_VIEW_OCCLUSION
};
/* KEYS: digits, Control, WASD and Q/E replace the lane keys. F sends TOGGLE_WALL.
   LOOK: with ui, hide and hold the pointer while active and send ENGINE_UI_LOOK. */
enum EngineKeypad {
    ENGINE_KEYPAD_KEYS = 1, ENGINE_KEYPAD_LOOK = 2, ENGINE_KEYPAD_PHYSICAL = 4
};
enum EngineCursor {
    ENGINE_CURSOR_ARROW, ENGINE_CURSOR_HAND, ENGINE_CURSOR_IBEAM, ENGINE_CURSOR_CROSSHAIR,
    ENGINE_CURSOR_RESIZE_HORIZONTAL, ENGINE_CURSOR_RESIZE_VERTICAL, ENGINE_CURSOR_HIDDEN
};
#if defined(_WIN32) || defined(__APPLE__) || defined(__wasm__)
/* Set the client-area cursor during the main-thread update callback. */
void engine_host_set_cursor(uint32_t cursor);
/* Set the mouse-look capture preference during the main-thread update callback. */
void engine_host_set_pointer_captured(uint32_t captured);
/* Set a fixed internal render extent for the live desktop window, or 0,0 for
   the host default. Requests are accepted during the update callback only. */
void engine_host_set_render_resolution(uint32_t width, uint32_t height);
static inline int engine_host_render_resolution_valid(uint32_t width, uint32_t height) {
    return (width == 0 && height == 0) ||
           (width >= 640 && width <= 7680 && height >= 360 && height <= 4320);
}
/* Pixel sizes of the monitor holding the window, as width,height pairs. The
   first pair is the panel's native size. Returns the number of pairs written,
   at most `capacity`, or 0 without a window. Update callback only. */
uint32_t engine_host_display_modes(uint32_t *pairs, uint32_t capacity);
/* Native pixel size of the window's drawable, or 0,0 without a window.
   Update callback only. */
void engine_host_window_pixels(uint32_t *width, uint32_t *height);
typedef struct EngineRenderViewport {
    uint32_t x, y, width, height;
} EngineRenderViewport;
/* Aspect-fit the fixed render extent in the window's native drawable.
   Zero render dimensions describe the full native drawable. */
static inline EngineRenderViewport engine_host_render_viewport(
    uint32_t draw_width, uint32_t draw_height, uint32_t render_width, uint32_t render_height
) {
    EngineRenderViewport result = {0, 0, draw_width, draw_height};
    if (!draw_width || !draw_height || !render_width || !render_height) return result;
    if ((uint64_t)draw_width * render_height > (uint64_t)draw_height * render_width) {
        result.width = (uint32_t)((uint64_t)draw_height * render_width / render_height);
        if (!result.width) result.width = 1;
        result.x = (draw_width - result.width) / 2;
    } else {
        result.height = (uint32_t)((uint64_t)draw_width * render_height / render_width);
        if (!result.height) result.height = 1;
        result.y = (draw_height - result.height) / 2;
    }
    return result;
}
#endif
#ifdef __SWITCH__
/* The Switch screen is 16:9, so only the height is used: 360 to 1080, and the
   width follows. 0,0 restores 1280x720. Call it during the update callback. */
void engine_host_set_render_resolution(uint32_t width, uint32_t height);
/* 1 in the dock (TV output), 0 handheld or tabletop. */
int engine_host_docked(void);
#endif
enum EngineHDR { ENGINE_HDR_SDR, ENGINE_HDR_AUTO, ENGINE_HDR_ON };
enum EngineOutput { ENGINE_OUTPUT_SDR, ENGINE_OUTPUT_EDR, ENGINE_OUTPUT_FLOAT };
/* Optional pre-zeroed per-frame capture, indexed by submitted frame, 0-based.
   Caller owns the array through return. Never store pointers or resize the array.
   Missing measurements stay zero. Times in ns, bytes never added across pools. */
typedef struct EngineSample {
    uint64_t start_ns, interval_ns, cpu_ns, wait_ns, update_ns, upload_ns, encode_ns, present_ns;
    uint64_t audio_ns, audio_calls, audio_max_ns, audio_frames;
    uint64_t gpu_ns, shadow_ns, world_ns, overlay_ns;
    uint64_t process_bytes, heap_bytes, gpu_bytes, upload_bytes;
    uint64_t vertices, draws, render_width, render_height;
} EngineSample;
typedef struct EngineOptions {
    uint32_t width, height;
    uint32_t max_frames; /* 0 until quit */
    uint32_t audio_frames; /* requested block e.g. 128 */
    const char *title;
    const char *capture_path; /* optional final PNG readback */
    uint32_t offscreen; /* 0 interactive, 1 virtual 60 Hz, 2 inactive live device test */
    uint32_t capture_frame_plus_one; /* virtual host, zero means final */
    EngineSample *samples; /* NULL disables per-frame profiling */
    uint32_t sample_capacity, debug_view;
    uint32_t hdr; /* EngineHDR. OFFSCREEN with ON uses a float target */
    float exposure_ev, hdr_headroom; /* 0 EV default. headroom only for offscreen */
    uint32_t split_passes; /* opt-in, measure separate GPU passes */
    const char *hdr_capture_path; /* optional PFM RGB float32 linear readback */
    const char *metal_trace_path; /* optional .gputrace on macOS */
    uint32_t ui; /* opt-in pointer, navigation and viewport events */
    uint32_t keypad; /* EngineKeypad bits. KEYS and LOOK require a desktop host. */
} EngineOptions;
typedef struct EngineStats {
    uint64_t frames, audio_frames, underruns, input_drops;
    uint64_t cpu_p95_ns, cpu_p99_ns, gpu_p95_ns, gpu_p99_ns;
    uint64_t peak_bytes, gpu_bytes;
    uint32_t output_mode, profile_count;
    float headroom, potential_headroom, peak_linear;
    uint32_t hdr_switches;
} EngineStats;
/* Silent video on a caller-owned clock. Implemented on macOS, Windows and Switch,
   call from the main thread. Open returns NULL when the file cannot be decoded. */
typedef struct EngineVideo EngineVideo;
EngineVideo *engine_video_open(const char *path, uint32_t width, uint32_t height);
uint64_t engine_video_duration_ns(const EngineVideo *video);
/* Never waits for the decoder. 1 wrote width x height RGBA8 pixels for time_ns,
   0 the previous picture still applies, -1 there is no picture yet. */
int32_t engine_video_frame(EngineVideo *video, uint64_t time_ns, uint8_t *rgba);
enum EngineVideoDecoder { ENGINE_VIDEO_CPU, ENGINE_VIDEO_HARDWARE, ENGINE_VIDEO_SYSTEM };
typedef struct EngineVideoStats {
    uint32_t decoder; /* EngineVideoDecoder */
    uint32_t decode_us; /* smoothed time to produce one picture, off the main thread */
    uint32_t decoded, skipped; /* pictures made, and made but never shown */
} EngineVideoStats;
void engine_video_stats(EngineVideo *video, EngineVideoStats *stats);
void engine_video_close(EngineVideo *video);
/* Ogg Opus or Vorbis in memory to 48 kHz interleaved stereo float. Switch only,
   and only when FFmpeg is linked. The bytes stay borrowed until close. */
typedef struct EngineOgg EngineOgg;
EngineOgg *engine_ogg_open(const uint8_t *data, size_t length);
/* Writes up to frames stereo frames. Fewer than asked means the stream ended
   or failed; -1 means it had already failed or nothing could be decoded. */
int64_t engine_ogg_read(EngineOgg *ogg, float *out, size_t frames);
void engine_ogg_close(EngineOgg *ogg);
/* Defined by each platform. Synchronous. Stop audio callbacks before returning. */
int32_t engine_host_run(const EngineApp *app, const EngineOptions *options, EngineStats *stats);
#if defined(__APPLE__)
/* Prime the live render extent before the first update and drawable. */
int32_t engine_host_run_with_resolution(const EngineApp *app, const EngineOptions *options,
                                        EngineStats *stats, uint32_t width, uint32_t height);
#endif
/* Defined by crates/game for the devkitPro entry point. Starts and runs the host. */
int32_t engine_main(int argc, char **argv);
#ifdef __cplusplus
}
#endif
#endif
