#import <CoreGraphics/CoreGraphics.h>
#import <Foundation/Foundation.h>
#import <ImageIO/ImageIO.h>
#import <Metal/Metal.h>
#include "engine_host.h"
#import "audio.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>

enum { Width = 127, Height = 73, Block = 128, SamplesPerFrame = 800 };

enum MaterialTest { MaterialDefault, MaterialCutout, MaterialRect, MaterialVisibility, MaterialReflect, MaterialBright };

typedef struct TestRun {
    uint64_t updates;
    uint64_t samples;
    uint32_t mixed;
    BOOL world;
    BOOL shadow;
    BOOL stop;
    BOOL badFrame;
    BOOL msaa;
    BOOL fxaa;
    enum MaterialTest material;
    const uint16_t *environment;
    float envYaw;
    const EngineEffect *effects;
    uint32_t effectCount;
    EngineVertex vertices[12];
    uint32_t fixed;
    const EngineRange *viewRanges, *shadowRanges;
    uint32_t viewRangeCount, shadowRangeCount;
    const EngineQuad *quads;
    uint32_t quadCount, quadW, quadH;
} TestRun;

static const uint8_t Overlay[] = {
    255, 0, 0, 255,    0, 255, 0, 255,
    255, 255, 255, 128,  0, 0, 0, 0
};

static const uint8_t EarlyFrame[] = {255, 0, 255, 255};
static const uint8_t WorldOverlay[4 * 4 * 4] = {0, 255, 255, 255};

static void add_quad(EngineVertex *output, float left, float right, float bottom, float top,
                     float z, float roughness, float metallic, const float color[3]) {
    const float xy[][2] = {
        {left, bottom}, {right, bottom}, {right, top},
        {left, bottom}, {right, top}, {left, top},
    };
    for (size_t i = 0; i < 6; ++i) {
        output[i] = (EngineVertex){
            .position = {xy[i][0], xy[i][1], z},
            .roughness = roughness,
            .normal = {0, 0, -1},
            .metallic = metallic,
            .albedo = {color[0], color[1], color[2]},
        };
    }
}

static int32_t update(void *user, uint64_t now, const EngineEvent *events,
                      uint32_t count, uint32_t will_present, EngineFrame *frame) {
    assert(will_present);
    TestRun *test = user;
    assert(events == NULL && count == 0);
    assert(now == test->updates * 1000000000 / 60);
    assert(test->samples == test->updates * SamplesPerFrame);
    if (test->stop && test->updates == 3) return 0;
    ++test->updates;
    frame->scene.clear_rgb[2] = 0.5;
    if (test->badFrame) {
        frame->rgba = Overlay;
        return 1;
    }
    if (test->quads) {
        frame->quads = test->quads;
        frame->quad_count = test->quadCount;
        frame->width = test->quadW;
        frame->height = test->quadH;
        return 1;
    }
    if (!test->world) {
        BOOL first = test->updates == 1;
        frame->rgba = first ? EarlyFrame : Overlay;
        frame->width = frame->height = first ? 1 : 2;
        return 1;
    }

    frame->rgba = WorldOverlay;
    frame->width = frame->height = 4;
    static const float ground[] = {0.55f, 0.4f, 0.2f};
    static const float block[] = {0.04f, 0.45f, 0.7f};
    add_quad(test->vertices, -0.9f, 0.9f, -0.8f, 0.8f, 0.65f, 0.65f, 0.0f, ground);
    add_quad(test->vertices + 6, -0.2f, 0.2f, -0.25f, 0.25f, 0.35f, 0.3f, 0.5f, block);
    EngineScene *scene = &frame->scene;
    scene->vertices = test->vertices;
    scene->vertex_count = 12;
    scene->reserved = test->msaa ? ENGINE_AA_MSAA_4X : test->fxaa ? ENGINE_AA_FXAA : ENGINE_AA_OFF;
    for (unsigned i = 0; i < 16; i += 5) {
        scene->view_projection[i] = 1;
        scene->light_view_projection[i] = 1;
    }
    scene->light_view_projection[8] = -0.7f;
    scene->shadow_size = test->shadow ? 256 : 0;
    scene->eye[2] = -3;
    scene->ambient = 0.08f;
    scene->to_light[0] = -0.57346f;
    scene->to_light[2] = -0.81923f;
    scene->intensity = 4;
    scene->light_color[0] = scene->light_color[1] = scene->light_color[2] = 1;
    if (test->material == MaterialCutout || test->material == MaterialRect || test->material == MaterialVisibility) {
        static const uint8_t base[] = {
            255, 0, 0, 255,  0, 255, 0, 255,  0, 0, 255, 255,  0, 0, 255, 255
        };
        static const uint8_t normal[] = {
            128, 128, 255, 255,  128, 128, 255, 255,  128, 128, 255, 255,  128, 128, 255, 255
        };
        static const uint8_t aux[] = {
            255, 255, 255, 255,  255, 255, 255, 0,  255, 255, 255, 255,  255, 255, 255, 255
        };
        frame->surface_color = base;
        static const uint8_t ao[] = {
            128, 128, 0, 255, 128, 128, 128, 255, 128, 128, 255, 255, 128, 128, 255, 255
        };
        frame->surface_normal = test->material == MaterialVisibility ? ao : normal;
        static const uint8_t halfCoverage[] = {
            255,255,255,128, 255,255,255,128, 255,255,255,128, 255,255,255,128
        };
        frame->surface_aux = test->msaa ? halfCoverage : aux;
        frame->surface_width = 4;
        frame->surface_height = 1;
        frame->surface_key = test->material == MaterialVisibility ? 3 : 1;
        for (NSUInteger i = 6; i < 12; ++i) {
            EngineVertex *v = &test->vertices[i];
            v->mapped = test->material == MaterialRect && i >= 9 ? 3 : 2;
            if (test->material == MaterialVisibility) {
                v->mapped = 4;
                v->occlusion = 0.50f;
            }
            v->uv[0] = 1.25f;
            v->uv[1] = 0.75f;
            v->uv_rect[0] = 0.25f;
            v->uv_rect[2] = 0.5f;
            v->uv_rect[3] = 1.0f;
            v->albedo[0] = v->albedo[1] = v->albedo[2] = 1.0f;
            v->alpha_cutoff = test->material == MaterialCutout ? 0.5f : 0;
        }
    }
    if (test->material == MaterialReflect) {
        frame->environment = test->environment;
        frame->env_width = 64;
        frame->env_height = 32;
        frame->env_intensity = 1;
        frame->env_yaw = test->envYaw;
        frame->env_key = 2;
        for (NSUInteger i = 6; i < 12; ++i) {
            EngineVertex *v = &test->vertices[i];
            v->albedo[0] = v->albedo[1] = v->albedo[2] = 1.0f;
            v->roughness = 0.5f;
            v->metallic = 1;
        }
    }
    if (test->material == MaterialBright) {
        for (NSUInteger i = 6; i < 12; ++i) test->vertices[i].emission[0] = 5.0f;
    }
    frame->fixed_vertices = test->fixed;
    frame->fixed_key = test->fixed ? 7 : 0;
    frame->view_ranges = test->viewRanges;
    frame->view_range_count = test->viewRangeCount;
    frame->shadow_ranges = test->shadowRanges;
    frame->shadow_range_count = test->shadowRangeCount;
    frame->effects = test->effects;
    frame->effect_count = test->effectCount;
    return 1;
}

static void mix(void *user, float *out, uint32_t frames, uint64_t playback) {
    TestRun *test = user;
    assert(test->updates == test->samples / SamplesPerFrame + 1);
    assert(playback == test->samples * 1000000000 / ENGINE_SAMPLE_RATE);
    uint32_t left = SamplesPerFrame - test->samples % SamplesPerFrame;
    assert(frames == MIN(Block, left));
    for (uint32_t i = 0; i < frames; ++i) {
        out[i * 2] = (i % 2 ? -0.2f : 0.2f);
        out[i * 2 + 1] = out[i * 2];
    }
    test->samples += frames;
    ++test->mixed;
}

static NSString *capture(TestRun test, NSString *directory, NSString *filename) {
    NSString *path = [directory stringByAppendingPathComponent:filename];
    EngineApp app = {
        .abi = ENGINE_ABI, .size = sizeof(app), .game = &test, .audio = &test,
        .update = update, .mix = mix
    };
    EngineOptions options = {
        .width = Width, .height = Height, .max_frames = test.stop ? 0 : 4,
        .offscreen = 1, .audio_frames = Block, .capture_path = path.fileSystemRepresentation
    };
    EngineStats stats;
    assert(engine_host_run(&app, &options, &stats) == 0);
    assert(stats.frames == (test.stop ? 3 : 4));
    assert(stats.audio_frames == stats.frames * SamplesPerFrame);
    assert(stats.audio_frames == test.samples && test.mixed == stats.frames * 7);
    assert(stats.underruns == 0 && stats.input_drops == 0);
    assert(stats.cpu_p95_ns > 0 && stats.cpu_p99_ns >= stats.cpu_p95_ns);
    assert(stats.gpu_p95_ns > 0 && stats.gpu_p99_ns >= stats.gpu_p95_ns);
    assert(stats.peak_bytes > 0 && stats.gpu_bytes > 0);
    printf("%s: %llu frames, %llu audio frames, CPU p95 %.3f ms, GPU p95 %.3f ms\n",
           filename.UTF8String, stats.frames, stats.audio_frames,
           stats.cpu_p95_ns / 1e6, stats.gpu_p95_ns / 1e6);
    return path;
}

typedef struct Pixel { uint8_t r, g, b, a; } Pixel;

static void read_pixels(NSString *path, Pixel pixels[Height][Width]) {
    NSURL *url = [NSURL fileURLWithPath:path];
    CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
    assert(source);
    CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
    assert(image && CGImageGetWidth(image) == Width && CGImageGetHeight(image) == Height);
    CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef context = CGBitmapContextCreate(pixels, Width, Height, 8, Width * sizeof(Pixel),
                                                  srgb, (CGBitmapInfo)kCGImageAlphaPremultipliedLast);
    assert(context);
    CGContextDrawImage(context, CGRectMake(0, 0, Width, Height), image);
    CGContextRelease(context);
    CGColorSpaceRelease(srgb);
    CGImageRelease(image);
    CFRelease(source);
}

static void test_2d(NSString *path) {
    Pixel pixels[Height][Width] = {0};
    read_pixels(path, pixels);
    Pixel red = pixels[10][10], green = pixels[10][100];
    Pixel blend = pixels[60][10], clear = pixels[60][100];
    printf("2D samples: (%u,%u,%u) (%u,%u,%u) (%u,%u,%u) (%u,%u,%u)\n",
           red.r, red.g, red.b, green.r, green.g, green.b, blend.r, blend.g, blend.b,
           clear.r, clear.g, clear.b);
    assert(red.r == 255 && red.g == 0 && red.b == 0);
    assert(green.r == 0 && green.g == 255 && green.b == 0);
    assert(abs((int)blend.r - 188) <= 1 && abs((int)blend.g - 188) <= 1);
    assert(abs((int)blend.b - 205) <= 1);
    assert(clear.r == 0 && clear.g == 0 && abs((int)clear.b - 128) <= 1);
}

// GPU quads: a solid red fill, then the 2x2 image over it. The image's opaque
// corners win, its half-alpha white texel blends in gamma space (white over red
// is 255,128,128, not the lighter linear-space mix), and its transparent texel
// lets the red underneath show through.
static void test_quads(NSString *directory) {
    static const EngineQuad quads[] = {
        {.dest = {0, 0, 2, 2}, .clip = {0, 0, 2, 2}, .tint = 0xff0000ffu}, /* solid red */
        {.pixels = Overlay, .pitch = 2, .height = 2, .tint = 0xffffffffu,
         .source = {0, 0, 2, 2}, .dest = {0, 0, 2, 2}, .clip = {0, 0, 2, 2}},
    };
    NSString *path = capture((TestRun){.quads = quads, .quadCount = 2, .quadW = 2, .quadH = 2, .stop = YES},
                             directory, @"quads.png");
    Pixel pixels[Height][Width] = {0};
    read_pixels(path, pixels);
    Pixel red = pixels[10][10], green = pixels[10][100];
    Pixel blend = pixels[60][10], through = pixels[60][100];
    printf("quad samples: (%u,%u,%u) (%u,%u,%u) (%u,%u,%u) (%u,%u,%u)\n",
           red.r, red.g, red.b, green.r, green.g, green.b, blend.r, blend.g, blend.b,
           through.r, through.g, through.b);
    assert(red.r == 255 && red.g == 0 && red.b == 0);
    assert(green.r == 0 && green.g == 255 && green.b == 0);
    // Gamma-space over: 255*0.5 + {255,0,0}*0.5 per channel.
    assert(abs((int)blend.r - 255) <= 1 && abs((int)blend.g - 128) <= 2 && abs((int)blend.b - 128) <= 2);
    assert(through.r == 255 && through.g == 0 && through.b == 0);

    // Additive light: half-alpha blue over red gives magenta, an opaque quad
    // drawn afterwards covers it, and the image adds its texels.
    static const EngineQuad light[] = {
        {.dest = {0, 0, 2, 2}, .clip = {0, 0, 2, 2}, .tint = 0xff0000ffu},
        {.dest = {0, 0, 2, 2}, .clip = {0, 0, 2, 2}, .tint = 0x80ff0000u, .flags = 0x400},
        {.dest = {1, 0, 1, 1}, .clip = {0, 0, 2, 2}, .tint = 0xff00ff00u},
        {.pixels = Overlay, .pitch = 2, .height = 2, .tint = 0xffffffffu, .flags = 0x400,
         .source = {0, 1, 1, 1}, .dest = {1, 1, 1, 1}, .clip = {0, 0, 2, 2}},
    };
    path = capture((TestRun){.quads = light, .quadCount = 4, .quadW = 2, .quadH = 2, .stop = YES},
                   directory, @"additive.png");
    read_pixels(path, pixels);
    Pixel lit = pixels[10][10], covered = pixels[10][100], corner = pixels[60][10];
    Pixel sprite = pixels[60][100];
    printf("additive samples: (%u,%u,%u) (%u,%u,%u) (%u,%u,%u) (%u,%u,%u)\n",
           lit.r, lit.g, lit.b, covered.r, covered.g, covered.b, corner.r, corner.g, corner.b,
           sprite.r, sprite.g, sprite.b);
    assert(lit.r == 255 && lit.g == 0 && abs((int)lit.b - 128) <= 1);
    assert(covered.r == 0 && covered.g == 255 && covered.b == 0);
    /* The bottom-left texel is half-alpha white. */
    assert(sprite.r == 255 && abs((int)sprite.g - 128) <= 2 && sprite.b == 255);
    assert(corner.r == 255 && corner.g == 0 && abs((int)corner.b - 128) <= 1);
}

static void test_shadow(NSString *shadowPath, NSString *litPath) {
    Pixel shadow[Height][Width] = {0}, lit[Height][Width] = {0};
    read_pixels(shadowPath, shadow);
    read_pixels(litPath, lit);
    Pixel behind = shadow[36][83], noShadow = lit[36][83], outside = shadow[36][103];
    // WorldOverlay is opaque cyan only in its top-left texel; stretched 4x4 to
    // the frame, bilinear sampling keeps that texel pure near the corner and
    // fades it out by the second texel. Sample inside the pure region so the
    // check does not depend on where a given GPU's filter crosses the boundary.
    Pixel block = shadow[36][63], overlay = shadow[4][4];
    printf("3D samples: shadow red %u, no-shadow red %u, outside red %u, block blue %u\n",
           behind.r, noShadow.r, outside.r, block.b);
    assert(behind.r + 35 < noShadow.r);
    assert(abs((int)outside.r - noShadow.r) <= 5);
    assert(block.b > block.r + 30);
    assert(overlay.r == 0 && overlay.g == 255 && overlay.b == 255);
}

static EngineStats fixture(TestRun test, EngineOptions options) {
    EngineApp app = {.abi = ENGINE_ABI, .size = sizeof(app), .game = &test,
                     .audio = &test, .update = update, .mix = mix};
    options.width = Width;
    options.height = Height;
    options.offscreen = 1;
    options.max_frames = options.max_frames ?: 1;
    options.audio_frames = Block;
    EngineStats stats;
    assert(engine_host_run(&app, &options, &stats) == 0);
    return stats;
}

static Pixel read_pixel(NSString *path, unsigned x, unsigned y) {
    Pixel pixels[Height][Width] = {0};
    read_pixels(path, pixels);
    return pixels[y][x];
}

static void test_profile(NSString *directory, NSString *legacy) {
    NSString *path = [directory stringByAppendingPathComponent:@"shadow-split.png"];
    EngineSample samples[5] = {0};
    samples[4].audio_frames = 93;
    EngineOptions options = {.max_frames = 5, .samples = samples, .sample_capacity = 4,
                             .split_passes = 1, .capture_path = path.fileSystemRepresentation};
    EngineStats stats = fixture((TestRun){.world = YES, .shadow = YES}, options);
    assert(stats.frames == 5 && stats.profile_count == 4 && samples[4].audio_frames == 93);
    // An available slot or a tiny callback can complete within a single
    // mach_absolute_time tick. Preserve real zeros and check aggregate coverage.
    uint64_t waitNS = 0, updateNS = 0, audioNS = 0;
    for (size_t i = 0; i < 4; ++i) {
        const EngineSample *row = &samples[i];
        assert(row->start_ns && row->cpu_ns >= row->update_ns + row->upload_ns + row->encode_ns);
        waitNS += row->wait_ns;
        updateNS += row->update_ns;
        audioNS += row->audio_max_ns;
        assert(row->upload_ns && row->encode_ns && !row->present_ns);
        assert(row->interval_ns == (i ? row->start_ns - samples[i - 1].start_ns : 0));
        assert(row->audio_frames == 800 && row->audio_calls == 7 && row->audio_ns >= row->audio_max_ns);
        assert(row->process_bytes && row->heap_bytes && row->gpu_bytes);
        assert(row->draws == 3 && row->vertices == 12 && row->render_width == Width && row->render_height == Height);
        assert(row->upload_bytes >= 12 * sizeof(EngineVertex) + sizeof(WorldOverlay));
        assert(row->shadow_ns && row->world_ns && row->overlay_ns);
        assert(row->gpu_ns == row->shadow_ns + row->world_ns + row->overlay_ns);
    }
    printf("profile wait %llu ns, update %llu ns, sum of audio peaks %llu ns\n", waitNS, updateNS, audioNS);
    assert(waitNS && updateNS && audioNS);
    printf("split GPU ns: %llu shadow, %llu world, %llu overlay\n",
           samples[3].shadow_ns, samples[3].world_ns, samples[3].overlay_ns);
    assert([[NSData dataWithContentsOfFile:legacy] isEqual:[NSData dataWithContentsOfFile:path]]);

    path = [directory stringByAppendingPathComponent:@"overlay-first.png"];
    EngineSample first = {0};
    options = (EngineOptions){.max_frames = 3, .samples = &first, .sample_capacity = 1,
                              .capture_frame_plus_one = 1, .capture_path = path.fileSystemRepresentation};
    stats = fixture((TestRun){0}, options);
    assert(stats.frames == 3 && stats.profile_count == 1 && first.draws == 1);
    assert(first.gpu_ns && !first.shadow_ns && !first.world_ns && !first.overlay_ns);
    assert(first.upload_bytes == sizeof(EarlyFrame) && first.vertices == 0);
    Pixel early = read_pixel(path, Width / 2, Height / 2);
    assert(early.r == 255 && early.g == 0 && early.b == 255);
}

static void test_materials(NSString *directory, NSString *unoccluded) {
    NSString *path = [directory stringByAppendingPathComponent:@"cutout.png"];
    EngineSample samples[2] = {0};
    EngineOptions options = {.capture_path = path.fileSystemRepresentation, .max_frames = 2,
                             .samples = samples, .sample_capacity = 2};
    fixture((TestRun){.world = YES, .shadow = YES, .material = MaterialCutout}, options);
    Pixel cut = read_pixel(path, 63, 36), shadow = read_pixel(path, 83, 36);
    Pixel lit = read_pixel(unoccluded, 83, 36);
    assert(cut.r > cut.b && abs((int)shadow.r - lit.r) <= 2);
    assert(samples[0].upload_bytes == samples[1].upload_bytes + 4 * 4 * 3 + 16);

    if ([MTLCreateSystemDefaultDevice() supportsTextureSampleCount:4]) {
        path = [directory stringByAppendingPathComponent:@"coverage.png"];
        options.capture_path = path.fileSystemRepresentation;
        fixture((TestRun){.world = YES, .msaa = YES, .material = MaterialCutout}, options);
        Pixel edge = read_pixel(path, 63, 36);
        // Half the samples retain the red ground, half see the green cutout.
        assert(edge.r > 40 && edge.r < cut.r && edge.g > 80);
    }
    // FXAA only touches world color. A separate profiling pass and a
    // combined frame must preserve the same opaque overlay.
    for (int split = 0; split < 2; ++split) {
        path = [directory stringByAppendingPathComponent:split ? @"aa-split.png" : @"aa.png"];
        options.capture_path = path.fileSystemRepresentation;
        options.split_passes = split;
        fixture((TestRun){.world = YES, .fxaa = YES}, options);
        assert(samples[1].draws == 3);
        Pixel ui = read_pixel(path, 5, 5);
        assert(!ui.r && ui.g == 255 && ui.b == 255);
    }
    NSString *combined = [directory stringByAppendingPathComponent:@"aa.png"];
    assert([[NSData dataWithContentsOfFile:combined] isEqual:[NSData dataWithContentsOfFile:path]]);
    path = [directory stringByAppendingPathComponent:@"atlas-albedo.png"];
    options = (EngineOptions){.capture_path = path.fileSystemRepresentation, .debug_view = ENGINE_VIEW_ALBEDO};
    fixture((TestRun){.world = YES, .material = MaterialRect}, options);
    Pixel repeat = read_pixel(path, 70, 38), clamp = read_pixel(path, 58, 33);
    assert(repeat.r == 0 && repeat.g == 255 && repeat.b == 0);
    assert(clamp.r == 0 && clamp.g <= 3 && clamp.b == 255);
    printf("cutout removed block and its shadow. Atlas repeat G=%u and clamp B=%u\n", repeat.g, clamp.b);
}

// The block sits at depth 0.35 and the ground at 0.65. The projection is the
// identity, so a disc at 0.5 is behind the block and in front of the ground.
static void test_effects(NSString *directory) {
    EngineEffect effects[] = {
        {.start = {0.2f, 0, 0.5f}, .end = {0.2f, 0, 0.5f}, .radius = 0.5f, .intensity = 1,
         .color = {0, 0, 1}, .opacity = 1, .softness = 0.05f},
        {.start = {-0.8f, -0.6f, 0.5f}, .end = {0.8f, -0.6f, 0.5f}, .radius = 0.1f, .intensity = 1,
         .color = {0, 0, 1}, .softness = 0.05f},
    };
    NSString *path = [directory stringByAppendingPathComponent:@"effects-off.png"];
    EngineSample sample = {0};
    EngineOptions options = {.capture_path = path.fileSystemRepresentation, .samples = &sample, .sample_capacity = 1};
    fixture((TestRun){.world = YES}, options);
    Pixel block = read_pixel(path, 70, 36), ground = read_pixel(path, 80, 36), line = read_pixel(path, 63, 58);
    uint64_t draws = sample.draws;
    // Off, FXAA and MSAA reach depth through different attachments.
    for (int mode = 0; mode < 3; ++mode) {
        NSData *combined = nil;
        for (uint32_t split = 0; split < 2; ++split) {
            path = [directory stringByAppendingPathComponent:
                [NSString stringWithFormat:@"effects-%d-%u.png", mode, split]];
            options.capture_path = path.fileSystemRepresentation;
            options.split_passes = split;
            fixture((TestRun){.world = YES, .fxaa = mode == 1, .msaa = mode == 2,
                              .effects = effects, .effectCount = 2}, options);
            assert(sample.draws == draws + 1 + (mode == 1));
            Pixel hidden = read_pixel(path, 70, 36), lit = read_pixel(path, 80, 36);
            Pixel added = read_pixel(path, 63, 58), ui = read_pixel(path, 5, 5);
            assert(abs((int)hidden.b - block.b) <= 2 && abs((int)hidden.r - block.r) <= 2);
            assert(lit.b > ground.b + 40 && lit.r + 10 < ground.r);
            assert(added.b > line.b + 40 && abs((int)added.r - line.r) <= 2);
            assert(!ui.r && ui.g == 255 && ui.b == 255);
            NSData *bytes = [NSData dataWithContentsOfFile:path];
            assert(!split || [bytes isEqual:combined]);
            combined = bytes;
        }
    }
    puts("effects: hidden by the block, blended and added over the ground, below the overlay");
}

static void test_ranges(NSString *directory, NSString *shadow, NSString *lit) {
    static const EngineRange all[] = {{0, 6}, {6, 6}}, ground[] = {{0, 6}};
    // Runs that cover everything and kept vertices must not change a pixel.
    TestRun run = {.world = YES, .shadow = YES, .fixed = 6, .viewRanges = all, .viewRangeCount = 2,
                   .shadowRanges = all, .shadowRangeCount = 2};
    NSString *path = capture(run, directory, @"ranges.png");
    assert([[NSData dataWithContentsOfFile:path] isEqual:[NSData dataWithContentsOfFile:shadow]]);
    // The camera and shadow lists are independent.
    run.viewRanges = ground;
    run.viewRangeCount = 1;
    path = capture(run, directory, @"ranges-shadow-only.png");
    Pixel block = read_pixel(shadow, 63, 36), open = read_pixel(path, 63, 36);
    assert(block.b > block.r && open.r > open.b);
    Pixel cast = read_pixel(path, 83, 36), bright = read_pixel(lit, 83, 36);
    assert(cast.r + 30 < bright.r);
    // Later frames upload only the vertices that can change.
    EngineSample samples[4] = {0};
    path = [directory stringByAppendingPathComponent:@"ranges-upload.png"];
    EngineOptions options = {.capture_path = path.fileSystemRepresentation, .samples = samples,
                             .sample_capacity = 4, .max_frames = 4};
    run.viewRanges = NULL;
    fixture(run, options);
    assert(samples[0].upload_bytes - samples[3].upload_bytes >= 6 * sizeof(EngineVertex));
    // Runs outside the vertex buffer are refused.
    static const EngineRange outside[] = {{6, 9}};
    TestRun bad = {.world = YES, .viewRanges = outside, .viewRangeCount = 1};
    EngineApp app = {.abi = ENGINE_ABI, .size = sizeof(app), .game = &bad, .update = update};
    EngineOptions once = {.width = Width, .height = Height, .max_frames = 1, .offscreen = 1};
    EngineStats stats;
    assert(engine_host_run(&app, &once, &stats) < 0);
    puts("ranges: same picture, separate shadow list, fixed vertices uploaded once per slot");
}

static void fill_environment(_Float16 *atlas) {
    for (unsigned i = 0; i < 6; ++i) {
        unsigned w = 64 >> i, h = 32 >> i, top = 64 - 2 * h;
        for (unsigned y = 0; y < h; ++y) {
            for (unsigned x = 0; x < w; ++x) {
                _Float16 *dst = atlas + ((y + top) * 64 + x) * 4;
                dst[i == 2 ? (x < w / 2 ? 0 : 2) : (i == 3 ? 1 : 2)] = 1;
                dst[3] = 1;
            }
        }
    }
}

static void test_environment(NSString *directory) {
    _Float16 atlas[64 * 64 * 4] = {0};
    fill_environment(atlas);
    NSString *path = [directory stringByAppendingPathComponent:@"reflection.png"];
    NSString *yaw = [directory stringByAppendingPathComponent:@"reflection-yaw.png"];
    EngineOptions options = {.capture_path = path.fileSystemRepresentation, .debug_view = ENGINE_VIEW_REFLECTION};
    TestRun scene = {.world = YES, .material = MaterialReflect, .environment = (const uint16_t *)atlas};
    fixture(scene, options);
    options.capture_path = yaw.fileSystemRepresentation;
    scene.envYaw = 3.14159265359f;
    fixture(scene, options);
    Pixel a = read_pixel(path, 63, 36), b = read_pixel(yaw, 63, 36);
    assert(a.b == 0 && a.r > 100 && abs((int)a.r - a.g) <= 2);
    assert(b.r == 0 && b.b > 100 && abs((int)b.b - b.g) <= 2);
    printf("reflection roughness blend RGB=%u,%u,%u and after yaw %u,%u,%u\n",
           a.r, a.g, a.b, b.r, b.g, b.b);
}

static void test_debug_views(NSString *directory) {
    const struct {
        uint32_t view;
        NSString *name;
        unsigned x, y;
        Pixel expected;
    } tests[] = {
        {ENGINE_VIEW_NORMAL,    @"normal.png",    63, 36, {188, 188, 0, 255}},
        {ENGINE_VIEW_ROUGHNESS, @"roughness.png", 63, 36, {149, 149, 149, 255}},
        {ENGINE_VIEW_METALLIC,  @"metallic.png",  63, 36, {188, 188, 188, 255}},
        {ENGINE_VIEW_UV,        @"uv.png",        63, 36, {137, 225, 0, 255}},
        {ENGINE_VIEW_DEPTH,     @"depth.png",     63, 36, {160, 160, 160, 255}},
        {ENGINE_VIEW_SHADOW,    @"visibility.png",83, 36, {0, 0, 0, 255}},
        {ENGINE_VIEW_OCCLUSION, @"visibility-ao.png", 63, 36, {137, 137, 137, 255}},
        {ENGINE_VIEW_EMISSION,  @"emission.png",  63, 36, {253, 0, 0, 255}},
    };
    for (NSUInteger i = 0; i < sizeof(tests) / sizeof(*tests); ++i) {
        NSString *path = [directory stringByAppendingPathComponent:tests[i].name];
        EngineOptions options = {.capture_path = path.fileSystemRepresentation, .debug_view = tests[i].view};
        enum MaterialTest material = tests[i].view == ENGINE_VIEW_UV ? MaterialRect :
            tests[i].view == ENGINE_VIEW_OCCLUSION ? MaterialVisibility : MaterialBright;
        fixture((TestRun){.world = YES, .shadow = YES, .material = material}, options);
        Pixel pixel = read_pixel(path, tests[i].x, tests[i].y);
        Pixel expected = tests[i].expected;
        assert(abs((int)pixel.r - expected.r) <= 3 && abs((int)pixel.g - expected.g) <= 3 &&
               abs((int)pixel.b - expected.b) <= 3);
    }
}

static float pfm_pixel(NSString *path, unsigned x, unsigned y) {
    NSData *bytes = [NSData dataWithContentsOfFile:path];
    NSData *header = [[NSString stringWithFormat:@"PF\n%d %d\n-1.0\n", Width, Height]
        dataUsingEncoding:NSUTF8StringEncoding];
    assert(bytes.length == header.length + Width * Height * 3 * sizeof(float));
    assert([[bytes subdataWithRange:NSMakeRange(0, header.length)] isEqual:header]);
    uint32_t bits;
    size_t offset = header.length + ((Height - 1 - y) * Width + x) * 3 * sizeof(float);
    memcpy(&bits, (const uint8_t *)bytes.bytes + offset, sizeof(bits));
    bits = CFSwapInt32LittleToHost(bits);
    float value;
    memcpy(&value, &bits, sizeof(value));
    return value;
}

static void test_hdr(NSString *directory) {
    NSString *path = [directory stringByAppendingPathComponent:@"hdr-preview.png"];
    NSString *pfm = [directory stringByAppendingPathComponent:@"hdr.pfm"];
    NSString *sdr = [directory stringByAppendingPathComponent:@"sdr.pfm"];
    EngineOptions options = {.capture_path = path.fileSystemRepresentation,
                             .hdr_capture_path = pfm.fileSystemRepresentation,
                             .hdr = ENGINE_HDR_ON, .hdr_headroom = 4, .exposure_ev = 1};
    EngineStats stats = fixture((TestRun){.world = YES, .material = MaterialBright}, options);
    assert(stats.output_mode == ENGINE_OUTPUT_FLOAT && stats.headroom == 4 && stats.potential_headroom == 4);
    float highlight = pfm_pixel(pfm, 63, 36);
    assert(highlight > 3 && highlight <= 4 && stats.peak_linear >= highlight && stats.peak_linear <= 4);
    assert(read_pixel(path, 63, 36).r == 255);
    options = (EngineOptions){.hdr_capture_path = sdr.fileSystemRepresentation, .hdr = ENGINE_HDR_AUTO};
    stats = fixture((TestRun){.world = YES, .material = MaterialBright}, options);
    assert(stats.output_mode == ENGINE_OUTPUT_SDR && stats.headroom == 1 && stats.peak_linear <= 1);
    assert(pfm_pixel(sdr, 63, 36) <= 1);
    printf("offscreen HDR RGBA16Float highlight %.3f\n", highlight);
}

static void test_trace(NSString *directory) {
    if (!getenv("ENGINE_MAC_TEST_TRACE")) return;
    NSString *path = [directory stringByAppendingPathComponent:@"native-test.gputrace"];
    if ([NSFileManager.defaultManager fileExistsAtPath:path]) {
        NSString *filename = [NSUUID.UUID.UUIDString stringByAppendingPathExtension:@"gputrace"];
        path = [directory stringByAppendingPathComponent:filename];
    }
    TestRun test = {0};
    EngineApp app = {.abi = ENGINE_ABI, .size = sizeof(app), .game = &test, .update = update};
    EngineOptions options = {.width = Width, .height = Height, .max_frames = 1,
                             .offscreen = 1, .metal_trace_path = path.fileSystemRepresentation};
    EngineStats stats;
    int32_t status = engine_host_run(&app, &options, &stats);
    if ([MTLCaptureManager.sharedCaptureManager supportsDestination:MTLCaptureDestinationGPUTraceDocument]) {
        assert(status == 0 && stats.frames == 1 && [NSFileManager.defaultManager fileExistsAtPath:path]);
        printf("saved Metal command trace to %s\n", path.fileSystemRepresentation);
    } else {
        assert(status < 0 && stats.frames == 0);
        printf("Metal trace destination unavailable\n");
    }
}

typedef struct TestCallback {
    uint64_t playback;
    uint32_t offset;
    uint32_t calls;
} TestCallback;

static void mix_callback(void *user, float *out, uint32_t frames, uint64_t playback) {
    TestCallback *test = user;
    assert(frames <= Block);
    assert(playback == test->playback + mac_samples_ns(test->offset));
    for (uint32_t i = 0; i < frames; ++i) {
        out[2 * i] = (float)(test->offset + i) / 256;
        out[2 * i + 1] = -out[2 * i];
    }
    test->offset += frames;
    ++test->calls;
}

static void test_audio_callback(void) {
    TestCallback test = {.playback = 1010000000};
    MacAudioContext audio = {
        .mix = mix_callback, .user = &test, .clock = {1, 1}, .latencyNS = 10000000, .block = Block
    };
    atomic_init(&audio.frames, 0);
    atomic_init(&audio.underruns, 0);
    float stereo[512] = {0};
    AudioBufferList buffers = {
        .mNumberBuffers = 1,
        .mBuffers = {{.mNumberChannels = 2, .mDataByteSize = sizeof(stereo), .mData = stereo}}
    };
    AudioUnitRenderActionFlags flags = 0;
    AudioTimeStamp time = {
        .mHostTime = 1000000000, .mSampleTime = 0,
        .mFlags = kAudioTimeStampHostTimeValid | kAudioTimeStampSampleTimeValid
    };

    assert(mac_audio_render(&audio, &flags, &time, 0, 256, &buffers) == noErr);
    assert(flags == 0 && audio.frames == 256 && audio.underruns == 0);
    assert(test.calls == 2 && test.offset == 256);
    for (unsigned i = 0; i < 256; ++i) {
        assert(stereo[2 * i] == (float)i / 256 && stereo[2 * i + 1] == -(float)i / 256);
    }

    time.mSampleTime = 512;
    time.mHostTime += mac_samples_ns(512);
    test.playback = time.mHostTime + audio.latencyNS;
    test.offset = 0;
    assert(mac_audio_render(&audio, &flags, &time, 0, 16, &buffers) == noErr);
    assert(audio.frames == 272 && audio.underruns == 1 && test.calls == 3);

    buffers.mBuffers[0].mNumberChannels = 1;
    assert(mac_audio_render(&audio, &flags, &time, 0, 16, &buffers) == noErr);
    assert(audio.frames == 272 && audio.underruns == 2 && test.calls == 3);
    assert(flags & kAudioUnitRenderAction_OutputIsSilence);
    for (unsigned i = 0; i < 512; ++i) assert(stereo[i] == 0);
}

int main(int argc, const char *argv[]) {
    assert(argc == 2);
    @autoreleasepool {
        test_audio_callback();
        NSString *directory = [NSString stringWithUTF8String:argv[1]];
        NSString *overlay = capture((TestRun){.stop = YES}, directory, @"overlay.png");
        NSString *repeat = capture((TestRun){.stop = YES}, directory, @"overlay-repeat.png");
        assert([[NSData dataWithContentsOfFile:overlay] isEqual:[NSData dataWithContentsOfFile:repeat]]);
        test_2d(overlay);
        test_quads(directory);
        NSString *shadow = capture((TestRun){.world = YES, .shadow = YES}, directory, @"shadow.png");
        NSString *shadowRepeat = capture((TestRun){.world = YES, .shadow = YES}, directory, @"shadow-repeat.png");
        assert([[NSData dataWithContentsOfFile:shadow] isEqual:[NSData dataWithContentsOfFile:shadowRepeat]]);
        NSString *lit = capture((TestRun){.world = YES}, directory, @"unoccluded.png");
        test_shadow(shadow, lit);
        test_profile(directory, shadow);
        test_materials(directory, lit);
        test_effects(directory);
        test_ranges(directory, shadow, lit);
        test_environment(directory);
        test_debug_views(directory);
        test_hdr(directory);
        test_trace(directory);

        TestRun test = {.badFrame = YES};
        EngineApp app = {.abi = ENGINE_ABI, .size = sizeof(app), .game = &test, .update = update};
        EngineOptions options = {.width = Width, .height = Height, .max_frames = 1, .offscreen = 1};
        EngineStats stats;
        assert(engine_host_run(&app, &options, &stats) < 0 && stats.frames == 0);
        app.abi = 0;
        assert(engine_host_run(&app, &options, &stats) < 0 && stats.frames == 0);
    }
    return 0;
}
