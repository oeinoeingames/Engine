#import "quads.h"
#include <math.h>
#include <simd/simd.h>
#include <stdlib.h>
#include <string.h>

enum {
    ATLAS_SIDE = 2048,
    SMALL_SIDE = 512,        /* images up to this size share the atlas */
    LARGE_COUNT = 64,        /* images of their own, replaced least-recently-used */
    TABLE_SIZE = 8192,       /* power of two */
    TABLE_LIMIT = TABLE_SIZE / 2,
    MAX_QUADS = 1 << 20,
    PAD = 1,                 /* transparent gutter so bilinear never bleeds a neighbour */
};

/* Matches QuadInstance in shaders.inc: three int4 as scalar arrays, then the
   straight-alpha sRGB tint. 56 bytes, so the buffer stride is exact. */
typedef struct Instance {
    int32_t shown[4];        /* x0 y0 x1 y1 after clipping */
    int32_t dest[4];         /* x y w h of the stretched rectangle */
    int32_t source[4];       /* atlas x y and signed w h; 0 size means solid tint */
    uint32_t tint, flags;    /* see QUAD_* in shaders.inc */
} Instance;

typedef struct Entry {
    uint64_t key;            /* 0 is an empty place */
    uint32_t revision, width, height, x, y;
} Entry;

typedef struct Large {
    id<MTLTexture> texture;
    uint64_t key, frame;
    uint32_t revision, width, height;
} Large;

typedef struct Batch {
    uint32_t image, first, count; /* image 0 is the atlas, 1.. are Large textures */
} Batch;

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

@implementation MacQuads {
    id<MTLDevice> _device;
    id<MTLCommandQueue> _queue;
    id<MTLRenderPipelineState> _pipeline;
    id<MTLTexture> _atlas;
    Large _large[LARGE_COUNT];
    Entry _table[TABLE_SIZE];
    uint32_t _entries, _shelfX, _shelfY, _shelfHeight;
    id<MTLBuffer> _instances[MAC_QUAD_SLOTS];
    uint32_t _capacity[MAC_QUAD_SLOTS];
    Batch *_batches;
    uint32_t _batchCount, _batchCapacity;
    uint64_t _bytes;
}

- (instancetype)initWithDevice:(id<MTLDevice>)device
                       library:(id<MTLLibrary>)library
                         queue:(id<MTLCommandQueue>)queue {
    self = [super init];
    if (!self) return nil;
    _device = device;
    _queue = queue;

    MTLRenderPipelineDescriptor *descriptor = [MTLRenderPipelineDescriptor new];
    descriptor.label = @"Overlay quads";
    descriptor.vertexFunction = [library newFunctionWithName:@"quad_vertex"];
    descriptor.fragmentFunction = [library newFunctionWithName:@"quad_fragment"];
    MTLRenderPipelineColorAttachmentDescriptor *colour = descriptor.colorAttachments[0];
    colour.pixelFormat = MTLPixelFormatBGRA8Unorm; /* non-sRGB: blend the stored bytes */
    colour.blendingEnabled = YES;
    /* The shader premultiplies and gives additive quads no coverage, so one
       state both draws over and adds light, in array order. */
    colour.sourceRGBBlendFactor = MTLBlendFactorOne;
    colour.destinationRGBBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
    colour.sourceAlphaBlendFactor = MTLBlendFactorOne;
    colour.destinationAlphaBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
    NSError *error = nil;
    _pipeline = [device newRenderPipelineStateWithDescriptor:descriptor error:&error];
    if (!_pipeline) {
        fprintf(stderr, "macOS Metal quad pipeline: %s\n",
                error.localizedDescription.UTF8String ?: "unavailable");
        return nil;
    }
    if (![self makeAtlas]) return nil;
    [self forget];
    return self;
}

- (BOOL)makeAtlas {
    MTLTextureDescriptor *descriptor =
        [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                           width:ATLAS_SIDE height:ATLAS_SIDE mipmapped:NO];
    descriptor.storageMode = [self uploadStorage];
    descriptor.usage = MTLTextureUsageShaderRead;
    _atlas = [_device newTextureWithDescriptor:descriptor];
    _atlas.label = @"Quad atlas";
    if (!_atlas) return NO;
    _bytes += (uint64_t)ATLAS_SIDE * ATLAS_SIDE * 4;
    /* Metal does not clear a new texture. Zero it once so the gutters between
       packed entries stay transparent and bilinear fades into them cleanly. */
    void *zero = calloc((size_t)ATLAS_SIDE * ATLAS_SIDE, 4);
    if (!zero) return NO;
    [_atlas replaceRegion:MTLRegionMake2D(0, 0, ATLAS_SIDE, ATLAS_SIDE)
              mipmapLevel:0 withBytes:zero bytesPerRow:ATLAS_SIDE * 4];
    free(zero);
    return YES;
}

- (MTLStorageMode)uploadStorage {
#if defined(__x86_64__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    if (!_device.hasUnifiedMemory) return MTLStorageModeManaged;
#pragma clang diagnostic pop
#endif
    return MTLStorageModeShared;
}

- (void)forget {
    memset(_table, 0, sizeof(_table));
    _entries = _shelfX = _shelfY = _shelfHeight = 0;
}

- (uint64_t)residentBytes {
    return _bytes;
}

/* Position of a small image in the atlas, false when it no longer fits. */
- (BOOL)place:(const EngineQuad *)quad key:(uint64_t)key revision:(uint32_t)revision
            x:(uint32_t *)outX y:(uint32_t *)outY upload:(BOOL *)upload {
    uint32_t index = (uint32_t)((key * 0x9e3779b97f4a7c15ull) >> 40) & (TABLE_SIZE - 1);
    Entry *entry;
    for (;; index = (index + 1) & (TABLE_SIZE - 1)) {
        entry = &_table[index];
        if (!entry->key || (entry->key == key && entry->width == quad->pitch &&
                            entry->height == quad->height)) break;
    }
    if (!entry->key) {
        if (_shelfX + quad->pitch > ATLAS_SIDE) {
            _shelfX = 0;
            _shelfY += _shelfHeight;
            _shelfHeight = 0;
        }
        if (_entries >= TABLE_LIMIT || _shelfY + quad->height > ATLAS_SIDE) return NO;
        *entry = (Entry){ .key = key, .width = quad->pitch, .height = quad->height,
                          .x = _shelfX, .y = _shelfY, .revision = revision + 1 };
        _shelfX += quad->pitch + PAD;
        if (quad->height + PAD > _shelfHeight) _shelfHeight = quad->height + PAD;
        ++_entries;
    }
    *upload = entry->revision != revision;
    if (*upload) entry->revision = revision;
    *outX = entry->x;
    *outY = entry->y;
    return YES;
}

/* A texture of its own for a large image, replacing the least recently used.
   -1 on failure. Sets *upload when the pixels must be copied again. */
- (int)placeLarge:(const EngineQuad *)quad key:(uint64_t)key revision:(uint32_t)revision
            frame:(uint64_t)frame upload:(BOOL *)upload {
    int found = -1, oldest = -1;
    for (int i = 0; i < LARGE_COUNT; ++i) {
        Large *large = &_large[i];
        if (large->key == key) { found = i; break; }
        if ((!large->key || large->frame != frame) &&
            (oldest < 0 || large->frame < _large[oldest].frame)) oldest = i;
    }
    int index = found >= 0 ? found : oldest;
    if (index < 0) return -1;
    Large *large = &_large[index];
    BOOL stale = found < 0 || large->revision != revision ||
                 large->width != quad->pitch || large->height != quad->height;
    if (stale) {
        if (!large->texture || large->width != quad->pitch || large->height != quad->height) {
            if (large->texture) _bytes -= (uint64_t)large->width * large->height * 4;
            MTLTextureDescriptor *descriptor =
                [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
                                                                   width:quad->pitch height:quad->height
                                                               mipmapped:MIN(quad->pitch, quad->height) > 1];
            descriptor.storageMode = [self uploadStorage];
            descriptor.usage = MTLTextureUsageShaderRead;
            large->texture = [_device newTextureWithDescriptor:descriptor];
            if (!large->texture) return -1;
            large->texture.label = @"Quad large image";
            _bytes += (uint64_t)quad->pitch * quad->height * 4;
        }
        *upload = YES;
    } else {
        *upload = NO;
    }
    large->key = key;
    large->revision = revision;
    large->width = quad->pitch;
    large->height = quad->height;
    large->frame = frame;
    return index;
}

/* 1 done, 0 the atlas filled up, -1 failed. Also copies images and, for large
   textures that changed, records which need mipmaps regenerated. */
- (int)collect:(const EngineFrame *)frame index:(uint64_t)index slot:(NSUInteger)slot
      uploaded:(uint64_t *)uploaded regenerate:(uint64_t *)regenerate {
    Instance *instances = _instances[slot].contents;
    uint32_t count = 0;
    _batchCount = 0;
    *regenerate = 0;
    Batch batch = {0};
    for (uint32_t i = 0; i < frame->quad_count; ++i) {
        const EngineQuad *quad = &frame->quads[i];
        const EngineRect d = quad->dest, c = quad->clip, s = quad->source;
        int32_t x0 = highest(0, highest(d.x, c.x)), y0 = highest(0, highest(d.y, c.y));
        int32_t x1 = lowest((int32_t)frame->width, lowest(d.x + d.w, c.x + c.w));
        int32_t y1 = lowest((int32_t)frame->height, lowest(d.y + d.h, c.y + c.h));
        if (quad->flags & 0x2000) {
            EngineRect b = turned_bounds(d, quad->flags >> 16);
            x0 = highest(0, highest(b.x, c.x)), y0 = highest(0, highest(b.y, c.y));
            x1 = lowest((int32_t)frame->width, lowest(b.x + b.w, c.x + c.w));
            y1 = lowest((int32_t)frame->height, lowest(b.y + b.h, c.y + c.h));
        }
        if (x1 <= x0 || y1 <= y0 || quad->tint >> 24 == 0) continue;
        uint32_t image = 0, left = 0, top = 0;
        int32_t source[4] = {0, 0, 0, 0}; /* zero size: a solid tint, no texture */
        id<MTLTexture> texture = nil;
        if (quad->pixels) {
            if (!quad->pitch || !quad->height || quad->pitch > 4096 || quad->height > 4096)
                return -1;
            /* Unnamed pixels are read again every frame. */
            uint64_t key = quad->key ? quad->key : (1ull << 63) | (uintptr_t)quad->pixels;
            uint32_t revision = quad->key ? quad->revision : (uint32_t)index;
            BOOL upload = NO;
            if (quad->pitch <= SMALL_SIDE && quad->height <= SMALL_SIDE) {
                if (![self place:quad key:key revision:revision x:&left y:&top upload:&upload])
                    return 0;
                texture = _atlas;
            } else {
                int large = [self placeLarge:quad key:key revision:revision frame:index upload:&upload];
                if (large < 0) return -1;
                image = 1 + (uint32_t)large;
                texture = _large[large].texture;
            }
            if (upload) {
                [texture replaceRegion:MTLRegionMake2D(left, top, quad->pitch, quad->height)
                           mipmapLevel:0 withBytes:quad->pixels bytesPerRow:(size_t)quad->pitch * 4];
                if (uploaded) *uploaded += (uint64_t)quad->pitch * quad->height * 4;
                if (image) *regenerate |= 1ull << (image - 1);
            }
            const BOOL mirrorX = quad->flags & 1, mirrorY = quad->flags & 2;
            /* A continuous map for bilinear: walk the source rectangle from one
               edge to the other, backwards when mirrored. */
            source[0] = s.x + (int32_t)left + (mirrorX ? s.w : 0);
            source[1] = s.y + (int32_t)top + (mirrorY ? s.h : 0);
            source[2] = mirrorX ? -s.w : s.w;
            source[3] = mirrorY ? -s.h : s.h;
        }
        if (batch.count && image != batch.image) {
            _batches[_batchCount++] = batch;
            batch.count = 0;
        }
        if (!batch.count) batch = (Batch){ .image = image, .first = count };
        const BOOL shape = (quad->flags & 0x800) != 0;
        instances[count] = (Instance){
            .shown = { x0, y0, x1, y1 },
            .dest = { d.x, d.y, d.w, d.h },
            .source = { source[0], source[1], source[2], source[3] },
            .tint = quad->tint,
            .flags = ((quad->flags & 0x400) != 0) | ((quad->flags & 0x3800) >> 10) |
                     (quad->flags & 0xffff0000u),
        };
        if (shape) {
            /* The geometry travels where a sprite keeps its source and rectangle. */
            instances[count].source[0] = s.x, instances[count].source[1] = s.y;
            instances[count].source[2] = s.w, instances[count].source[3] = s.h;
            instances[count].dest[0] = (int32_t)quad->pitch;
            instances[count].dest[1] = (int32_t)quad->height;
        }
        ++count;
        ++batch.count;
    }
    if (batch.count) _batches[_batchCount++] = batch;
    return 1;
}

- (BOOL)reserveInstances:(NSUInteger)slot count:(uint32_t)quadCount {
    if (quadCount < _capacity[slot] && _instances[slot]) return YES;
    uint32_t capacity = quadCount + quadCount / 2 + 1;
    MTLResourceOptions storage = MTLResourceStorageModeShared;
#if defined(__x86_64__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    if ([self uploadStorage] == MTLStorageModeManaged) storage = MTLResourceStorageModeManaged;
#pragma clang diagnostic pop
#endif
    id<MTLBuffer> buffer = [_device newBufferWithLength:(NSUInteger)capacity * sizeof(Instance)
                                                options:storage];
    if (!buffer) return NO;
    buffer.label = @"Quad instances";
    if (_instances[slot]) _bytes -= _instances[slot].length;
    _instances[slot] = buffer;
    _bytes += buffer.length;
    _capacity[slot] = capacity;
    return YES;
}

- (BOOL)prepareFrame:(const EngineFrame *)frame index:(uint64_t)index slot:(NSUInteger)slot
            uploaded:(uint64_t *)uploaded draws:(uint32_t *)draws {
    if (!frame->width || !frame->height || frame->quad_count > MAX_QUADS || slot >= MAC_QUAD_SLOTS)
        return NO;
    if (frame->quad_count >= _batchCapacity) {
        uint32_t capacity = frame->quad_count + frame->quad_count / 2 + 1;
        Batch *batches = realloc(_batches, (size_t)capacity * sizeof(*batches));
        if (!batches) return NO;
        _batches = batches;
        _batchCapacity = capacity;
    }
    if (![self reserveInstances:slot count:frame->quad_count ? frame->quad_count : 1]) return NO;

    uint64_t regenerate = 0;
    int result = [self collect:frame index:index slot:slot uploaded:uploaded regenerate:&regenerate];
    if (result == 0) {
        /* The atlas filled up. Start fresh and lay everything out again. */
        [self forget];
        result = [self collect:frame index:index slot:slot uploaded:uploaded regenerate:&regenerate];
    }
    if (result != 1) {
        [self forget];
        return NO;
    }
#if defined(__x86_64__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    if ([self uploadStorage] == MTLStorageModeManaged)
        [_instances[slot] didModifyRange:NSMakeRange(0, _instances[slot].length)];
#pragma clang diagnostic pop
#endif
    if (regenerate) {
        /* Large images are uploaded once per revision. Build their mip chains on
           the shared queue, before the frame that samples them is committed. */
        id<MTLCommandBuffer> command = [_queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
        if (!command || !blit) return NO;
        for (int i = 0; i < LARGE_COUNT; ++i) {
            if ((regenerate & (1ull << i)) && _large[i].texture.mipmapLevelCount > 1)
                [blit generateMipmapsForTexture:_large[i].texture];
        }
        [blit endEncoding];
        [command commit];
    }
    if (draws) *draws = _batchCount;
    return YES;
}

- (void)encode:(id<MTLRenderCommandEncoder>)encoder slot:(NSUInteger)slot
         width:(uint32_t)width height:(uint32_t)height {
    if (!_batchCount || slot >= MAC_QUAD_SLOTS) return;
    simd_float2 canvas = {(float)width, (float)height};
    [encoder setRenderPipelineState:_pipeline];
    [encoder setVertexBuffer:_instances[slot] offset:0 atIndex:0];
    [encoder setVertexBytes:&canvas length:sizeof(canvas) atIndex:1];
    for (uint32_t i = 0; i < _batchCount; ++i) {
        const Batch *batch = &_batches[i];
        id<MTLTexture> texture = batch->image ? _large[batch->image - 1].texture : _atlas;
        [encoder setFragmentTexture:texture atIndex:0];
        [encoder drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:0 vertexCount:4
                  instanceCount:batch->count baseInstance:batch->first];
    }
}

@end
