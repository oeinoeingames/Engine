#ifndef ENGINE_HOST_H
#define ENGINE_HOST_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
#define ENGINE_ABI 6
#define ENGINE_SAMPLE_RATE 48000
#define ENGINE_MAX_INPUTS 64
enum EngineAction {
    ENGINE_LANE_0 = 0, ENGINE_LANE_1, ENGINE_LANE_2, ENGINE_LANE_3,
    ENGINE_CONFIRM, ENGINE_BACK, ENGINE_PAUSE, ENGINE_TOGGLE_STAGE,
    ENGINE_QUIT, ENGINE_SUSPEND, ENGINE_RESUME, ENGINE_TOGGLE_WALL
};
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
       4/5 tile repeat/clamp with XY normal and ambient visibility in B */
    float uv[2], mapped, occlusion;
    float uv_rect[4]; /* normalized atlas xy origin + zw span */
    float emission[3], alpha_cutoff; /* RGB additive radiance. 0 cutoff = opaque. */
} EngineVertex;
typedef struct EnginePointLight {
    float position[3], radius;
    float color[3], intensity;
} EnginePointLight;
typedef struct EngineScene {
    const EngineVertex *vertices;
    uint32_t vertex_count; /* zero disables the 3D pass */
    uint32_t shadow_size; /* 0 disables, otherwise power of two <=2048 */
    float view_projection[16], light_view_projection[16];
    float eye[3], ambient;
    float to_light[3], intensity;
    float light_color[3], reserved;
    float clear_rgb[3], pad; /* sRGB */
    EnginePointLight points[2];
} EngineScene;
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
    const char *capture_path; /* macOS optional final GPU readback PNG */
    uint32_t offscreen; /* 0 interactive, 1 virtual 60 Hz, 2 inactive live device test */
    uint32_t capture_frame_plus_one; /* virtual host, zero means final */
    EngineSample *samples; /* NULL disables per-frame profiling */
    uint32_t sample_capacity, debug_view;
    uint32_t hdr; /* EngineHDR. OFFSCREEN with ON uses a float target */
    float exposure_ev, hdr_headroom; /* 0 EV default. headroom only for offscreen */
    uint32_t split_passes; /* opt-in, measure separate GPU passes */
    const char *hdr_capture_path; /* optional PFM RGB float32 linear readback */
    const char *metal_trace_path; /* optional .gputrace on macOS */
} EngineOptions;
typedef struct EngineStats {
    uint64_t frames, audio_frames, underruns, input_drops;
    uint64_t cpu_p95_ns, cpu_p99_ns, gpu_p95_ns, gpu_p99_ns;
    uint64_t peak_bytes, gpu_bytes;
    uint32_t output_mode, profile_count;
    float headroom, potential_headroom, peak_linear;
    uint32_t hdr_switches;
} EngineStats;
/* Defined by each platform. Synchronous. Stop audio callbacks before returning. */
int32_t engine_host_run(const EngineApp *app, const EngineOptions *options, EngineStats *stats);
/* Defined by crates/game for the devkitPro entry point. Starts and runs the host. */
int32_t engine_main(int argc, char **argv);
#ifdef __cplusplus
}
#endif
#endif
