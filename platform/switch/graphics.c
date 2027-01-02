#include "graphics.h"
#include "quads.h"
#include "resolution.h"

#include <deko3d.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <switch.h>

enum {
    DEFAULT_WIDTH = 1280,
    DEFAULT_HEIGHT = 720,
    SCREEN_COUNT = 2,
    COMMAND_BYTES = 64 * 1024,
    CODE_BYTES = 128 * 1024,
    UI_IMAGE_SLOT = 0,
    SHADOW_IMAGE_SLOT = 1,
    WORLD_IMAGE_SLOT = 2,
    ALBEDO_IMAGE_SLOT = 3,
    NORMAL_IMAGE_SLOT = 4,
    AUX_IMAGE_SLOT = 5,
    ENV_IMAGE_SLOT = 6,
    QUAD_IMAGE_SLOT = 7,
    IMAGE_COUNT = QUAD_IMAGE_SLOT + QUAD_IMAGES,
    SAMPLER_COUNT = 3,
    UNIFORM_BYTES = 2 * DK_UNIFORM_BUF_ALIGNMENT,
    COUNTER_OFFSET = UNIFORM_BYTES,
    IMAGE_DESCRIPTOR_OFFSET = COUNTER_OFFSET + 128,
    SAMPLER_DESCRIPTOR_OFFSET = IMAGE_DESCRIPTOR_OFFSET + IMAGE_COUNT * sizeof(DkImageDescriptor),
    HOST_MEMORY_FLAGS = DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached,
};

typedef struct GpuImage {
    DkImage image;
    DkMsMode samples;
    DkMemBlock memory;
    uint32_t width, height;
} GpuImage;

typedef struct SceneUniforms {
    float view_projection[16], light_view_projection[16];
    float eye_ambient[4], direction_intensity[4], color_shadow[4];
    EnginePointLight points[2];
    float environment[4], material_options[4];
} SceneUniforms;

typedef struct GpuReport {
    uint64_t value;
    uint64_t timestamp;
} GpuReport;

enum GpuMarker {
    GPU_FRAME_START, GPU_FRAME_END,
    GPU_SHADOW_START, GPU_SHADOW_END,
    GPU_WORLD_START, GPU_WORLD_END,
    GPU_OVERLAY_START, GPU_OVERLAY_END,
    GPU_MARKER_COUNT
};

struct SwitchGraphics {
    DkDevice device;
    DkQueue queue;
    DkCmdBuf commands;
    DkSwapchain swapchain;
    uint32_t width, height; /* swapchain images */
    DkMemBlock code, command_storage, shared, vertices, ui_upload;
    DkShader world_vertex, world_fragment, shadow_vertex, shadow_fragment, ui_vertex, ui_fragment, quad_vertex, quad_fragment;
    DkShader depth_fragment;
    GpuImage screen[SCREEN_COUNT], depth, shadow, ui, scaled, multisample;
    GpuImage albedo, normals, aux, environment;
    DkMemBlock map_upload, env_upload;
    uint64_t map_key, env_key, submitted_index;
    uint32_t map_stride, env_stride, debug_view;
    float exposure;
    bool split_passes;
    ResolutionScale scale;
    SwitchQuads *quads;
    uint64_t fixed_key;
    uint32_t fixed_vertices; /* leading vertices the buffer already holds */
    bool submitted_world;
    DkFence fence;
    bool in_flight;
    uint64_t bytes, peak_bytes;
};

_Static_assert(COUNTER_OFFSET + GPU_MARKER_COUNT * sizeof(GpuReport) <= IMAGE_DESCRIPTOR_OFFSET,
               "GPU report capacity");
_Static_assert(SAMPLER_DESCRIPTOR_OFFSET + SAMPLER_COUNT * sizeof(DkSamplerDescriptor) <=
               DK_MEMBLOCK_ALIGNMENT, "sampler capacity");
_Static_assert(sizeof(EngineVertex) == 112 && sizeof(EngineScene) == 272 &&
               sizeof(EngineFrame) == 440 && sizeof(EngineQuad) == 88, "engine graphics ABI");
_Static_assert(offsetof(EngineVertex, normal) == 16 && offsetof(EngineVertex, albedo) == 32 &&
               offsetof(EngineVertex, tangent) == 48 && offsetof(EngineVertex, uv) == 64 &&
               offsetof(EngineVertex, uv_rect) == 80 && offsetof(EngineVertex, emission) == 96,
               "vertex attribute offsets");
_Static_assert(sizeof(EnginePointLight) == 32 && offsetof(SceneUniforms, environment) == 240 &&
               offsetof(SceneUniforms, material_options) == 256 && sizeof(SceneUniforms) == 272 &&
               sizeof(SceneUniforms) <= UNIFORM_BYTES, "shader uniform layout and capacity");
_Static_assert(IMAGE_DESCRIPTOR_OFFSET % DK_IMAGE_DESCRIPTOR_ALIGNMENT == 0, "descriptor alignment");
_Static_assert(SAMPLER_DESCRIPTOR_OFFSET % DK_SAMPLER_DESCRIPTOR_ALIGNMENT == 0, "sampler alignment");

static uint64_t graphics_now_ns(void) {
    return armTicksToNs(armGetSystemTick());
}

static DkMemBlock allocate(SwitchGraphics *graphics, uint64_t size, uint32_t flags) {
    if (size == 0 || size > UINT32_MAX - (DK_MEMBLOCK_ALIGNMENT - 1)) return NULL;
    size = (size + DK_MEMBLOCK_ALIGNMENT - 1) & ~(uint64_t)(DK_MEMBLOCK_ALIGNMENT - 1);
    DkMemBlockMaker maker;
    dkMemBlockMakerDefaults(&maker, graphics->device, (uint32_t)size);
    maker.flags = flags;
    DkMemBlock memory = dkMemBlockCreate(&maker);
    if (memory) {
        graphics->bytes += dkMemBlockGetSize(memory);
        if (graphics->bytes > graphics->peak_bytes) graphics->peak_bytes = graphics->bytes;
    }
    return memory;
}

static void release(SwitchGraphics *graphics, DkMemBlock *memory) {
    if (!*memory) return;
    graphics->bytes -= dkMemBlockGetSize(*memory);
    dkMemBlockDestroy(*memory);
    *memory = NULL;
}

static bool resize_buffer(SwitchGraphics *graphics, DkMemBlock *memory, uint64_t size) {
    if (*memory && size <= dkMemBlockGetSize(*memory)) return true;
    uint64_t grown = *memory ? (uint64_t)dkMemBlockGetSize(*memory) * 2 : size;
    if (grown < size || grown > UINT32_MAX - DK_MEMBLOCK_ALIGNMENT) grown = size;
    release(graphics, memory);
    *memory = allocate(graphics, grown, HOST_MEMORY_FLAGS);
    return *memory != NULL;
}

static bool resize_sampled_image(SwitchGraphics *graphics, GpuImage *image, uint32_t width,
                         uint32_t height, DkImageFormat format, uint32_t flags, DkMsMode samples) {
    if (image->memory && image->samples == samples && image->width == width && image->height == height) return true;
    release(graphics, &image->memory);
    DkImageLayoutMaker maker;
    dkImageLayoutMakerDefaults(&maker, graphics->device);
    maker.dimensions[0] = width;
    maker.dimensions[1] = height;
    image->samples = samples;
    if (samples != DkMsMode_1x) {
        maker.type = DkImageType_2DMS;
        maker.msMode = samples;
    }
    maker.format = format;
    maker.flags = flags;
    DkImageLayout layout;
    dkImageLayoutInitialize(&layout, &maker);
    image->memory = allocate(graphics, dkImageLayoutGetSize(&layout),
                             DkMemBlockFlags_Image | DkMemBlockFlags_GpuCached);
    if (!image->memory) return false;
    dkImageInitialize(&image->image, &layout, image->memory, 0);
    image->width = width;
    image->height = height;
    return true;
}

static bool resize_image(SwitchGraphics *graphics, GpuImage *image, uint32_t width,
                         uint32_t height, DkImageFormat format, uint32_t flags) {
    return resize_sampled_image(graphics, image, width, height, format, flags, DkMsMode_1x);
}

static bool load_shader(SwitchGraphics *graphics, DkShader *shader, const char *path,
                        uint32_t *offset) {
    FILE *file = fopen(path, "rb");
    if (!file) return false;
    long size = fseek(file, 0, SEEK_END) == 0 ? ftell(file) : -1;
    bool fits = size > 0 && (uint64_t)*offset + (uint64_t)size <=
                           CODE_BYTES - DK_SHADER_CODE_UNUSABLE_SIZE;
    uint8_t *code = dkMemBlockGetCpuAddr(graphics->code);
    bool loaded = fits && fseek(file, 0, SEEK_SET) == 0 &&
                  fread(code + *offset, 1, (size_t)size, file) == (size_t)size;
    fclose(file);
    if (!loaded) return false;
    DkShaderMaker maker;
    dkShaderMakerDefaults(&maker, graphics->code, *offset);
    dkShaderInitialize(shader, &maker);
    *offset = (*offset + (uint32_t)size + DK_SHADER_CODE_ALIGNMENT - 1) &
              ~(DK_SHADER_CODE_ALIGNMENT - 1);
    return dkShaderIsValid(shader);
}

static bool create_screens(SwitchGraphics *graphics, uint32_t width, uint32_t height) {
    const DkImage *screens[SCREEN_COUNT];
    for (unsigned i = 0; i < SCREEN_COUNT; ++i) {
        if (!resize_image(graphics, &graphics->screen[i], width, height,
                          DkImageFormat_RGBA8_Unorm_sRGB,
                          DkImageFlags_UsageRender | DkImageFlags_UsagePresent | DkImageFlags_Usage2DEngine)) return false;
        screens[i] = &graphics->screen[i].image;
    }
    DkSwapchainMaker swapchain;
    dkSwapchainMakerDefaults(&swapchain, graphics->device, nwindowGetDefault(), screens,
                             SCREEN_COUNT);
    graphics->swapchain = dkSwapchainCreate(&swapchain);
    if (!graphics->swapchain) return false;
    dkSwapchainSetSwapInterval(graphics->swapchain, 1);
    graphics->width = width;
    graphics->height = height;
    return true;
}

bool switch_graphics_resize(SwitchGraphics *graphics, uint32_t width, uint32_t height) {
    if (graphics->width == width && graphics->height == height) return true;
    if (graphics->in_flight) return false;
    // Queued presents still name the old images.
    dkQueueWaitIdle(graphics->queue);
    dkSwapchainDestroy(graphics->swapchain);
    graphics->swapchain = NULL;
    for (unsigned i = 0; i < SCREEN_COUNT; ++i) release(graphics, &graphics->screen[i].memory);
    return create_screens(graphics, width, height);
}

SwitchGraphics *switch_graphics_open(const EngineOptions *options) {
    SwitchGraphics *graphics = calloc(1, sizeof(*graphics));
    if (!graphics) return NULL;
    graphics->exposure = 1.0f;
    if (options) {
        graphics->debug_view = options->debug_view <= ENGINE_VIEW_OCCLUSION
                             ? options->debug_view : ENGINE_VIEW_LIT;
        float exposure = exp2f(options->exposure_ev);
        if (isfinite(exposure)) graphics->exposure = exposure;
        graphics->split_passes = options->split_passes != 0;
    }

    DkDeviceMaker device;
    dkDeviceMakerDefaults(&device);
    graphics->device = dkDeviceCreate(&device);
    if (!graphics->device) goto error;

    DkQueueMaker queue;
    dkQueueMakerDefaults(&queue, graphics->device);
    queue.flags = DkQueueFlags_Graphics;
    graphics->queue = dkQueueCreate(&queue);
    if (!graphics->queue) goto error;

    if (!create_screens(graphics, DEFAULT_WIDTH, DEFAULT_HEIGHT)) goto error;

    graphics->code = allocate(graphics, CODE_BYTES, HOST_MEMORY_FLAGS | DkMemBlockFlags_Code);
    graphics->command_storage = allocate(graphics, COMMAND_BYTES, HOST_MEMORY_FLAGS);
    graphics->shared = allocate(graphics, DK_MEMBLOCK_ALIGNMENT,
                                DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuUncached);
    if (!graphics->code || !graphics->command_storage || !graphics->shared) goto error;

    const struct {
        DkShader *shader;
        const char *path;
    } shaders[] = {
#ifndef ENGINE_2D_ONLY
        { &graphics->world_vertex, "romfs:/shaders/world.vert.dksh" },
        { &graphics->world_fragment, "romfs:/shaders/world.frag.dksh" },
        { &graphics->shadow_vertex, "romfs:/shaders/shadow.vert.dksh" },
        { &graphics->shadow_fragment, "romfs:/shaders/shadow.frag.dksh" },
        { &graphics->depth_fragment, "romfs:/shaders/depth.frag.dksh" },
#endif
        { &graphics->ui_vertex, "romfs:/shaders/ui.vert.dksh" },
        { &graphics->ui_fragment, "romfs:/shaders/ui.frag.dksh" },
        { &graphics->quad_vertex, "romfs:/shaders/quad.vert.dksh" },
        { &graphics->quad_fragment, "romfs:/shaders/quad.frag.dksh" },
    };
    uint32_t code_offset = 0;
    for (size_t i = 0; i < sizeof(shaders) / sizeof(shaders[0]); ++i) {
        if (!load_shader(graphics, shaders[i].shader, shaders[i].path, &code_offset)) {
            fprintf(stderr, "Switch shader failed to load: %s\n", shaders[i].path);
            goto error;
        }
    }
    DkSampler sampler;
    dkSamplerDefaults(&sampler);
    for (unsigned i = 0; i < 3; ++i) sampler.wrapMode[i] = DkWrapMode_ClampToEdge;
    uint8_t *shared = dkMemBlockGetCpuAddr(graphics->shared);
    dkSamplerDescriptorInitialize((DkSamplerDescriptor *)(shared + SAMPLER_DESCRIPTOR_OFFSET),
                                  &sampler);

    sampler.minFilter = sampler.magFilter = DkFilter_Linear;
    dkSamplerDescriptorInitialize((DkSamplerDescriptor *)(shared + SAMPLER_DESCRIPTOR_OFFSET) + 1,
                                  &sampler);

    for (unsigned i = 0; i < 3; ++i) sampler.wrapMode[i] = DkWrapMode_Repeat;
    dkSamplerDescriptorInitialize((DkSamplerDescriptor *)(shared + SAMPLER_DESCRIPTOR_OFFSET) + 2,
                                  &sampler);

    graphics->quads = switch_quads_open(graphics->device, &graphics->quad_vertex,
                                        &graphics->quad_fragment);
    if (!graphics->quads) goto error;

    DkCmdBufMaker commands;
    dkCmdBufMakerDefaults(&commands, graphics->device);
    graphics->commands = dkCmdBufCreate(&commands);
    if (!graphics->commands) goto error;
    return graphics;

error:
    switch_graphics_close(graphics);
    return NULL;
}

static uint64_t gpu_elapsed(const volatile GpuReport *report,
                            enum GpuMarker begin, enum GpuMarker end) {
    uint64_t first = report[begin].timestamp, last = report[end].timestamp;
    return first && last > first ? dkTimestampToNs(last - first) : 0;
}

static void mark_gpu(DkCmdBuf cmd, DkGpuAddr shared, enum GpuMarker marker, DkCounter counter) {
    dkCmdBufReportCounter(cmd, counter, shared + COUNTER_OFFSET + marker * sizeof(GpuReport));
}

static void mark_pass(DkCmdBuf cmd, DkGpuAddr shared, enum GpuMarker marker) {
    // Stop the command processor at each opt-in boundary so the next pass
    // cannot overlap the timestamp of the one measured here.
    dkCmdBufBarrier(cmd, DkBarrier_Full, 0);
    mark_gpu(cmd, shared, marker, DkCounter_TimestampPipelineTop);
}

bool switch_graphics_collect(SwitchGraphics *graphics, SwitchGpuSample *sample, uint64_t *wait_ns) {
    *sample = (SwitchGpuSample){0};
    if (wait_ns) *wait_ns = 0;
    if (!graphics->in_flight) return true;
    graphics->in_flight = false;
    uint64_t wait_start = wait_ns ? graphics_now_ns() : 0;
    DkResult result = dkFenceWait(&graphics->fence, -1);
    if (wait_ns) *wait_ns = graphics_now_ns() - wait_start;
    if (result != DkResult_Success || dkQueueIsInErrorState(graphics->queue)) return false;
    release(graphics, &graphics->map_upload);
    release(graphics, &graphics->env_upload);
    const uint8_t *shared = dkMemBlockGetCpuAddr(graphics->shared);
    const volatile GpuReport *report = (const volatile GpuReport *)(shared + COUNTER_OFFSET);
    *sample = (SwitchGpuSample){
        .frame_index = graphics->submitted_index,
        .total_ns = gpu_elapsed(report, GPU_FRAME_START, GPU_FRAME_END),
        .shadow_ns = gpu_elapsed(report, GPU_SHADOW_START, GPU_SHADOW_END),
        .world_ns = gpu_elapsed(report, GPU_WORLD_START, GPU_WORLD_END),
        .overlay_ns = gpu_elapsed(report, GPU_OVERLAY_START, GPU_OVERLAY_END),
        .submitted = true,
    };
    resolution_sample(&graphics->scale, graphics->submitted_world, sample->total_ns);
    return true;
}

static void set_area(DkCmdBuf commands, uint32_t width, uint32_t height) {
    DkViewport viewport = { 0, 0, (float)width, (float)height, 0, 1 };
    DkScissor scissor = { 0, 0, width, height };
    dkCmdBufSetViewports(commands, 0, &viewport, 1);
    dkCmdBufSetScissors(commands, 0, &scissor, 1);
}

static void set_texture(SwitchGraphics *graphics, unsigned slot, const GpuImage *image) {
    DkImageView view;
    dkImageViewDefaults(&view, &image->image);
    uint8_t *shared = dkMemBlockGetCpuAddr(graphics->shared);
    DkImageDescriptor *descriptors = (DkImageDescriptor *)(shared + IMAGE_DESCRIPTOR_OFFSET);
    dkImageDescriptorInitialize(&descriptors[slot], &view, false, false);
}

static uint32_t upload_stride(uint32_t row_bytes) {
    return (row_bytes + DK_IMAGE_LINEAR_STRIDE_ALIGNMENT - 1) &
           ~(DK_IMAGE_LINEAR_STRIDE_ALIGNMENT - 1);
}

static void copy_rows(uint8_t *destination, const uint8_t *source, uint32_t row_bytes,
                      uint32_t stride, uint32_t height) {
    for (uint32_t row = 0; row < height; ++row) {
        memcpy(destination + row * stride, source + row * row_bytes, row_bytes);
    }
}

static bool prepare_maps(SwitchGraphics *graphics, const EngineFrame *frame, EngineSample *sample) {
    uint64_t key = frame->surface_key;
    uint32_t w = key ? frame->surface_width : 1, h = key ? frame->surface_height : 1;
    bool aux = key && frame->surface_aux;
    if (!w || !h || w > 2048 || h > 2048 ||
        (key && (!frame->surface_color || !frame->surface_normal))) return false;
    if (key == graphics->map_key && graphics->albedo.memory && graphics->normals.memory &&
        aux == (graphics->aux.memory != NULL) && w == graphics->albedo.width &&
        h == graphics->albedo.height) return true;

    const uint32_t stride = upload_stride(w * 4);
    const uint32_t bytes = stride * h;
    const unsigned count = aux ? 3 : 2;
    if (!aux) release(graphics, &graphics->aux.memory);
    if (!resize_buffer(graphics, &graphics->map_upload, (uint64_t)bytes * count) ||
        !resize_image(graphics, &graphics->albedo, w, h, DkImageFormat_RGBA8_Unorm_sRGB, 0) ||
        !resize_image(graphics, &graphics->normals, w, h, DkImageFormat_RGBA8_Unorm, 0) ||
        (aux && !resize_image(graphics, &graphics->aux, w, h, DkImageFormat_RGBA8_Unorm_sRGB, 0)))
        return false;

    const uint8_t white[4] = {255,255,255,255}, flat[4] = {128,128,255,255};
    const uint8_t *sources[] = { key ? frame->surface_color : white,
                                 key ? frame->surface_normal : flat, frame->surface_aux };
    GpuImage *images[] = { &graphics->albedo, &graphics->normals, &graphics->aux };
    const unsigned slots[] = { ALBEDO_IMAGE_SLOT, NORMAL_IMAGE_SLOT, AUX_IMAGE_SLOT };
    uint8_t *destination = dkMemBlockGetCpuAddr(graphics->map_upload);
    for (unsigned i = 0; i < count; ++i) {
        copy_rows(destination + (uint64_t)bytes * i, sources[i], w * 4, stride, h);
        set_texture(graphics, slots[i], images[i]);
    }
    graphics->map_key = key;
    graphics->map_stride = stride;
    if (sample) sample->upload_bytes += (uint64_t)w * h * 4 * count;
    return true;
}

static bool prepare_environment(SwitchGraphics *graphics, const EngineFrame *frame,
                                EngineSample *sample) {
    if (!frame->environment) {
        release(graphics, &graphics->environment.memory);
        graphics->env_key = 0;
        return true;
    }
    uint32_t h = frame->env_height, w = frame->env_width;
    if (h < 32 || h > 1024 || (h & (h - 1)) || w != 2 * h ||
        !isfinite(frame->env_yaw) || !isfinite(frame->env_intensity)) return false;
    uint32_t atlas_height = 2 * h;
    if (frame->env_key && frame->env_key == graphics->env_key && graphics->environment.memory &&
        w == graphics->environment.width && atlas_height == graphics->environment.height)
        return true;

    uint32_t stride = upload_stride(w * 8);
    if (!resize_buffer(graphics, &graphics->env_upload, (uint64_t)stride * atlas_height) ||
        !resize_image(graphics, &graphics->environment, w, atlas_height,
                      DkImageFormat_RGBA16_Float, 0)) return false;
    copy_rows(dkMemBlockGetCpuAddr(graphics->env_upload), (const uint8_t *)frame->environment,
              w * 8, stride, atlas_height);
    set_texture(graphics, ENV_IMAGE_SLOT, &graphics->environment);
    graphics->env_key = frame->env_key;
    graphics->env_stride = stride;
    if (sample) sample->upload_bytes += (uint64_t)w * atlas_height * 8;
    return true;
}

static void copy_texture(DkCmdBuf cmd, const GpuImage *image, DkGpuAddr address, uint32_t stride) {
    DkImageView view;
    dkImageViewDefaults(&view, &image->image);
    // deko3d uses a byte pitch for the transfer buffer.
    DkCopyBuf source = { .addr = address, .rowLength = stride };
    DkImageRect rect = { 0, 0, 0, image->width, image->height, 1 };
    dkCmdBufCopyBufferToImage(cmd, &source, &view, &rect, 0);
}

static void upload_textures(SwitchGraphics *graphics, DkCmdBuf cmd, bool ui) {
    if (graphics->map_upload) {
        DkGpuAddr source = dkMemBlockGetGpuAddr(graphics->map_upload);
        uint32_t stride = graphics->map_stride;
        uint32_t bytes = stride * graphics->albedo.height;
        copy_texture(cmd, &graphics->albedo, source, stride);
        copy_texture(cmd, &graphics->normals, source + bytes, stride);
        if (graphics->aux.memory) copy_texture(cmd, &graphics->aux, source + bytes * 2, stride);
    }
    if (graphics->env_upload) {
        copy_texture(cmd, &graphics->environment, dkMemBlockGetGpuAddr(graphics->env_upload),
                     graphics->env_stride);
    }
    if (ui) copy_texture(cmd, &graphics->ui, dkMemBlockGetGpuAddr(graphics->ui_upload), 0);
    if (graphics->map_upload || graphics->env_upload || ui)
        dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image);
}

/* A new buffer holds nothing, so forget what the old one did. */
static bool resize_vertices(SwitchGraphics *graphics, uint64_t size) {
    if (graphics->vertices && size <= dkMemBlockGetSize(graphics->vertices)) return true;
    graphics->fixed_vertices = 0;
    return resize_buffer(graphics, &graphics->vertices, size);
}

/* Runs chosen by the engine, or everything when there is no list. */
static void draw_ranges(DkCmdBuf cmd, const EngineRange *ranges, uint32_t count,
                        uint32_t vertex_count) {
    /* A very broken up list would overflow the command memory. */
    if (!ranges || count > 1024) {
        dkCmdBufDraw(cmd, DkPrimitive_Triangles, vertex_count, 1, 0, 0);
        return;
    }
    for (uint32_t i = 0; i < count; ++i) {
        if (ranges[i].first < vertex_count && ranges[i].count <= vertex_count - ranges[i].first)
            dkCmdBufDraw(cmd, DkPrimitive_Triangles, ranges[i].count, 1, ranges[i].first, 0);
    }
}

static void color_write(DkCmdBuf cmd, uint32_t mask) {
    DkColorWriteState state;
    dkColorWriteStateDefaults(&state);
    dkColorWriteStateSetMask(&state, 0, mask);
    dkCmdBufBindColorWriteState(cmd, &state);
}

static bool prepare_world(SwitchGraphics *graphics, const EngineFrame *frame,
                          uint32_t width, uint32_t height, DkMsMode samples, bool scaled, EngineSample *sample) {
    const EngineScene *scene = &frame->scene;
    uint64_t vertex_bytes = (uint64_t)scene->vertex_count * sizeof(EngineVertex);
    if (!scene->vertices || scene->vertex_count % 3 != 0 ||
        !resize_vertices(graphics, vertex_bytes) ||
        !resize_sampled_image(graphics, &graphics->depth, width, height,
                      DkImageFormat_ZF32, DkImageFlags_UsageRender, samples)) return false;
    if (samples != DkMsMode_1x) {
        if (!resize_sampled_image(graphics,&graphics->multisample,width,height,
                DkImageFormat_RGBA8_Unorm_sRGB,DkImageFlags_UsageRender | DkImageFlags_Usage2DEngine,samples)) return false;
    } else release(graphics, &graphics->multisample.memory);

    if (scaled) {
        if (!resize_image(graphics, &graphics->scaled, width, height,
                          DkImageFormat_RGBA8_Unorm_sRGB, DkImageFlags_UsageRender | DkImageFlags_Usage2DEngine)) return false;
        set_texture(graphics, WORLD_IMAGE_SLOT, &graphics->scaled);
    } else release(graphics, &graphics->scaled.memory);

    uint32_t shadow_size = scene->shadow_size;
    if (shadow_size) {
        if (shadow_size > 2048 || (shadow_size & (shadow_size - 1)) ||
            !resize_image(graphics, &graphics->shadow, shadow_size, shadow_size,
                          DkImageFormat_Z16, DkImageFlags_UsageRender)) return false;
        set_texture(graphics, SHADOW_IMAGE_SLOT, &graphics->shadow);
    } else {
        release(graphics, &graphics->shadow.memory);
    }

    if (!prepare_maps(graphics, frame, sample) || !prepare_environment(graphics, frame, sample))
        return false;

    SceneUniforms uniforms = {0};
    memcpy(uniforms.view_projection, scene->view_projection, sizeof(uniforms.view_projection));
    memcpy(uniforms.light_view_projection, scene->light_view_projection,
           sizeof(uniforms.light_view_projection));
    memcpy(uniforms.eye_ambient, scene->eye, sizeof(scene->eye));
    uniforms.eye_ambient[3] = scene->ambient;
    memcpy(uniforms.direction_intensity, scene->to_light, sizeof(scene->to_light));
    uniforms.direction_intensity[3] = scene->intensity;
    memcpy(uniforms.color_shadow, scene->light_color, sizeof(scene->light_color));
    uniforms.color_shadow[3] = shadow_size ? 1.0f / (float)shadow_size : 0.0f;
    memcpy(uniforms.points, scene->points, sizeof(uniforms.points));
    if (graphics->environment.memory) {
        uniforms.environment[0] = (float)frame->env_width;
        uniforms.environment[1] = (float)frame->env_height;
        uniforms.environment[2] = frame->env_intensity;
        uniforms.environment[3] = frame->env_yaw;
    }
    uniforms.material_options[0] = graphics->exposure;
    uniforms.material_options[1] = (float)graphics->debug_view;
    uniforms.material_options[3] = samples != DkMsMode_1x;
    uniforms.material_options[2] = graphics->aux.memory != NULL;
    memcpy(dkMemBlockGetCpuAddr(graphics->shared), &uniforms, sizeof(uniforms));
    uint32_t fixed = frame->fixed_vertices <= scene->vertex_count ? frame->fixed_vertices : 0;
    uint32_t kept = fixed && frame->fixed_key == graphics->fixed_key &&
                    fixed == graphics->fixed_vertices ? fixed : 0;
    uint64_t skipped = (uint64_t)kept * sizeof(EngineVertex);
    memcpy((uint8_t *)dkMemBlockGetCpuAddr(graphics->vertices) + skipped,
           (const uint8_t *)scene->vertices + skipped, vertex_bytes - skipped);
    graphics->fixed_key = frame->fixed_key;
    graphics->fixed_vertices = fixed;
    if (sample) sample->upload_bytes += sizeof(uniforms) + vertex_bytes - skipped;
    return true;
}

static bool prepare_ui(SwitchGraphics *graphics, const EngineFrame *frame, EngineSample *sample) {
    if (frame->width == 0 || frame->height == 0 || frame->width > 4096 ||
        frame->height > 4096) return false;
    uint64_t size = (uint64_t)frame->width * frame->height * 4;
    if (!resize_buffer(graphics, &graphics->ui_upload, size) ||
        !resize_image(graphics, &graphics->ui, frame->width, frame->height,
                      DkImageFormat_RGBA8_Unorm_sRGB, DkImageFlags_Usage2DEngine)) return false;
    memcpy(dkMemBlockGetCpuAddr(graphics->ui_upload), frame->rgba, size);
    set_texture(graphics, UI_IMAGE_SLOT, &graphics->ui);
    if (sample) sample->upload_bytes += size;
    return true;
}

static float srgb_to_linear(float value) {
    return value <= 0.04045f ? value / 12.92f : powf((value + 0.055f) / 1.055f, 2.4f);
}

bool switch_graphics_present(SwitchGraphics *graphics, const EngineFrame *frame,
                             uint64_t frame_index, EngineSample *sample) {
    if (graphics->in_flight) return false;
    uint64_t upload_start = sample ? graphics_now_ns() : 0;
    const EngineScene *scene = &frame->scene;
#ifdef ENGINE_2D_ONLY
    if (scene->vertex_count != 0) return false;
    const bool world = false;
#else
    bool world = scene->vertex_count != 0;
#endif
    // The 3D pass never exceeds the output, and above 720p it is scaled up.
    uint32_t height = graphics->height;
    if (world && resolution_height(graphics->scale.level) < height)
        height = resolution_height(graphics->scale.level);
    uint32_t width = height == graphics->height ? graphics->width : height * 16 / 9;
    float aa = world && !graphics->debug_view ? scene->reserved : ENGINE_AA_OFF;
    bool fxaa = aa == ENGINE_AA_FXAA;
    bool scaled = world && (height < graphics->height || fxaa);
    DkMsMode samples = aa == ENGINE_AA_MSAA_4X ? DkMsMode_4x :
                       aa == ENGINE_AA_MSAA_2X ? DkMsMode_2x : DkMsMode_1x;
    if (world) {
        if (!prepare_world(graphics, frame, width, height, samples, scaled, sample)) return false;
    } else {
        release(graphics, &graphics->albedo.memory);
        release(graphics, &graphics->normals.memory);
        release(graphics, &graphics->aux.memory);
        release(graphics, &graphics->environment.memory);
        release(graphics, &graphics->scaled.memory);
        release(graphics, &graphics->vertices);
        graphics->fixed_vertices = 0;
        release(graphics, &graphics->depth.memory);
        release(graphics, &graphics->multisample.memory);
        release(graphics, &graphics->shadow.memory);
    }
    bool quads = frame->quads != NULL;
    bool overlay = frame->rgba != NULL && !quads;
    if (overlay && !prepare_ui(graphics, frame, sample)) return false;
    if (quads) {
        uint8_t *descriptors = dkMemBlockGetCpuAddr(graphics->shared);
        if (!switch_quads_prepare(graphics->quads, frame, frame_index,
                (DkImageDescriptor *)(descriptors + IMAGE_DESCRIPTOR_OFFSET) + QUAD_IMAGE_SLOT,
                sample ? &sample->upload_bytes : NULL)) return false;
    }
    uint64_t acquire_start = sample ? graphics_now_ns() : 0;
    if (sample) sample->upload_ns = acquire_start - upload_start;

    int slot = dkQueueAcquireImage(graphics->queue, graphics->swapchain);
    if (slot < 0 || slot >= SCREEN_COUNT || dkQueueIsInErrorState(graphics->queue)) return false;
    uint64_t encode_start = sample ? graphics_now_ns() : 0;
    if (sample) sample->wait_ns += encode_start - acquire_start;
    bool split = sample && graphics->split_passes;
    DkCmdBuf cmd = graphics->commands;
    DkGpuAddr shared = dkMemBlockGetGpuAddr(graphics->shared);
    uint8_t *shared_cpu = dkMemBlockGetCpuAddr(graphics->shared);
    memset(shared_cpu + COUNTER_OFFSET, 0, GPU_MARKER_COUNT * sizeof(GpuReport));
    dkCmdBufClear(cmd);
    dkCmdBufAddMemory(cmd, graphics->command_storage, 0, COMMAND_BYTES);
    mark_gpu(cmd, shared, GPU_FRAME_START, DkCounter_TimestampPipelineTop);
    dkCmdBufBarrier(cmd, DkBarrier_None, DkInvalidateFlags_Shader | DkInvalidateFlags_Descriptors);

    DkRasterizerState rasterizer;
    dkRasterizerStateDefaults(&rasterizer);
    rasterizer.cullMode = DkFace_None;
    dkCmdBufBindRasterizerState(cmd, &rasterizer);

    DkColorState color_state;
    DkColorWriteState write_state;
    DkDepthStencilState depth_state;
    dkColorStateDefaults(&color_state);
    dkColorWriteStateDefaults(&write_state);
    dkDepthStencilStateDefaults(&depth_state);
    dkCmdBufBindColorState(cmd, &color_state);
    dkCmdBufBindColorWriteState(cmd, &write_state);
    dkCmdBufBindDepthStencilState(cmd, &depth_state);
    dkCmdBufBindImageDescriptorSet(cmd, shared + IMAGE_DESCRIPTOR_OFFSET, IMAGE_COUNT);
    dkCmdBufBindSamplerDescriptorSet(cmd, shared + SAMPLER_DESCRIPTOR_OFFSET, SAMPLER_COUNT);
    upload_textures(graphics, cmd, overlay);
    if (quads) switch_quads_upload(graphics->quads, cmd);

    DkImageView screen, depth, shadow;
    dkImageViewDefaults(&screen, &graphics->screen[slot].image);
    if (world) {
        const DkVtxAttribState attributes[] = {
            { .offset = 0, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
            { .offset = 16, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
            { .offset = 32, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
            { .offset = 48, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
            { .offset = 64, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
            { .offset = 80, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
            { .offset = 96, .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Float },
        };
        const DkVtxBufferState buffer = { .stride = sizeof(EngineVertex) };
        dkCmdBufBindVtxAttribState(cmd, attributes, sizeof(attributes) / sizeof(attributes[0]));
        dkCmdBufBindVtxBufferState(cmd, &buffer, 1);
        dkCmdBufBindVtxBuffer(cmd, 0, dkMemBlockGetGpuAddr(graphics->vertices),
                            scene->vertex_count * sizeof(EngineVertex));
        dkCmdBufBindUniformBuffer(cmd, DkStage_Vertex, 0, shared, UNIFORM_BYTES);
        if (graphics->aux.memory) {
            dkCmdBufBindTexture(cmd, DkStage_Fragment, 4, dkMakeTextureHandle(AUX_IMAGE_SLOT, 2));
        }

        if (scene->shadow_size) {
            if (split) mark_pass(cmd, shared, GPU_SHADOW_START);
            dkImageViewDefaults(&shadow, &graphics->shadow.image);
            dkCmdBufBindRenderTargets(cmd, NULL, 0, &shadow);
            set_area(cmd, scene->shadow_size, scene->shadow_size);
            dkCmdBufClearDepthStencil(cmd, true, 1.0f, 0, 0);
            const DkShader *shaders[] = { &graphics->shadow_vertex, &graphics->shadow_fragment };
            dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, shaders, graphics->aux.memory ? 2 : 1);
            draw_ranges(cmd, frame->shadow_ranges, frame->shadow_range_count, scene->vertex_count);
            if (split) mark_pass(cmd, shared, GPU_SHADOW_END);
            dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image);
        }
        dkImageViewDefaults(&depth, &graphics->depth.image);
    }
    if (split && world) mark_pass(cmd, shared, GPU_WORLD_START);
    DkImageView target;
    if (scaled) dkImageViewDefaults(&target, &graphics->scaled.image);
    DkImageView multi;
    DkImageView *destination = scaled ? &target : &screen;
    DkMultisampleState ms;
    dkMultisampleStateDefaults(&ms);
    if (samples != DkMsMode_1x) {
        dkImageViewDefaults(&multi, &graphics->multisample.image);
        ms.mode = samples;
        ms.rasterizerMode = samples;
        ms.alphaToCoverageEnable = true;
        dkMultisampleStateSetLocations(&ms, NULL, 0);
        dkCmdBufBindMultisampleState(cmd, &ms);
    }
    dkCmdBufBindRenderTarget(cmd, samples == DkMsMode_1x ? destination : &multi, world ? &depth : NULL);
    set_area(cmd, width, height);
    dkCmdBufClearColorFloat(cmd, 0, DkColorMask_RGBA, srgb_to_linear(scene->clear_rgb[0]),
                           srgb_to_linear(scene->clear_rgb[1]), srgb_to_linear(scene->clear_rgb[2]),
                           1.0f);
    if (world) {
        dkCmdBufClearDepthStencil(cmd, true, 1.0f, 0, 0);
        dkCmdBufBindUniformBuffer(cmd, DkStage_Fragment, 0, shared, UNIFORM_BYTES);
        if (scene->shadow_size) {
            dkCmdBufBindTexture(cmd, DkStage_Fragment, SHADOW_IMAGE_SLOT,
                               dkMakeTextureHandle(SHADOW_IMAGE_SLOT, 0));
        }
        dkCmdBufBindTexture(cmd, DkStage_Fragment, 2, dkMakeTextureHandle(ALBEDO_IMAGE_SLOT, 2));
        dkCmdBufBindTexture(cmd, DkStage_Fragment, 3, dkMakeTextureHandle(NORMAL_IMAGE_SLOT, 2));
        if (graphics->environment.memory) {
            dkCmdBufBindTexture(cmd, DkStage_Fragment, 5, dkMakeTextureHandle(ENV_IMAGE_SLOT, 1));
        }
        // Lay down depth first so that lighting runs once per visible sample
        // instead of once per overlapping triangle.
        const bool cutouts = graphics->aux.memory != NULL;
        color_write(cmd, 0);
        ms.alphaToCoverageEnable = cutouts && samples != DkMsMode_1x;
        dkCmdBufBindMultisampleState(cmd, &ms);
        const DkShader *depth_only[] = { &graphics->world_vertex, &graphics->depth_fragment };
        dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, depth_only, cutouts ? 2 : 1);
        draw_ranges(cmd, frame->view_ranges, frame->view_range_count, scene->vertex_count);
        color_write(cmd, DkColorMask_RGBA);
        ms.alphaToCoverageEnable = samples != DkMsMode_1x;
        dkCmdBufBindMultisampleState(cmd, &ms);
        depth_state.depthCompareOp = DkCompareOp_Lequal;
        depth_state.depthWriteEnable = false;
        dkCmdBufBindDepthStencilState(cmd, &depth_state);
        const DkShader *shaders[] = { &graphics->world_vertex, &graphics->world_fragment };
        dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, shaders, 2);
        draw_ranges(cmd, frame->view_ranges, frame->view_range_count, scene->vertex_count);
        depth_state.depthWriteEnable = true;
        dkCmdBufBindDepthStencilState(cmd, &depth_state);
    }
    if (samples != DkMsMode_1x) {
        dkCmdBufBarrier(cmd, DkBarrier_Fragments, 0);
        dkCmdBufResolveImage(cmd, &multi, destination);
        dkCmdBufBarrier(cmd, DkBarrier_Full, DkInvalidateFlags_Image);
        dkMultisampleStateDefaults(&ms);
        dkCmdBufBindMultisampleState(cmd, &ms);
        dkCmdBufBindRenderTarget(cmd, destination, NULL);
    }
    if (scaled) {
        // Magnify the linear-light scene with a filtered sampler, then composite
        // the pixel UI at full output resolution using the nearest sampler.
        dkCmdBufBarrier(cmd, DkBarrier_Fragments, DkInvalidateFlags_Image);
        dkCmdBufBindRenderTarget(cmd, &screen, NULL);
        set_area(cmd, graphics->width, graphics->height);
        depth_state.depthTestEnable = false;
        depth_state.depthWriteEnable = false;
        dkCmdBufBindDepthStencilState(cmd, &depth_state);
        const DkShader *shaders[] = { &graphics->ui_vertex, &graphics->ui_fragment };
        dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, shaders, 2);
        dkCmdBufBindTexture(cmd, DkStage_Fragment, 0, dkMakeTextureHandle(WORLD_IMAGE_SLOT, 1));
        dkCmdBufDraw(cmd, DkPrimitive_Triangles, 3, 1, fxaa ? 4 : 0, 0);
    }
    if (split && world) mark_pass(cmd, shared, GPU_WORLD_END);
    if (overlay) {
        if (split) mark_pass(cmd, shared, GPU_OVERLAY_START);
        DkBlendState blend;
        dkBlendStateDefaults(&blend);
        blend.dstAlphaBlendFactor = DkBlendFactor_InvSrcAlpha;
        dkColorStateSetBlendEnable(&color_state, 0, true);
        dkCmdBufBindColorState(cmd, &color_state);
        dkCmdBufBindBlendState(cmd, 0, &blend);
        depth_state.depthTestEnable = false;
        depth_state.depthWriteEnable = false;
        dkCmdBufBindDepthStencilState(cmd, &depth_state);
        const DkShader *shaders[] = { &graphics->ui_vertex, &graphics->ui_fragment };
        dkCmdBufBindShaders(cmd, DkStageFlag_GraphicsMask, shaders, 2);
        dkCmdBufBindTexture(cmd, DkStage_Fragment, UI_IMAGE_SLOT,
                           dkMakeTextureHandle(UI_IMAGE_SLOT, 0));
        dkCmdBufDraw(cmd, DkPrimitive_Triangles, 3, 1, 0, 0);
        if (split) mark_pass(cmd, shared, GPU_OVERLAY_END);
    }

    if (quads) {
        if (split) mark_pass(cmd, shared, GPU_OVERLAY_START);
        // Blend the stored sRGB values, as the CPU rasterizer does.
        DkImageView stored;
        dkImageViewDefaults(&stored, &graphics->screen[slot].image);
        stored.format = DkImageFormat_RGBA8_Unorm;
        dkCmdBufBarrier(cmd, DkBarrier_Fragments, 0);
        dkCmdBufBindRenderTarget(cmd, &stored, NULL);
        set_area(cmd, graphics->width, graphics->height);
        DkBlendState blend;
        dkBlendStateDefaults(&blend);
        /* The quad shader premultiplies; additive quads have no coverage. */
        blend.srcColorBlendFactor = DkBlendFactor_One;
        blend.dstAlphaBlendFactor = DkBlendFactor_InvSrcAlpha;
        dkColorStateSetBlendEnable(&color_state, 0, true);
        dkCmdBufBindColorState(cmd, &color_state);
        dkCmdBufBindBlendState(cmd, 0, &blend);
        depth_state.depthTestEnable = false;
        depth_state.depthWriteEnable = false;
        dkCmdBufBindDepthStencilState(cmd, &depth_state);
        switch_quads_draw(graphics->quads, cmd, QUAD_IMAGE_SLOT);
        if (split) mark_pass(cmd, shared, GPU_OVERLAY_END);
    }

    mark_gpu(cmd, shared, GPU_FRAME_END, DkCounter_Timestamp);
    dkQueueSubmitCommands(graphics->queue, dkCmdBufFinishList(cmd));
    dkQueueSignalFence(graphics->queue, &graphics->fence, false);
    graphics->submitted_world = world;
    graphics->submitted_index = frame_index;
    graphics->in_flight = true;
    uint64_t present_start = sample ? graphics_now_ns() : 0;
    dkQueuePresentImage(graphics->queue, graphics->swapchain, slot);
    if (sample) {
        sample->present_ns = graphics_now_ns() - present_start;
        sample->encode_ns = present_start - encode_start;
        sample->gpu_bytes = graphics->bytes + switch_quads_bytes(graphics->quads);
        sample->vertices = world ? scene->vertex_count : 0;
        sample->draws = world + (world && scene->shadow_size) + scaled + overlay +
                        (quads ? switch_quads_draws(graphics->quads) : 0);
        sample->render_width = width;
        sample->render_height = height;
    }
    return !dkQueueIsInErrorState(graphics->queue);
}

uint32_t switch_graphics_min_height(const SwitchGraphics *graphics) {
    return resolution_height(graphics->scale.lowest);
}

uint64_t switch_graphics_peak_bytes(const SwitchGraphics *graphics) {
    return graphics->peak_bytes + switch_quads_bytes(graphics->quads);
}

void switch_graphics_close(SwitchGraphics *graphics) {
    if (!graphics) return;
    if (graphics->queue) dkQueueWaitIdle(graphics->queue);
    if (graphics->swapchain) dkSwapchainDestroy(graphics->swapchain);
    if (graphics->commands) dkCmdBufDestroy(graphics->commands);
    if (graphics->queue) dkQueueDestroy(graphics->queue);
    for (unsigned i = 0; i < SCREEN_COUNT; ++i) release(graphics, &graphics->screen[i].memory);
    release(graphics, &graphics->depth.memory);
    release(graphics, &graphics->multisample.memory);
    release(graphics, &graphics->shadow.memory);
    release(graphics, &graphics->ui.memory);
    release(graphics, &graphics->scaled.memory);
    release(graphics, &graphics->vertices);
    release(graphics, &graphics->ui_upload);
    switch_quads_close(graphics->quads);
    release(graphics, &graphics->albedo.memory);
    release(graphics, &graphics->normals.memory);
    release(graphics, &graphics->aux.memory);
    release(graphics, &graphics->environment.memory);
    release(graphics, &graphics->map_upload);
    release(graphics, &graphics->env_upload);
    release(graphics, &graphics->shared);
    release(graphics, &graphics->command_storage);
    release(graphics, &graphics->code);
    if (graphics->device) dkDeviceDestroy(graphics->device);
    free(graphics);
}
