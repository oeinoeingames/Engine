#include "quads.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

enum {
    ATLAS_SIDE = 2048,
    SMALL_SIDE = 512,            /* images up to this size share the atlas */
    LARGE_COUNT = QUAD_IMAGES - 1,
    TABLE_SIZE = 8192,           /* power of two */
    TABLE_LIMIT = TABLE_SIZE / 2,
    MAX_QUADS = 1 << 20,
    LARGE_BYTES = 256 * 1024 * 1024, /* beyond this, unused large images go */
};

typedef struct Instance {
    int32_t shown[4]; /* x0 y0 x1 y1 after clipping */
    /* A negative source size mirrors. */
    int32_t dest[4], source[4];
    uint32_t tint, flags; /* see shaders/quad.frag */
} Instance;

typedef struct Image {
    DkImage image;
    DkMemBlock memory;
    uint32_t width, height;
} Image;

typedef struct Large {
    Image image;
    uint64_t key, frame;
    uint32_t revision;
} Large;

typedef struct Entry {
    uint64_t key; /* 0 is an empty place */
    uint32_t revision, width, height, x, y;
} Entry;

typedef struct Upload {
    const uint8_t *pixels;
    const DkImage *image;
    uint32_t x, y, width, height, pitch, offset, stride;
} Upload;

typedef struct Batch {
    uint32_t image, first, count;
} Batch;

struct SwitchQuads {
    DkDevice device;
    const DkShader *vertex, *fragment;
    Image atlas;
    Large large[LARGE_COUNT];
    Entry table[TABLE_SIZE];
    uint32_t entries, shelf_x, shelf_y, shelf_height;
    DkMemBlock instances, staging, uniform;
    Upload *uploads;
    Batch *batches;
    uint32_t upload_count, batch_count, capacity;
    uint64_t bytes;
    bool white; /* the atlas texel at 0,0 that solid colors sample */
};

static void release(SwitchQuads *quads, DkMemBlock *memory) {
    if (!*memory) return;
    quads->bytes -= dkMemBlockGetSize(*memory);
    dkMemBlockDestroy(*memory);
    *memory = NULL;
}

static DkMemBlock allocate(SwitchQuads *quads, uint64_t size, uint32_t flags) {
    if (!size || size > UINT32_MAX - (DK_MEMBLOCK_ALIGNMENT - 1)) return NULL;
    size = (size + DK_MEMBLOCK_ALIGNMENT - 1) & ~(uint64_t)(DK_MEMBLOCK_ALIGNMENT - 1);
    DkMemBlockMaker maker;
    dkMemBlockMakerDefaults(&maker, quads->device, (uint32_t)size);
    maker.flags = flags;
    DkMemBlock memory = dkMemBlockCreate(&maker);
    if (memory) quads->bytes += dkMemBlockGetSize(memory);
    return memory;
}

static bool reserve(SwitchQuads *quads, DkMemBlock *memory, uint64_t size) {
    if (*memory && size <= dkMemBlockGetSize(*memory)) return true;
    release(quads, memory);
    *memory = allocate(quads, size + size / 2, DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    return *memory != NULL;
}

static bool resize_image(SwitchQuads *quads, Image *image, uint32_t width, uint32_t height) {
    if (image->memory && image->width == width && image->height == height) return true;
    release(quads, &image->memory);
    DkImageLayoutMaker maker;
    dkImageLayoutMakerDefaults(&maker, quads->device);
    maker.dimensions[0] = width;
    maker.dimensions[1] = height;
    maker.format = DkImageFormat_RGBA8_Unorm;
    maker.flags = DkImageFlags_Usage2DEngine;
    DkImageLayout layout;
    dkImageLayoutInitialize(&layout, &maker);
    image->memory = allocate(quads, dkImageLayoutGetSize(&layout),
                             DkMemBlockFlags_Image | DkMemBlockFlags_GpuCached);
    if (!image->memory) return false;
    dkImageInitialize(&image->image, &layout, image->memory, 0);
    image->width = width;
    image->height = height;
    return true;
}

static void forget(SwitchQuads *quads) {
    memset(quads->table, 0, sizeof(quads->table));
    quads->entries = quads->shelf_y = 0;
    quads->shelf_x = quads->shelf_height = 1; /* after the white texel */
    quads->white = false;
}

SwitchQuads *switch_quads_open(DkDevice device, const DkShader *vertex, const DkShader *fragment) {
    SwitchQuads *quads = calloc(1, sizeof(*quads));
    if (!quads) return NULL;
    quads->device = device;
    quads->vertex = vertex;
    quads->fragment = fragment;
    forget(quads);
    quads->uniform = allocate(quads, DK_MEMBLOCK_ALIGNMENT,
                              DkMemBlockFlags_CpuUncached | DkMemBlockFlags_GpuCached);
    if (!quads->uniform || !resize_image(quads, &quads->atlas, ATLAS_SIDE, ATLAS_SIDE)) {
        switch_quads_close(quads);
        return NULL;
    }
    return quads;
}

static void queue_upload(SwitchQuads *quads, const EngineQuad *quad, const DkImage *image,
                         uint32_t x, uint32_t y) {
    quads->uploads[quads->upload_count++] = (Upload){
        .pixels = quad->pixels, .image = image, .x = x, .y = y,
        .width = quad->pitch, .height = quad->height, .pitch = quad->pitch,
    };
}

/* Position of a small image in the atlas. false when it has no room left. */
static bool place(SwitchQuads *quads, const EngineQuad *quad, uint64_t key, uint32_t revision,
                  uint32_t *x, uint32_t *y) {
    uint32_t index = (uint32_t)((key * 0x9e3779b97f4a7c15ull) >> 40) & (TABLE_SIZE - 1);
    Entry *entry;
    for (;; index = (index + 1) & (TABLE_SIZE - 1)) {
        entry = &quads->table[index];
        if (!entry->key || (entry->key == key && entry->width == quad->pitch &&
                            entry->height == quad->height)) break;
    }
    if (!entry->key) {
        if (quads->shelf_x + quad->pitch > ATLAS_SIDE) {
            quads->shelf_x = 0;
            quads->shelf_y += quads->shelf_height;
            quads->shelf_height = 0;
        }
        if (quads->entries >= TABLE_LIMIT || quads->shelf_y + quad->height > ATLAS_SIDE)
            return false;
        *entry = (Entry){ .key = key, .width = quad->pitch, .height = quad->height,
                          .x = quads->shelf_x, .y = quads->shelf_y, .revision = revision + 1 };
        quads->shelf_x += quad->pitch;
        if (quad->height > quads->shelf_height) quads->shelf_height = quad->height;
        ++quads->entries;
    }
    if (entry->revision != revision) {
        entry->revision = revision;
        queue_upload(quads, quad, &quads->atlas.image, entry->x, entry->y);
    }
    *x = entry->x;
    *y = entry->y;
    return true;
}

static void drop_large(SwitchQuads *quads, Large *large) {
    release(quads, &large->image.memory);
    *large = (Large){0};
}

/* Release the least recently used large images that this frame does not draw,
   until no more than limit bytes of them remain. */
static void trim_large(SwitchQuads *quads, uint64_t frame, uint64_t limit) {
    for (;;) {
        uint64_t bytes = 0;
        Large *oldest = NULL;
        for (int i = 0; i < LARGE_COUNT; ++i) {
            Large *large = &quads->large[i];
            if (!large->image.memory) continue;
            bytes += dkMemBlockGetSize(large->image.memory);
            if (large->frame != frame && (!oldest || large->frame < oldest->frame)) oldest = large;
        }
        if (bytes <= limit || !oldest) return;
        drop_large(quads, oldest);
    }
}

/* A texture of its own for a large image, replacing the least recently used.
   -1 when every place is drawn by this frame or there is no memory. */
static int place_large(SwitchQuads *quads, const EngineQuad *quad, uint64_t key, uint32_t revision,
                       uint64_t frame) {
    int found = -1, oldest = -1;
    for (int i = 0; i < LARGE_COUNT; ++i) {
        Large *large = &quads->large[i];
        if (large->key == key) { found = i; break; }
        if ((!large->key || large->frame != frame) &&
            (oldest < 0 || large->frame < quads->large[oldest].frame)) oldest = i;
    }
    int index = found >= 0 ? found : oldest;
    if (index < 0) return -1;
    Large *large = &quads->large[index];
    bool stale = found < 0 || large->revision != revision ||
                 large->image.width != quad->pitch || large->image.height != quad->height;
    if (stale) {
        large->frame = frame; /* keeps trim_large off this place */
        if (!resize_image(quads, &large->image, quad->pitch, quad->height)) {
            trim_large(quads, frame, 0);
            if (!resize_image(quads, &large->image, quad->pitch, quad->height)) {
                drop_large(quads, large);
                return -1;
            }
        }
        queue_upload(quads, quad, &large->image.image, 0, 0);
        large->key = key;
        large->revision = revision;
    }
    large->frame = frame;
    return index;
}

static int32_t lowest(int32_t a, int32_t b) { return a < b ? a : b; }
static int32_t highest(int32_t a, int32_t b) { return a > b ? a : b; }

/* The pixels a turned sprite can touch, as bounds() in graphics.rs. */
static EngineRect turned_bounds(EngineRect d, uint32_t turned) {
    float angle = (float)turned * (6.2831853f / 65536.0f);
    float cosine = fabsf(cosf(angle)), sine = fabsf(sinf(angle));
    float hx = d.w * 0.5f, hy = d.h * 0.5f, x = d.x + hx, y = d.y + hy;
    float ex = cosine * hx + sine * hy, ey = sine * hx + cosine * hy;
    int32_t x0 = (int32_t)floorf(x - ex), y0 = (int32_t)floorf(y - ey);
    return (EngineRect){ x0, y0, (int32_t)ceilf(x + ex) - x0, (int32_t)ceilf(y + ey) - y0 };
}

/* 1 done, 0 the atlas filled up, -1 failed. */
static const uint8_t WHITE_PIXEL[4] = {255, 255, 255, 255};

static int collect(SwitchQuads *quads, const EngineFrame *frame, uint64_t frame_index) {
    Instance *instances = dkMemBlockGetCpuAddr(quads->instances);
    uint32_t count = 0;
    quads->upload_count = quads->batch_count = 0;
    Batch batch = {0};
    if (!quads->white) {
        const EngineQuad white = { .pixels = WHITE_PIXEL, .pitch = 1, .height = 1 };
        queue_upload(quads, &white, &quads->atlas.image, 0, 0);
    }
    for (uint32_t i = 0; i < frame->quad_count; ++i) {
        const EngineQuad *quad = &frame->quads[i];
        const EngineRect d = quad->dest, c = quad->clip, s = quad->source;
        int32_t x0 = highest(0, highest(d.x, c.x)), y0 = highest(0, highest(d.y, c.y));
        int32_t x1 = lowest((int32_t)frame->width, lowest(d.x + d.w, c.x + c.w));
        int32_t y1 = lowest((int32_t)frame->height, lowest(d.y + d.h, c.y + c.h));
        if (quad->flags & 0x2000) {
            const EngineRect b = turned_bounds(d, quad->flags >> 16);
            x0 = highest(0, highest(b.x, c.x)), y0 = highest(0, highest(b.y, c.y));
            x1 = lowest((int32_t)frame->width, lowest(b.x + b.w, c.x + c.w));
            y1 = lowest((int32_t)frame->height, lowest(b.y + b.h, c.y + c.h));
        }
        if (x1 <= x0 || y1 <= y0 || quad->tint >> 24 == 0) continue;
        /* A solid color is the white texel, stretched. */
        uint32_t image = 0, left = 0, top = 0;
        int32_t source[4] = {0, 0, 1, 1};
        if (quad->pixels) {
            if (!quad->pitch || !quad->height || quad->pitch > 4096 || quad->height > 4096)
                return -1;
            /* Unnamed pixels are read again every frame. */
            uint64_t key = quad->key ? quad->key : (1ull << 63) | (uintptr_t)quad->pixels;
            uint32_t revision = quad->key ? quad->revision : (uint32_t)frame_index;
            if (quad->pitch <= SMALL_SIDE && quad->height <= SMALL_SIDE) {
                if (!place(quads, quad, key, revision, &left, &top)) return 0;
            } else {
                int large = place_large(quads, quad, key, revision, frame_index);
                if (large < 0) continue; /* over the limit: leave this picture out */
                image = 1 + (uint32_t)large;
            }
            const bool mirror_x = quad->flags & 1, mirror_y = quad->flags & 2;
            /* A turned sprite samples between texels, from the far edge when mirrored. */
            const int32_t last = (quad->flags & 0x2000) ? 0 : 1;
            source[0] = s.x + (int32_t)left + (mirror_x ? s.w - last : 0);
            source[1] = s.y + (int32_t)top + (mirror_y ? s.h - last : 0);
            source[2] = mirror_x ? -s.w : s.w;
            source[3] = mirror_y ? -s.h : s.h;
        }
        if (batch.count && image != batch.image) {
            quads->batches[quads->batch_count++] = batch;
            batch.count = 0;
        }
        if (!batch.count) batch = (Batch){ .image = image, .first = count };
        instances[count] = (Instance){
            .shown = { x0, y0, x1, y1 },
            .dest = { d.x, d.y, d.w, d.h },
            .source = { source[0], source[1], source[2], source[3] },
            .tint = quad->tint,
            .flags = ((quad->flags & 0x400) != 0) | ((quad->flags & 0x3800) >> 10) |
                     (quad->flags & 0xffff0000u),
        };
        if (quad->flags & 0x800) {
            /* The geometry travels where a sprite keeps its source and rectangle. */
            instances[count].source[0] = s.x, instances[count].source[1] = s.y;
            instances[count].source[2] = s.w, instances[count].source[3] = s.h;
            instances[count].dest[0] = (int32_t)quad->pitch;
            instances[count].dest[1] = (int32_t)quad->height;
        }
        ++count;
        ++batch.count;
    }
    if (batch.count) quads->batches[quads->batch_count++] = batch;
    return 1;
}

bool switch_quads_prepare(SwitchQuads *quads, const EngineFrame *frame, uint64_t frame_index,
                          DkImageDescriptor *descriptors, uint64_t *upload_bytes) {
    if (!frame->width || !frame->height || frame->quad_count > MAX_QUADS) return false;
    if (frame->quad_count >= quads->capacity) {
        uint32_t capacity = frame->quad_count + frame->quad_count / 2 + 1;
        Upload *uploads = realloc(quads->uploads, capacity * sizeof(*uploads));
        if (uploads) quads->uploads = uploads;
        Batch *batches = realloc(quads->batches, capacity * sizeof(*batches));
        if (batches) quads->batches = batches;
        if (!uploads || !batches) return false;
        quads->capacity = capacity;
    }
    if (!reserve(quads, &quads->instances,
                 (uint64_t)(frame->quad_count ? frame->quad_count : 1) * sizeof(Instance))) return false;
    int result = collect(quads, frame, frame_index);
    if (result == 0) {
        forget(quads);
        /* The uploads queued so far are discarded, so queue these again. */
        for (int i = 0; i < LARGE_COUNT; ++i)
            if (quads->large[i].frame == frame_index) quads->large[i].key = 0;
        result = collect(quads, frame, frame_index);
    }
    if (result != 1) {
        forget(quads);
        return false;
    }
    trim_large(quads, frame_index, LARGE_BYTES);
    uint64_t total = 0;
    for (uint32_t i = 0; i < quads->upload_count; ++i) {
        Upload *upload = &quads->uploads[i];
        upload->stride = (upload->width * 4 + DK_IMAGE_LINEAR_STRIDE_ALIGNMENT - 1) &
                         ~(DK_IMAGE_LINEAR_STRIDE_ALIGNMENT - 1);
        upload->offset = (uint32_t)total;
        total += (uint64_t)upload->stride * upload->height;
        total = (total + 511) & ~(uint64_t)511;
    }
    if (total && !reserve(quads, &quads->staging, total)) return false;
    for (uint32_t i = 0; i < quads->upload_count; ++i) {
        const Upload *upload = &quads->uploads[i];
        uint8_t *to = (uint8_t *)dkMemBlockGetCpuAddr(quads->staging) + upload->offset;
        for (uint32_t row = 0; row < upload->height; ++row)
            memcpy(to + (size_t)row * upload->stride,
                   upload->pixels + (size_t)row * upload->pitch * 4, upload->width * 4);
        if (upload_bytes) *upload_bytes += (uint64_t)upload->width * upload->height * 4;
    }
    for (unsigned i = 0; i < QUAD_IMAGES; ++i) {
        const Image *image = i ? &quads->large[i - 1].image : &quads->atlas;
        if (!image->memory) continue;
        DkImageView view;
        dkImageViewDefaults(&view, &image->image);
        dkImageDescriptorInitialize(&descriptors[i], &view, false, false);
    }
    quads->white = true;
    float *canvas = dkMemBlockGetCpuAddr(quads->uniform);
    canvas[0] = (float)frame->width;
    canvas[1] = (float)frame->height;
    return true;
}

void switch_quads_upload(SwitchQuads *quads, DkCmdBuf commands) {
    if (!quads->upload_count) return;
    DkGpuAddr staging = dkMemBlockGetGpuAddr(quads->staging);
    for (uint32_t i = 0; i < quads->upload_count; ++i) {
        const Upload *upload = &quads->uploads[i];
        DkImageView view;
        dkImageViewDefaults(&view, upload->image);
        DkCopyBuf source = { .addr = staging + upload->offset, .rowLength = upload->stride };
        DkImageRect rect = { upload->x, upload->y, 0, upload->width, upload->height, 1 };
        dkCmdBufCopyBufferToImage(commands, &source, &view, &rect, 0);
    }
    dkCmdBufBarrier(commands, DkBarrier_Full, DkInvalidateFlags_Image);
}

void switch_quads_draw(SwitchQuads *quads, DkCmdBuf commands, unsigned first_slot) {
    if (!quads->batch_count) return;
    static const DkVtxAttribState attributes[] = {
        { .offset = offsetof(Instance, shown), .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Sint },
        { .offset = offsetof(Instance, dest), .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Sint },
        { .offset = offsetof(Instance, source), .size = DkVtxAttribSize_4x32, .type = DkVtxAttribType_Sint },
        { .offset = offsetof(Instance, tint), .size = DkVtxAttribSize_1x32, .type = DkVtxAttribType_Uint },
        { .offset = offsetof(Instance, flags), .size = DkVtxAttribSize_1x32, .type = DkVtxAttribType_Uint },
    };
    const DkVtxBufferState buffer = { .stride = sizeof(Instance), .divisor = 1 };
    const DkShader *shaders[] = { quads->vertex, quads->fragment };
    dkCmdBufBindShaders(commands, DkStageFlag_GraphicsMask, shaders, 2);
    dkCmdBufBindVtxAttribState(commands, attributes, sizeof(attributes) / sizeof(attributes[0]));
    dkCmdBufBindVtxBufferState(commands, &buffer, 1);
    dkCmdBufBindVtxBuffer(commands, 0, dkMemBlockGetGpuAddr(quads->instances),
                          dkMemBlockGetSize(quads->instances));
    dkCmdBufBindUniformBuffer(commands, DkStage_Vertex, 0,
                              dkMemBlockGetGpuAddr(quads->uniform), DK_UNIFORM_BUF_ALIGNMENT);
    for (uint32_t i = 0; i < quads->batch_count; ++i) {
        const Batch *batch = &quads->batches[i];
        dkCmdBufBindTexture(commands, DkStage_Fragment, 0,
                            dkMakeTextureHandle(first_slot + batch->image, 0));
        dkCmdBufDraw(commands, DkPrimitive_TriangleStrip, 4, batch->count, 0, batch->first);
    }
}

uint32_t switch_quads_draws(const SwitchQuads *quads) {
    return quads->batch_count;
}

uint64_t switch_quads_bytes(const SwitchQuads *quads) {
    return quads ? quads->bytes : 0;
}

void switch_quads_close(SwitchQuads *quads) {
    if (!quads) return;
    release(quads, &quads->atlas.memory);
    for (int i = 0; i < LARGE_COUNT; ++i) release(quads, &quads->large[i].image.memory);
    release(quads, &quads->instances);
    release(quads, &quads->staging);
    release(quads, &quads->uniform);
    free(quads->uploads);
    free(quads->batches);
    free(quads);
}
