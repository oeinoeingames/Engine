#include "engine_host.h"

#include <math.h>

enum { UI_WIDTH = 64, UI_HEIGHT = 36, PROFILE_ROWS = 8 };
static uint8_t ui[UI_WIDTH * UI_HEIGHT * 4];
static EngineSample profile[PROFILE_ROWS];

#ifndef ENGINE_2D_ONLY
enum { MAP_SIZE = 8, ENV_HEIGHT = 32, ENV_WIDTH = ENV_HEIGHT * 2 };
static uint8_t color[MAP_SIZE * MAP_SIZE * 4], normal[MAP_SIZE * MAP_SIZE * 4];
static uint8_t aux[MAP_SIZE * MAP_SIZE * 4];
static uint16_t environment[ENV_WIDTH * ENV_HEIGHT * 2 * 4];
static const EngineVertex triangle[] = {
    { .position = { -0.8f, -0.8f, 0.4f }, .roughness = 0.25f, .normal = { 0, 0, 1 },
      .metallic = 0.3f, .albedo = { 1, 0.13f, 0.15f }, .uv = { 0, 0 }, .mapped = 2,
      .uv_rect = { 0.125f, 0.125f, 0.75f, 0.75f }, .alpha_cutoff = 0.5f },
    { .position = { 0.8f, -0.8f, 0.4f }, .roughness = 0.55f, .normal = { 0, 0, 1 },
      .metallic = 0.1f, .albedo = { 0.1f, 1, 0.15f }, .uv = { 2, 0 }, .mapped = 2,
      .uv_rect = { 0.125f, 0.125f, 0.75f, 0.75f }, .alpha_cutoff = 0.5f },
    { .position = { 0.0f, 0.8f, 0.4f }, .roughness = 0.75f, .normal = { 0, 0, 1 },
      .albedo = { 0.1f, 0.15f, 1 }, .uv = { 1, 2 }, .mapped = 2,
      .uv_rect = { 0.125f, 0.125f, 0.75f, 0.75f }, .emission = { 0.05f, 0.1f, 0.3f },
      .alpha_cutoff = 0.5f },
};

static void create_textures(void) {
    for (unsigned y = 0; y < MAP_SIZE; ++y) {
        for (unsigned x = 0; x < MAP_SIZE; ++x) {
            unsigned i = (y * MAP_SIZE + x) * 4;
            color[i] = color[i + 1] = color[i + 2] = color[i + 3] = 255;
            normal[i] = normal[i + 1] = 128;
            normal[i + 2] = normal[i + 3] = 255;
            aux[i] = 108;
            aux[i + 1] = 180;
            aux[i + 2] = 255;
            aux[i + 3] = x >= 3 && x <= 4 && y >= 3 && y <= 4 ? 0 : 255;
        }
    }
    for (unsigned y = 0; y < ENV_HEIGHT * 2; ++y) {
        for (unsigned x = 0; x < ENV_WIDTH; ++x) {
            unsigned i = (y * ENV_WIDTH + x) * 4;
            // IEEE binary16 radiance, with both dim values and highlights above 1.
            environment[i] = x < ENV_WIDTH / 2 ? 0x3800 : 0x4000;
            environment[i + 1] = 0x3800;
            environment[i + 2] = y < ENV_HEIGHT / 2 ? 0x4100 : 0x3c00;
            environment[i + 3] = 0x3c00;
        }
    }
}
#endif

static int32_t update(void *game, uint64_t now, const EngineEvent *events,
                      uint32_t count, uint32_t will_present, EngineFrame *out) {
    (void)will_present;
    (void)game;
    (void)now;
    for (uint32_t i = 0; i < count; ++i) {
        if (events[i].pressed && (events[i].action == ENGINE_QUIT ||
                                  events[i].action == ENGINE_BACK)) return 0;
    }
    *out = (EngineFrame){
        .rgba = ui,
        .width = UI_WIDTH,
        .height = UI_HEIGHT,
        .scene = {
#ifndef ENGINE_2D_ONLY
            .vertices = triangle,
            .vertex_count = sizeof(triangle) / sizeof(triangle[0]),
            .shadow_size = 256,
            .view_projection = { 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1 },
            .light_view_projection = { 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1 },
            .eye = { 0, 0, 3 },
            .ambient = 0.2f,
            .to_light = { 0, 0, 1 },
            .intensity = 3.0f,
            .light_color = { 1, 1, 1 },
#endif
            .clear_rgb = { 0.1f, 0.12f, 0.15f },
        },
#ifndef ENGINE_2D_ONLY
        .surface_color = color,
        .surface_normal = normal,
        .surface_aux = aux,
        .surface_width = MAP_SIZE,
        .surface_height = MAP_SIZE,
        .surface_key = 1,
        .environment = environment,
        .env_width = ENV_WIDTH,
        .env_height = ENV_HEIGHT,
        .env_key = 1,
        .env_intensity = 1.0f,
#endif
    };
    return 1;
}

static void mix(void *audio, float *pcm, uint32_t frames, uint64_t playback) {
    (void)playback;
    uint32_t *sample = audio;
    for (uint32_t i = 0; i < frames; ++i) {
        float value = 0.035f * sinf((float)(*sample % 120) * (6.2831853f / 120.0f));
        ++*sample;
        pcm[i * 2] = pcm[i * 2 + 1] = value;
    }
}

int32_t engine_main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    for (unsigned y = 1; y < 7; ++y) {
        for (unsigned x = 1; x < 12; ++x) {
            uint8_t *pixel = &ui[(y * UI_WIDTH + x) * 4];
            pixel[0] = 255;
            pixel[1] = 190;
            pixel[2] = 28;
            pixel[3] = 160;
        }
    }
#ifndef ENGINE_2D_ONLY
    create_textures();
#endif
    uint32_t sample = 0;
    EngineApp app = { .abi = ENGINE_ABI, .size = sizeof(app), .audio = &sample,
                      .update = update, .mix = mix };
    EngineOptions options = {
        .audio_frames = 256, .max_frames = 300, .samples = profile,
        .sample_capacity = PROFILE_ROWS, .hdr = ENGINE_HDR_ON, .split_passes = 1,
    };
    EngineStats stats;
    int32_t result = engine_host_run(&app, &options, &stats);
    if (result != 0) return result;
    uint64_t expected_rows = stats.frames < PROFILE_ROWS ? stats.frames : PROFILE_ROWS;
    if (stats.output_mode != ENGINE_OUTPUT_SDR || stats.profile_count != expected_rows) return -10;
    if (expected_rows > 0 &&
        (profile[0].interval_ns != 0 || profile[0].draws == 0 || profile[0].render_height != 720))
        return -11;
#ifndef ENGINE_2D_ONLY
    if (expected_rows > 1 && profile[0].upload_bytes <= profile[1].upload_bytes) return -12;
#endif
    return 0;
}
