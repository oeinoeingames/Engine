#import "renderer.h"
#import "audio.h"
#import "quads.h"
#import <CoreGraphics/CoreGraphics.h>
#import <ImageIO/ImageIO.h>
#include <math.h>
#include <simd/simd.h>
#include <stdio.h>

static NSString *const ShaderSource = @
#include "shaders.inc"
;

typedef struct Lighting {
    simd_float4x4 viewProjection;
    simd_float4x4 lightViewProjection;
    simd_float4 eyeAmbient;
    simd_float4 directionIntensity;
    simd_float4 colorShadow;
    simd_float4 points[4];
    simd_float4 environment;
    simd_float4 output;
} Lighting;

_Static_assert(sizeof(EngineVertex) == 112, "MSL SurfaceVertex layout");
_Static_assert(offsetof(EngineVertex, normal) == 16, "MSL normal offset");
_Static_assert(offsetof(EngineVertex, albedo) == 32, "MSL albedo offset");
_Static_assert(sizeof(Lighting) == 272, "MSL Lighting layout");

_Static_assert(sizeof(EngineFrame)==440 && sizeof(EngineScene)==272, "C frame layout");
_Static_assert(sizeof(EngineEffect)==64 && offsetof(EngineEffect, color)==32 &&
               offsetof(EngineEffect, softness)==48, "MSL effect layout");
_Static_assert(sizeof(EnginePointLight)==32, "MSL point light layout");
_Static_assert(offsetof(EngineVertex, tangent)==48 && offsetof(EngineVertex, uv)==64,"MSL map layout");
_Static_assert(offsetof(EngineVertex, uv_rect) == 80 && offsetof(EngineVertex, emission) == 96,
               "MSL atlas and emission offsets");

static Lighting make_lighting(const EngineFrame *frame, const EngineOptions *options,
                              BOOL hdr, float headroom) {
    const EngineScene *scene = &frame->scene;
    Lighting light;
    memcpy(&light.viewProjection, scene->view_projection, sizeof(light.viewProjection));
    memcpy(&light.lightViewProjection, scene->light_view_projection,
           sizeof(light.lightViewProjection));
    light.eyeAmbient = simd_make_float4(scene->eye[0], scene->eye[1],
                                        scene->eye[2], scene->ambient);
    light.directionIntensity = simd_make_float4(scene->to_light[0], scene->to_light[1],
                                                 scene->to_light[2], scene->intensity);
    light.colorShadow = simd_make_float4(scene->light_color[0], scene->light_color[1],
                                         scene->light_color[2], scene->shadow_size != 0);
    memcpy(light.points, scene->points, sizeof(light.points));
    light.environment = frame->environment
        ? simd_make_float4(frame->env_width, frame->env_height, frame->env_intensity, frame->env_yaw)
        : simd_make_float4(0, 0, 0, 0);
    light.output = simd_make_float4(exp2f(options->exposure_ev), headroom, options->debug_view, hdr);
    return light;
}

typedef struct EffectView {
    simd_float4x4 viewProjection;
    simd_float4 screen;
    simd_float4 depth;
} EffectView;
_Static_assert(sizeof(EffectView)==96, "MSL EffectView layout");

// Recover distances from depth without asking games for camera parameters.
// Projection rows give clip z = offset * clip w + numerator.
static EffectView make_effect_view(const EngineScene *scene, NSUInteger width, NSUInteger height) {
    EffectView view;
    const float *m = scene->view_projection;
    memcpy(&view.viewProjection, m, sizeof(view.viewProjection));
    simd_float3 y = simd_make_float3(m[1], m[5], m[9]);
    simd_float3 z = simd_make_float3(m[2], m[6], m[10]);
    simd_float3 w = simd_make_float3(m[3], m[7], m[11]);
    float scale = simd_length_squared(w);
    BOOL perspective = scale > 1e-8f;
    float offset = perspective ? simd_dot(z, w) / scale : 0;
    float numerator = perspective ? (m[14] - offset * m[15]) / sqrtf(scale) : 0;
    view.screen = simd_make_float4(width, height, simd_length(y), 0);
    view.depth = simd_make_float4(numerator, offset, 1 / fmaxf(simd_length(z), 1e-8f), perspective);
    return view;
}

enum MacPass { MacPassShadow, MacPassWorld, MacPassOverlay, MacPassFinal, MacPassCount };

@interface MacRendererSlot : NSObject {
@public
    id<MTLCommandBuffer> commands[MacPassCount];
}
@property(nonatomic) uint64_t frameIndex;
@property(nonatomic) id<MTLBuffer> vertices;
@property(nonatomic) uint64_t fixedKey; /* leading contents kept in vertices */
@property(nonatomic) uint32_t fixedVertices;
@property(nonatomic) id<MTLTexture> overlay;
@property(nonatomic) id<MTLTexture> depth;
@property(nonatomic) id<MTLTexture> resolvedDepth;
@property(nonatomic) id<MTLBuffer> effects;
@property(nonatomic) NSUInteger effectCount;
@property(nonatomic) id<MTLTexture> multisample;
@property(nonatomic) id<MTLTexture> fxaaSource;
@property(nonatomic) id<MTLTexture> shadow;
@end
@implementation MacRendererSlot
@end

enum { FrameSlots = 3 };
_Static_assert(FrameSlots == MAC_QUAD_SLOTS, "one quad instance buffer per in-flight frame");

static void log_metal_error(const char *operation, NSError *error) {
    fprintf(stderr, "macOS Metal %s: %s\n", operation,
            error.localizedDescription.UTF8String ?: "resource creation failed");
}

static id<MTLTexture> make_texture(id<MTLDevice> device, NSUInteger width, NSUInteger height,
                                   MTLPixelFormat format, MTLStorageMode storage,
                                   MTLTextureUsage usage, NSString *name) {
    MTLTextureDescriptor *descriptor =
        [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:format
                                                          width:width height:height mipmapped:NO];
    descriptor.storageMode = storage;
    descriptor.usage = usage;
    id<MTLTexture> texture = [device newTextureWithDescriptor:descriptor];
    texture.label = name;
    return texture;
}

static BOOL texture_matches(id<MTLTexture> texture, NSUInteger width, NSUInteger height) {
    return texture && texture.width == width && texture.height == height;
}

static BOOL resolves_depth(id<MTLDevice> device) {
#if defined(__x86_64__)
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    if ([device supportsFamily:MTLGPUFamilyMac2]) return YES;
#pragma clang diagnostic pop
#endif
    return [device supportsFamily:MTLGPUFamilyApple3];
}

static double srgb_to_linear(double value) {
    value = fmin(1.0, fmax(0.0, value));
    return value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4);
}

@implementation MacRenderer {
    id<MTLCommandQueue> _queue;
    id<MTLLibrary> _library;
    id<MTLRenderPipelineState> _overlayPipelines[2];
    id<MTLRenderPipelineState> _presentPipelines[2];
    id<MTLRenderPipelineState> _worldPipelines[6];
    id<MTLRenderPipelineState> _opaquePipelines[6];
    id<MTLRenderPipelineState> _fxaaPipelines[2];
    id<MTLRenderPipelineState> _overlayWithDepthPipelines[6];
    id<MTLRenderPipelineState> _effectPipelines[2];
    id<MTLRenderPipelineState> _shadowPipeline;
    id<MTLRenderPipelineState> _opaqueShadowPipeline;
    id<MTLDepthStencilState> _writeDepth;
    id<MTLDepthStencilState> _ignoreDepth;
    id<MTLTexture> _noShadow;
    id<MTLTexture> _capture;
    id<MTLTexture> _captureUnorm; /* non-sRGB view of _capture for the quad pass */
    MacQuads *_quads;
    id<MTLTexture> _surfaceColor;
    id<MTLTexture> _surfaceNormal;
    id<MTLTexture> _surfaceAux;
    id<MTLTexture> _environmentAtlas;
    id<MTLTexture> _white;
    id<MTLTexture> _flatNormal;
    id<MTLTexture> _blackEnvironment;
    uint64_t _surfaceKey, _environmentKey;
    BOOL _sampledDepth;
    MacClock _clock;
    MacRendererSlot *_slots[FrameSlots];
    NSUInteger _nextSlot;
    MacTiming *_timing;
}

- (instancetype)initWithTiming:(MacTiming *)timing {
    self = [super init];
    if (!self) return nil;
    _timing = timing;
    _clock = mac_clock_create();
    _device = MTLCreateSystemDefaultDevice();
    _queue = [_device newCommandQueue];
    if (!_queue) {
        log_metal_error("device or command queue unavailable", nil);
        return nil;
    }
    NSError *error = nil;
    _library = [_device newLibraryWithSource:ShaderSource options:nil error:&error];
    if (!_library) {
        log_metal_error("shader compilation", error);
        return nil;
    }
    if (![self prepareOutput:0 world:NO cutout:NO]) return nil;
    _quads = [[MacQuads alloc] initWithDevice:_device library:_library queue:_queue];
    if (!_quads) return nil;
    for (NSUInteger i = 0; i < FrameSlots; ++i) _slots[i] = [MacRendererSlot new];
    return self;
}

- (id<MTLRenderPipelineState>)pipeline:(NSString *)vertex fragment:(NSString *)fragment
                                 color:(MTLPixelFormat)color depth:(BOOL)depth blend:(BOOL)blend samples:(NSUInteger)samples {
    MTLRenderPipelineDescriptor *descriptor = [MTLRenderPipelineDescriptor new];
    descriptor.label = vertex;
    descriptor.rasterSampleCount = samples;
    if (samples > 1 && !blend) {
        descriptor.alphaToCoverageEnabled = ![fragment isEqualToString:@"opaque_fragment"];
        descriptor.colorAttachments[0].writeMask = MTLColorWriteMaskRed | MTLColorWriteMaskGreen | MTLColorWriteMaskBlue;
    }
    descriptor.vertexFunction = [_library newFunctionWithName:vertex];
    if (fragment) descriptor.fragmentFunction = [_library newFunctionWithName:fragment];
    if (depth) descriptor.depthAttachmentPixelFormat = MTLPixelFormatDepth32Float;
    MTLRenderPipelineColorAttachmentDescriptor *attachment = descriptor.colorAttachments[0];
    attachment.pixelFormat = color;
    if (blend) {
        attachment.blendingEnabled = YES;
        // Effects output premultiplied light, so one pipeline covers add and over.
        attachment.sourceRGBBlendFactor = [vertex isEqualToString:@"effect_vertex"]
            ? MTLBlendFactorOne : MTLBlendFactorSourceAlpha;
        attachment.destinationRGBBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
        attachment.sourceAlphaBlendFactor = MTLBlendFactorOne;
        attachment.destinationAlphaBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
    }
    NSError *error = nil;
    id<MTLRenderPipelineState> pipeline = [_device newRenderPipelineStateWithDescriptor:descriptor
                                                                               error:&error];
    if (!pipeline) log_metal_error(vertex.UTF8String, error);
    return pipeline;
}

- (BOOL)prepareOutput:(NSUInteger)formatIndex world:(BOOL)world cutout:(BOOL)cutout {
    NSUInteger samples = 1u << (formatIndex / 2);
    NSUInteger output = formatIndex & 1;
    MTLPixelFormat format = output ? MacHDRFormat : MacColorFormat;
    if (!_overlayPipelines[output]) {
        _overlayPipelines[output] = [self pipeline:@"overlay_vertex" fragment:@"overlay_fragment"
                                                     color:format depth:NO blend:YES samples:1];
    }
    if (!_overlayPipelines[output] || !world) return _overlayPipelines[output] != nil;

    id<MTLRenderPipelineState> __strong *pipelines = cutout ? _worldPipelines : _opaquePipelines;
    if (!pipelines[formatIndex]) {
        pipelines[formatIndex] = [self pipeline:@"world_vertex"
                                       fragment:cutout ? @"world_fragment" : @"opaque_fragment"
                                          color:format depth:YES blend:NO samples:samples];
    }
    if (!_overlayWithDepthPipelines[formatIndex]) {
        _overlayWithDepthPipelines[formatIndex] = [self pipeline:@"overlay_vertex" fragment:@"overlay_fragment"
                                                              color:format depth:YES blend:YES samples:samples];
    }
    if (!_shadowPipeline) {
        _shadowPipeline = [self pipeline:@"shadow_vertex" fragment:@"shadow_fragment"
                                  color:MTLPixelFormatInvalid depth:YES blend:NO samples:1];
        _opaqueShadowPipeline = [self pipeline:@"shadow_vertex" fragment:nil
                                         color:MTLPixelFormatInvalid depth:YES blend:NO samples:1];
        MTLDepthStencilDescriptor *depth = [MTLDepthStencilDescriptor new];
        depth.depthCompareFunction = MTLCompareFunctionLessEqual;
        depth.depthWriteEnabled = YES;
        _writeDepth = [_device newDepthStencilStateWithDescriptor:depth];
        depth.depthCompareFunction = MTLCompareFunctionAlways;
        depth.depthWriteEnabled = NO;
        _ignoreDepth = [_device newDepthStencilStateWithDescriptor:depth];
        _noShadow = make_texture(_device, 1, 1, MTLPixelFormatDepth32Float,
                                MTLStorageModePrivate, MTLTextureUsageShaderRead, @"Disabled shadow");
    }
    return pipelines[formatIndex] && _overlayWithDepthPipelines[formatIndex] &&
           _shadowPipeline && _opaqueShadowPipeline && _writeDepth && _ignoreDepth && _noShadow;
}

static BOOL ranges_valid(const EngineRange *ranges, uint32_t count, uint32_t vertices) {
    if (!ranges) return YES;
    for (uint32_t i = 0; i < count; ++i) {
        if (ranges[i].first > vertices || ranges[i].count > vertices - ranges[i].first) return NO;
    }
    return YES;
}

static void draw_ranges(id<MTLRenderCommandEncoder> encoder, const EngineRange *ranges,
                        uint32_t count, uint32_t vertices) {
    EngineRange all = {0, vertices};
    if (!ranges) {
        ranges = &all;
        count = 1;
    }
    for (uint32_t i = 0; i < count; ++i) {
        [encoder drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:ranges[i].first
                    vertexCount:ranges[i].count];
    }
}

static uint64_t command_gpu_ns(id<MTLCommandBuffer> command) {
    if (command.GPUStartTime <= 0 || command.GPUEndTime < command.GPUStartTime) return 0;
    return (uint64_t)((command.GPUEndTime - command.GPUStartTime) * 1e9);
}

- (BOOL)completeSlot:(MacRendererSlot *)slot wait:(BOOL)wait options:(const EngineOptions *)options {
    id<MTLCommandBuffer> last = nil;
    for (NSUInteger pass = 0; pass < MacPassCount; ++pass) {
        if (slot->commands[pass]) last = slot->commands[pass];
    }
    if (!last) return YES;
    if (wait) [last waitUntilCompleted];
    if (last.status < MTLCommandBufferStatusCompleted) return NO;

    uint64_t durations[MacPassCount] = {0};
    uint64_t total = 0;
    BOOL completeTiming = YES;
    for (NSUInteger pass = 0; pass < MacPassCount; ++pass) {
        id<MTLCommandBuffer> command = slot->commands[pass];
        if (!command) continue;
        if (command.status == MTLCommandBufferStatusError) {
            log_metal_error("command buffer", command.error);
            _failed = YES;
        } else {
            durations[pass] = command_gpu_ns(command);
            total += durations[pass];
        }
        completeTiming &= durations[pass] != 0;
        slot->commands[pass] = nil;
    }
    if (!completeTiming) total = 0;
    if (total) mac_timing_add(_timing, total);
    EngineSample *sample = mac_sample(options, slot.frameIndex);
    if (sample) {
        sample->gpu_ns = total;
        sample->shadow_ns = durations[MacPassShadow];
        sample->world_ns = durations[MacPassWorld];
        sample->overlay_ns = durations[MacPassOverlay];
    }
    return YES;
}

- (BOOL)readyWaiting:(BOOL)wait options:(const EngineOptions *)options {
    return [self completeSlot:_slots[_nextSlot] wait:wait options:options] && !_failed;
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

- (id<MTLTexture>)uploadTexture:(const void *)bytes width:(NSUInteger)width height:(NSUInteger)height
                         format:(MTLPixelFormat)format name:(NSString *)label mipmapped:(BOOL)mip count:(uint64_t *)uploaded {
    MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:format
        width:width height:height mipmapped:mip];
    desc.storageMode = [self uploadStorage];
    desc.usage = MTLTextureUsageShaderRead;
    id<MTLTexture> texture = [_device newTextureWithDescriptor:desc];
    texture.label = label;
    if (texture) {
        size_t row = width * (format == MTLPixelFormatRGBA16Float ? 8 : 4);
        [texture replaceRegion:MTLRegionMake2D(0, 0, width, height)
                   mipmapLevel:0 withBytes:bytes bytesPerRow:row];
        *uploaded += row * height;
    }
    return texture;
}

- (BOOL)uploadOverlay:(const EngineFrame *)frame slot:(MacRendererSlot *)slot count:(uint64_t *)uploaded {
    if (!texture_matches(slot.overlay, frame->width, frame->height)) {
        slot.overlay = make_texture(_device, frame->width, frame->height, MTLPixelFormatRGBA8Unorm_sRGB,
                                    [self uploadStorage], MTLTextureUsageShaderRead, @"Straight-alpha overlay");
        if (!slot.overlay) return NO;
    }
    [slot.overlay replaceRegion:MTLRegionMake2D(0, 0, frame->width, frame->height)
                    mipmapLevel:0 withBytes:frame->rgba bytesPerRow:(size_t)frame->width * 4];
    *uploaded += (uint64_t)frame->width * frame->height * 4;
    return YES;
}

- (BOOL)uploadSurface:(const EngineFrame *)frame count:(uint64_t *)uploaded {
    if (!_white) {
        const uint8_t white[4] = {255, 255, 255, 255};
        const uint8_t flat[4] = {128, 128, 255, 255};
        const uint16_t black[4] = {0};
        _white = [self uploadTexture:white width:1 height:1 format:MTLPixelFormatRGBA8Unorm_sRGB
                                 name:@"Default color and aux" mipmapped:NO count:uploaded];
        _flatNormal = [self uploadTexture:flat width:1 height:1 format:MTLPixelFormatRGBA8Unorm
                                       name:@"Default normal" mipmapped:NO count:uploaded];
        _blackEnvironment = [self uploadTexture:black width:1 height:1 format:MTLPixelFormatRGBA16Float
                                              name:@"Default environment" mipmapped:NO count:uploaded];
        if (!_white || !_flatNormal || !_blackEnvironment) return NO;
    }
    uint64_t key = frame->surface_key;
    if (!key) {
        _surfaceColor = _surfaceNormal = _surfaceAux = nil;
        _surfaceKey = 0;
        return YES;
    }
    NSUInteger w = frame->surface_width, h = frame->surface_height;
    if (!w || !h || w > 2048 || h > 2048 || !frame->surface_color || !frame->surface_normal) return NO;
    BOOL mip = (frame->scene.reserved == ENGINE_AA_MSAA_4X || frame->scene.reserved == ENGINE_AA_MSAA_2X) && frame->surface_aux && MIN(w,h)>1;
    if ((_surfaceColor.mipmapLevelCount > 1) == mip && _surfaceKey == key && texture_matches(_surfaceColor, w, h) &&
        (_surfaceAux != nil) == (frame->surface_aux != NULL)) return YES;

    // Submitted command buffers retain their immutable texture revision.
    _surfaceColor = [self uploadTexture:frame->surface_color width:w height:h
                                 format:MTLPixelFormatRGBA8Unorm_sRGB name:@"Base color and roughness" mipmapped:mip
                                  count:uploaded];
    _surfaceNormal = [self uploadTexture:frame->surface_normal width:w height:h
                                  format:MTLPixelFormatRGBA8Unorm name:@"Normals and metallic" mipmapped:NO count:uploaded];
    _surfaceAux = frame->surface_aux
        ? [self uploadTexture:frame->surface_aux width:w height:h format:MTLPixelFormatRGBA8Unorm_sRGB
                         name:@"Emission and opacity" mipmapped:mip count:uploaded]
        : nil;
    if (_surfaceAux.mipmapLevelCount > 1 && _surfaceColor) {
        id<MTLCommandBuffer> build = [_queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [build blitCommandEncoder];
        if (!blit) return NO;
        [blit generateMipmapsForTexture:_surfaceColor];
        [blit generateMipmapsForTexture:_surfaceAux];
        [blit endEncoding];
        [build commit];
    }
    _surfaceKey = key;
    return _surfaceColor && _surfaceNormal && (!frame->surface_aux || _surfaceAux);
}

- (BOOL)uploadEnvironment:(const EngineFrame *)frame count:(uint64_t *)uploaded {
    if (!frame->environment) {
        _environmentAtlas = nil;
        _environmentKey = 0;
        return YES;
    }
    uint32_t w = frame->env_width, h = frame->env_height;
    if (h < 32 || h > 1024 || (h & (h - 1)) || w != 2 * h ||
        !isfinite(frame->env_intensity) || !isfinite(frame->env_yaw)) {
        fprintf(stderr, "macOS Metal rejected an invalid environment atlas\n");
        return NO;
    }
    if (frame->env_key && _environmentKey == frame->env_key &&
        texture_matches(_environmentAtlas, w, 2 * h)) return YES;
    _environmentAtlas = [self uploadTexture:frame->environment width:w height:2 * h
                                     format:MTLPixelFormatRGBA16Float name:@"Prefiltered environment atlas" mipmapped:NO
                                      count:uploaded];
    _environmentKey = frame->env_key;
    return _environmentAtlas != nil;
}

- (BOOL)uploadScene:(const EngineFrame *)frame slot:(MacRendererSlot *)slot
              width:(NSUInteger)width height:(NSUInteger)height count:(uint64_t *)uploaded {
    const EngineScene *scene = &frame->scene;
    size_t bytes = (size_t)scene->vertex_count * sizeof(EngineVertex);
    if (bytes > _device.maxBufferLength) return NO;
    if (slot.vertices.length < bytes) {
        size_t capacity = MAX((size_t)4096, slot.vertices.length);
        while (capacity < bytes && capacity <= _device.maxBufferLength / 2) capacity *= 2;
        slot.vertices = [_device newBufferWithLength:MAX(bytes, capacity)
                                             options:MTLResourceStorageModeShared];
        slot.vertices.label = @"World vertex upload";
        slot.fixedVertices = 0;
        if (!slot.vertices) return NO;
    }
    // Each slot keeps its own copy, so a new key costs one full upload per slot.
    size_t resident = frame->fixed_vertices && slot.fixedVertices == frame->fixed_vertices &&
        slot.fixedKey == frame->fixed_key ? (size_t)frame->fixed_vertices * sizeof(EngineVertex) : 0;
    memcpy((uint8_t *)slot.vertices.contents + resident, (const uint8_t *)scene->vertices + resident,
           bytes - resident);
    slot.fixedVertices = frame->fixed_vertices;
    slot.fixedKey = frame->fixed_key;
    *uploaded += bytes - resident;
    uint32_t size = scene->shadow_size;
    if (size && !texture_matches(slot.shadow, size, size)) {
        slot.shadow = make_texture(_device, size, size, MTLPixelFormatDepth32Float,
                                   MTLStorageModePrivate,
                                   MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead,
                                   @"Directional shadow depth");
        if (!slot.shadow) return NO;
    }
    return YES;
}

- (BOOL)uploadEffects:(const EngineFrame *)frame slot:(MacRendererSlot *)slot
          formatIndex:(NSUInteger)formatIndex count:(uint64_t *)uploaded {
    if (!_effectPipelines[formatIndex]) {
        _effectPipelines[formatIndex] = [self pipeline:@"effect_vertex" fragment:@"effect_fragment"
            color:formatIndex ? MacHDRFormat : MacColorFormat depth:NO blend:YES samples:1];
        if (!_effectPipelines[formatIndex]) return NO;
    }
    size_t bytes = frame->effect_count * sizeof(EngineEffect);
    if (slot.effects.length < bytes) {
        slot.effects = [_device newBufferWithLength:MAX(bytes * 2, (size_t)4096)
                                            options:MTLResourceStorageModeShared];
        slot.effects.label = @"Effect upload";
        if (!slot.effects) return NO;
    }
    memcpy(slot.effects.contents, frame->effects, bytes);
    *uploaded += bytes;
    return YES;
}

- (BOOL)encodeShadow:(id<MTLCommandBuffer>)command slot:(MacRendererSlot *)slot
            lighting:(const Lighting *)light frame:(const EngineFrame *)frame {
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.depthAttachment.texture = slot.shadow;
    pass.depthAttachment.loadAction = MTLLoadActionClear;
    pass.depthAttachment.storeAction = MTLStoreActionStore;
    pass.depthAttachment.clearDepth = 1;
    id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
    if (!encoder) return NO;
    encoder.label = @"Directional depth";
    [encoder setRenderPipelineState:_surfaceAux ? _shadowPipeline : _opaqueShadowPipeline];
    [encoder setDepthStencilState:_writeDepth];
    [encoder setDepthBias:0.0002 slopeScale:1.0 clamp:0.002];
    [encoder setVertexBuffer:slot.vertices offset:0 atIndex:0];
    [encoder setVertexBytes:light length:sizeof(*light) atIndex:1];
    if (_surfaceAux) [encoder setFragmentTexture:_surfaceAux atIndex:3];
    draw_ranges(encoder, frame->shadow_ranges, frame->shadow_range_count, frame->scene.vertex_count);
    [encoder endEncoding];
    return YES;
}

- (BOOL)encodeColor:(id<MTLCommandBuffer>)command slot:(MacRendererSlot *)slot
              frame:(const EngineFrame *)frame lighting:(const Lighting *)light
             target:(id<MTLTexture>)target formatIndex:(NSUInteger)formatIndex
               world:(BOOL)world effects:(BOOL)effects overlay:(BOOL)overlay loadColor:(BOOL)loadColor {
    // Filter the resolved world before drawing the HUD. In split mode the
    // overlay arrives in its own loadColor pass and must not filter twice.
    BOOL filter = world && slot.fxaaSource && target != slot.fxaaSource;
    if (filter) {
        if (![self encodeColor:command slot:slot frame:frame lighting:light target:slot.fxaaSource
            formatIndex:formatIndex world:YES effects:NO overlay:NO loadColor:NO]) return NO;
        world = NO;
    } else if (world && effects) {
        // Effects sample the finished depth, so they need a pass of their own.
        if (![self encodeColor:command slot:slot frame:frame lighting:light target:target
            formatIndex:formatIndex world:YES effects:NO overlay:NO loadColor:loadColor]) return NO;
        world = NO;
        loadColor = YES;
        formatIndex &= 1;
    }
    const float *clear = frame->scene.clear_rgb;
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture = target;
    pass.colorAttachments[0].loadAction = loadColor ? MTLLoadActionLoad : MTLLoadActionClear;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    pass.colorAttachments[0].clearColor = MTLClearColorMake(srgb_to_linear(clear[0]),
                                                           srgb_to_linear(clear[1]),
                                                           srgb_to_linear(clear[2]), 1);
    if (world) {
        if (slot.multisample) {
            pass.colorAttachments[0].texture = slot.multisample;
            pass.colorAttachments[0].resolveTexture = target;
            pass.colorAttachments[0].storeAction = MTLStoreActionMultisampleResolve;
        }
        pass.depthAttachment.texture = slot.depth;
        pass.depthAttachment.loadAction = MTLLoadActionClear;
        pass.depthAttachment.storeAction = MTLStoreActionDontCare;
        pass.depthAttachment.clearDepth = 1;
        if (slot.effectCount && slot.multisample) {
            pass.depthAttachment.resolveTexture = slot.resolvedDepth;
            pass.depthAttachment.storeAction = MTLStoreActionMultisampleResolve;
        } else if (slot.effectCount) {
            pass.depthAttachment.storeAction = MTLStoreActionStore;
        }
    }
    id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
    if (!encoder) return NO;
    encoder.label = world ? (overlay ? @"Forward PBR and overlay" : @"Forward PBR") : @"2D overlay";
    if (world) {
        [encoder setRenderPipelineState:(_surfaceAux ? _worldPipelines : _opaquePipelines)[formatIndex]];
        [encoder setDepthStencilState:_writeDepth];
        [encoder setVertexBuffer:slot.vertices offset:0 atIndex:0];
        [encoder setVertexBytes:light length:sizeof(*light) atIndex:1];
        [encoder setFragmentBytes:light length:sizeof(*light) atIndex:1];
        if (_surfaceAux) {
            uint32_t coverage = slot.multisample != nil;
            [encoder setFragmentBytes:&coverage length:sizeof(coverage) atIndex:2];
        }
        [encoder setFragmentTexture:frame->scene.shadow_size ? slot.shadow : _noShadow atIndex:0];
        [encoder setFragmentTexture:_surfaceColor ?: _white atIndex:1];
        [encoder setFragmentTexture:_surfaceNormal ?: _flatNormal atIndex:2];
        [encoder setFragmentTexture:_surfaceAux ?: _white atIndex:3];
        [encoder setFragmentTexture:_environmentAtlas ?: _blackEnvironment atIndex:4];
        draw_ranges(encoder, frame->view_ranges, frame->view_range_count, frame->scene.vertex_count);
        if (overlay) [encoder setDepthStencilState:_ignoreDepth];
    }
    if (filter) {
        [encoder setRenderPipelineState:_fxaaPipelines[formatIndex]];
        [encoder setFragmentTexture:slot.fxaaSource atIndex:0];
        [encoder drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    }
    if (effects) {
        EffectView view = make_effect_view(&frame->scene, target.width, target.height);
        [encoder setRenderPipelineState:_effectPipelines[formatIndex]];
        [encoder setVertexBuffer:slot.effects offset:0 atIndex:0];
        [encoder setVertexBytes:&view length:sizeof(view) atIndex:1];
        [encoder setFragmentBytes:&view length:sizeof(view) atIndex:1];
        [encoder setFragmentTexture:slot.multisample ? slot.resolvedDepth : slot.depth atIndex:0];
        [encoder drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:0 vertexCount:4
                  instanceCount:slot.effectCount];
    }
    if (overlay) {
        id<MTLRenderPipelineState> pipeline = world ? _overlayWithDepthPipelines[formatIndex]
                                                     : _overlayPipelines[formatIndex];
        [encoder setRenderPipelineState:pipeline];
        [encoder setFragmentTexture:slot.overlay atIndex:0];
        [encoder drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    }
    [encoder endEncoding];
    return YES;
}

- (id<MTLCommandBuffer>)commandNamed:(NSString *)name {
    id<MTLCommandBuffer> command = [_queue commandBuffer];
    command.label = name;
    return command;
}

- (BOOL)encodeScaledColor:(id<MTLCommandBuffer>)command source:(id<MTLTexture>)source
               destination:(id<MTLTexture>)destination formatIndex:(NSUInteger)formatIndex {
    if (!_presentPipelines[formatIndex]) {
        _presentPipelines[formatIndex] = [self pipeline:@"overlay_vertex" fragment:@"present_fragment"
                                                 color:destination.pixelFormat depth:NO blend:NO samples:1];
    }
    if (!_presentPipelines[formatIndex]) return NO;
    EngineRenderViewport viewport = engine_host_render_viewport(
        (uint32_t)destination.width, (uint32_t)destination.height,
        (uint32_t)source.width, (uint32_t)source.height);
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture = destination;
    pass.colorAttachments[0].loadAction = MTLLoadActionClear;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    pass.colorAttachments[0].clearColor = MTLClearColorMake(0, 0, 0, 1);
    id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
    if (!encoder) return NO;
    encoder.label = @"Scale internal frame";
    [encoder setRenderPipelineState:_presentPipelines[formatIndex]];
    [encoder setViewport:(MTLViewport){viewport.x, viewport.y, viewport.width, viewport.height, 0, 1}];
    [encoder setScissorRect:(MTLScissorRect){viewport.x, viewport.y, viewport.width, viewport.height}];
    [encoder setFragmentTexture:source atIndex:0];
    [encoder drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    [encoder endEncoding];
    return YES;
}

// Draw the prepared overlay quads over `target` (always _capture). The pass
// uses a non-sRGB view so blending happens on the stored sRGB bytes, matching
// the CPU rasterizer and the Switch host. With no world behind, the view is
// cleared to the scene colour; its raw bytes are the sRGB values directly.
- (BOOL)encodeQuads:(id<MTLCommandBuffer>)command slot:(NSUInteger)slot
             target:(id<MTLTexture>)target frame:(const EngineFrame *)frame load:(BOOL)load {
    if (!_captureUnorm) {
        _captureUnorm = [target newTextureViewWithPixelFormat:MTLPixelFormatBGRA8Unorm];
        if (!_captureUnorm) return NO;
        _captureUnorm.label = @"Quad composite (non-sRGB view)";
    }
    const float *clear = frame->scene.clear_rgb;
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture = _captureUnorm;
    pass.colorAttachments[0].loadAction = load ? MTLLoadActionLoad : MTLLoadActionClear;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    pass.colorAttachments[0].clearColor = MTLClearColorMake(clear[0], clear[1], clear[2], 1);
    id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
    if (!encoder) return NO;
    encoder.label = @"Overlay quads";
    [_quads encode:encoder slot:slot width:frame->width height:frame->height];
    [encoder endEncoding];
    return YES;
}

- (BOOL)submitFrame:(const EngineFrame *)frame drawable:(id<CAMetalDrawable>)drawable
              width:(NSUInteger)width height:(NSUInteger)height keepCapture:(BOOL)keepCapture
         outputMode:(uint32_t)outputMode headroom:(float)headroom
            options:(const EngineOptions *)options index:(uint64_t)index {
    const EngineScene *scene = &frame->scene;
    BOOL world = scene->vertex_count != 0;
    // The engine sends either a rasterized overlay or GPU quads, never both.
    BOOL quads = frame->quads != NULL;
    BOOL overlay = frame->rgba != NULL && !quads;
    uint32_t shadowSize = scene->shadow_size;
    BOOL shadow = world && shadowSize != 0;
    BOOL effects = world && frame->effect_count && !options->debug_view;
    if (((overlay || quads) && (!frame->width || !frame->height || frame->width > 16384 || frame->height > 16384)) ||
        (world && (!scene->vertices || scene->vertex_count % 3 ||
                   frame->fixed_vertices > scene->vertex_count ||
                   !ranges_valid(frame->view_ranges, frame->view_range_count, scene->vertex_count) ||
                   !ranges_valid(frame->shadow_ranges, frame->shadow_range_count, scene->vertex_count) ||
                   shadowSize > 2048 || (shadowSize & (shadowSize - 1)))) ||
        (effects && (!frame->effects || frame->effect_count > ENGINE_MAX_EFFECTS))) {
        fprintf(stderr, "macOS Metal rejected an invalid frame packet\n");
        return NO;
    }
    // Overlay quads blend on stored sRGB bytes, so they compose into an SDR
    // target viewed as non-sRGB. A quad frame therefore presents as SDR.
    NSUInteger formatIndex = !quads && outputMode != ENGINE_OUTPUT_SDR;
    float aa = world && !options->debug_view ? scene->reserved : ENGINE_AA_OFF;
    NSUInteger requested = aa == ENGINE_AA_MSAA_4X ? 4 : aa == ENGINE_AA_MSAA_2X ? 2 : 1;
    BOOL msaa = requested > 1 && [_device supportsTextureSampleCount:requested];
    // Sampling multisampled depth needs a resolve. Older GPUs use FXAA instead.
    if (effects && !resolves_depth(_device)) msaa = NO;
    BOOL fxaa = aa == ENGINE_AA_FXAA || (requested > 1 && !msaa);
    NSUInteger pipelineIndex = formatIndex + (msaa ? requested : 0);
    if (![self prepareOutput:pipelineIndex world:world cutout:frame->surface_aux && frame->surface_key]) return NO;
    EngineSample *sample = mac_sample(options, index);
    uint64_t uploadStart = sample ? mac_now_ns(_clock) : 0;
    uint64_t uploaded = 0;
    MacRendererSlot *slot = _slots[_nextSlot];
    if (overlay && ![self uploadOverlay:frame slot:slot count:&uploaded]) return NO;
    uint32_t quadDraws = 0;
    if (quads && ![_quads prepareFrame:frame index:index slot:_nextSlot
                             uploaded:&uploaded draws:&quadDraws]) return NO;
    if (world) {
        if (![self uploadScene:frame slot:slot width:width height:height count:&uploaded] ||
            ![self uploadSurface:frame count:&uploaded] ||
            ![self uploadEnvironment:frame count:&uploaded]) return NO;
        if (!shadow) slot.shadow = nil;
        slot.effectCount = effects ? frame->effect_count : 0;
        if (effects && ![self uploadEffects:frame slot:slot formatIndex:formatIndex count:&uploaded]) return NO;
        // Stay sampleable once used. Effects come and go every few frames.
        _sampledDepth |= effects;
    } else {
        slot.vertices = nil;
        slot.fixedVertices = 0;
        slot.depth = nil;
        slot.resolvedDepth = nil;
        slot.effects = nil;
        slot.effectCount = 0;
        slot.shadow = nil;
        _surfaceColor = _surfaceNormal = _surfaceAux = _environmentAtlas = nil;
        _surfaceKey = _environmentKey = 0;
    }

    MTLPixelFormat format = formatIndex ? MacHDRFormat : MacColorFormat;
    // Transient attachments live in tile memory on Apple GPUs.
    if (!msaa) slot.multisample = nil;
    if (!fxaa) slot.fxaaSource = nil;
    else {
        if (!_fxaaPipelines[formatIndex]) {
            _fxaaPipelines[formatIndex] = [self pipeline:@"overlay_vertex" fragment:@"fxaa_fragment"
                color:format depth:NO blend:NO samples:1];
        }
        if (!texture_matches(slot.fxaaSource,width,height) || slot.fxaaSource.pixelFormat != format) {
            slot.fxaaSource = make_texture(_device,width,height,format,MTLStorageModePrivate,
                MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead,@"FXAA world color");
        }
        if (!slot.fxaaSource || !_fxaaPipelines[formatIndex]) return NO;
    }
    NSUInteger samples = msaa ? requested : 1;
    BOOL readDepth = _sampledDepth && !msaa;
    if (world && (!texture_matches(slot.depth, width, height) || slot.depth.sampleCount != samples ||
                  (readDepth && !(slot.depth.usage & MTLTextureUsageShaderRead)) ||
                  (msaa && slot.multisample.pixelFormat != format))) {
        MTLTextureDescriptor *desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:
            MTLPixelFormatDepth32Float width:width height:height mipmapped:NO];
        desc.storageMode = !readDepth && [_device supportsFamily:MTLGPUFamilyApple1]
            ? MTLStorageModeMemoryless : MTLStorageModePrivate;
        desc.usage = MTLTextureUsageRenderTarget | (readDepth ? MTLTextureUsageShaderRead : 0);
        if (msaa) desc.textureType = MTLTextureType2DMultisample;
        desc.sampleCount = samples;
        slot.depth = [_device newTextureWithDescriptor:desc];
        if (!slot.depth) return NO;
        if (msaa) {
            desc.pixelFormat = format;
            slot.multisample = [_device newTextureWithDescriptor:desc];
            if (!slot.multisample) return NO;
        }
    }
    if (!msaa) slot.resolvedDepth = nil;
    else if (effects && !texture_matches(slot.resolvedDepth, width, height)) {
        slot.resolvedDepth = make_texture(_device, width, height, MTLPixelFormatDepth32Float, MTLStorageModePrivate,
            MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead, @"Resolved world depth");
        if (!slot.resolvedDepth) return NO;
    }
    id<MTLTexture> target = drawable.texture;
    BOOL scaled = target && !texture_matches(target, width, height);
    // Quads compose into _capture so it can be viewed as non-sRGB (drawables cannot).
    if (keepCapture || !target || scaled || quads) {
        if (!texture_matches(_capture, width, height) || _capture.pixelFormat != format) {
            _capture = make_texture(_device, width, height, format, MTLStorageModePrivate,
                                    MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead |
                                    MTLTextureUsagePixelFormatView, @"Internal color");
            _captureUnorm = nil;
            if (!_capture) return NO;
        }
        target = _capture;
    } else {
        _capture = nil;
        _captureUnorm = nil;
    }
    uint64_t encodeStart = sample ? mac_now_ns(_clock) : 0;
    if (sample) {
        sample->upload_ns = encodeStart - uploadStart;
        sample->upload_bytes = uploaded;
        sample->vertices = scene->vertex_count;
        sample->draws = world + shadow + effects + (quads ? quadDraws : overlay) + fxaa + scaled;
        sample->render_width = width;
        sample->render_height = height;
    }

    // Individual command buffers supply real pass timings even without a GPU counter set.
    // Normal gameplay uses a single buffer and combines world and overlay in one pass.
    BOOL split = options->split_passes;
    id<MTLCommandBuffer> commands[MacPassCount] = {nil};
    Lighting light = world ? make_lighting(frame, options, formatIndex, headroom) : (Lighting){0};
    if (!split) {
        id<MTLCommandBuffer> command = commands[MacPassFinal] = [self commandNamed:@"Engine frame"];
        if (!command ||
            (shadow && ![self encodeShadow:command slot:slot lighting:&light frame:frame])) return NO;
        if (quads) {
            if (world && ![self encodeColor:command slot:slot frame:frame lighting:&light target:target
                                formatIndex:pipelineIndex world:YES effects:effects overlay:NO loadColor:NO]) return NO;
            if (![self encodeQuads:command slot:_nextSlot target:target frame:frame load:world]) return NO;
        } else if (![self encodeColor:command slot:slot frame:frame lighting:&light target:target
                          formatIndex:pipelineIndex world:world effects:effects overlay:overlay loadColor:NO]) return NO;
    } else {
        if (shadow) {
            id<MTLCommandBuffer> command = commands[MacPassShadow] = [self commandNamed:@"Engine shadow"];
            if (!command || ![self encodeShadow:command slot:slot lighting:&light
                                          frame:frame]) return NO;
        }
        if (world) {
            id<MTLCommandBuffer> command = commands[MacPassWorld] = [self commandNamed:@"Engine world"];
            if (!command ||
                ![self encodeColor:command slot:slot frame:frame lighting:&light target:target
                        formatIndex:pipelineIndex world:YES effects:effects overlay:NO loadColor:NO]) return NO;
        }
        if (quads) {
            id<MTLCommandBuffer> command = commands[MacPassOverlay] = [self commandNamed:@"Engine quads"];
            if (!command || ![self encodeQuads:command slot:_nextSlot target:target frame:frame load:world]) return NO;
        } else if (overlay || !world) {
            NSUInteger pass = overlay ? MacPassOverlay : MacPassFinal;
            id<MTLCommandBuffer> command = commands[pass] = [self commandNamed:overlay ? @"Engine overlay" : @"Engine clear"];
            if (!command ||
                ![self encodeColor:command slot:slot frame:frame lighting:&light target:target
                        formatIndex:formatIndex world:NO effects:NO overlay:overlay loadColor:world]) return NO;
        }
    }
    if (drawable && target != drawable.texture) {
        if (!commands[MacPassFinal]) commands[MacPassFinal] = [self commandNamed:@"Engine presentation"];
        if (scaled) {
            if (![self encodeScaledColor:commands[MacPassFinal] source:target
                              destination:drawable.texture formatIndex:formatIndex]) return NO;
        } else {
            id<MTLBlitCommandEncoder> blit = [commands[MacPassFinal] blitCommandEncoder];
            if (!blit) return NO;
            [blit copyFromTexture:target toTexture:drawable.texture];
            [blit endEncoding];
        }
    }

    id<MTLCommandBuffer> last = nil;
    for (NSUInteger pass = 0; pass < MacPassCount; ++pass) {
        if (commands[pass]) last = commands[pass];
    }
    if (drawable) {
        uint64_t presentStart = sample ? mac_now_ns(_clock) : 0;
        [last presentDrawable:drawable];
        if (sample) sample->present_ns = mac_now_ns(_clock) - presentStart;
    }
    for (NSUInteger pass = 0; pass < MacPassCount; ++pass) {
        [commands[pass] commit];
        slot->commands[pass] = commands[pass];
    }
    if (sample) sample->encode_ns = mac_now_ns(_clock) - encodeStart - sample->present_ns;
    slot.frameIndex = index;
    _nextSlot = (_nextSlot + 1) % FrameSlots;
    NSUInteger allocation = _device.currentAllocatedSize;
    if (sample) sample->gpu_bytes = allocation;
    _peakGPUBytes = MAX(_peakGPUBytes, allocation);
    return YES;
}

- (void)finish:(const EngineOptions *)options {
    for (NSUInteger i = 0; i < FrameSlots; ++i) {
        [self completeSlot:_slots[(_nextSlot + i) % FrameSlots] wait:YES options:options];
    }
}

- (BOOL)writePNG:(NSString *)pngPath pfm:(NSString *)pfmPath peak:(float *)peak {
    if (!_capture) {
        fprintf(stderr, "macOS Metal capture requested before a frame was submitted\n");
        return NO;
    }
    const NSUInteger width = _capture.width;
    const NSUInteger height = _capture.height;
    // 256-byte rows satisfy Metal's buffer-copy alignment across Mac GPU families.
    const BOOL hdr = _capture.pixelFormat == MacHDRFormat;
    const NSUInteger row = (width * (hdr ? 8 : 4) + 255) & ~(NSUInteger)255;
    __attribute__((objc_precise_lifetime))
    id<MTLBuffer> pixels = [_device newBufferWithLength:row * height
                                              options:MTLResourceStorageModeShared];
    id<MTLCommandBuffer> command = [_queue commandBuffer];
    id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
    if (!pixels || !blit) return NO;
    [blit copyFromTexture:_capture sourceSlice:0 sourceLevel:0
             sourceOrigin:MTLOriginMake(0, 0, 0)
               sourceSize:MTLSizeMake(width, height, 1) toBuffer:pixels
        destinationOffset:0 destinationBytesPerRow:row destinationBytesPerImage:row * height];
    [blit endEncoding];
    [command commit];
    [command waitUntilCompleted];
    _peakGPUBytes = MAX(_peakGPUBytes, _device.currentAllocatedSize);
    if (command.status != MTLCommandBufferStatusCompleted) {
        log_metal_error("readback", command.error);
        return NO;
    }

    uint8_t *readback = pixels.contents;
    if (!readback) return NO;
    NSUInteger pngRow = hdr ? width * 4 : row;
    __attribute__((objc_precise_lifetime)) NSMutableData *sdr = hdr && pngPath
        ? [NSMutableData dataWithLength:pngRow * height] : nil;
    uint8_t *pngBytes = hdr ? sdr.mutableBytes : readback;
    if (pngPath && !pngBytes) return NO;
    NSMutableData *pfm = nil;
    uint8_t *pfmBytes = NULL;
    if (pfmPath) {
        NSString *header = [NSString stringWithFormat:@"PF\n%lu %lu\n-1.0\n", width, height];
        NSData *headerData = [header dataUsingEncoding:NSUTF8StringEncoding];
        pfm = [NSMutableData dataWithLength:headerData.length + width * height * 3 * sizeof(float)];
        uint8_t *contents = pfm.mutableBytes;
        if (!contents) return NO;
        memcpy(contents, headerData.bytes, headerData.length);
        pfmBytes = contents + headerData.length;
    }

    float linearPeak = 0;
    uint8_t bytePeak = 0;
    static const unsigned BGRAChannels[] = {2, 1, 0};
    for (NSUInteger y = 0; y < height; ++y) {
        uint8_t *src = readback + y * row;
        uint8_t *dst = pngBytes ? pngBytes + y * pngRow : NULL;
        uint8_t *pfmRow = pfmBytes ? pfmBytes + (height - 1 - y) * width * 3 * sizeof(float) : NULL;
        for (NSUInteger x = 0; x < width; ++x) {
            for (NSUInteger c = 0; c < 3; ++c) {
                float linear = 0;
                if (hdr) {
                    linear = ((const _Float16 *)src)[4 * x + c];
                    if (!isfinite(linear)) linear = 0;
                    linearPeak = fmaxf(linearPeak, linear);
                    if (dst) {
                        float v = fminf(1, fmaxf(linear, 0));
                        float encoded = v <= 0.0031308f ? 12.92f * v
                            : 1.055f * powf(v, 1.0f / 2.4f) - 0.055f;
                        dst[4 * x + BGRAChannels[c]] = (uint8_t)lroundf(encoded * 255);
                    }
                } else {
                    uint8_t v = src[4 * x + BGRAChannels[c]];
                    bytePeak = MAX(bytePeak, v);
                    if (pfmRow) linear = srgb_to_linear(v / 255.0);
                }
                if (pfmRow) {
                    uint32_t bits;
                    memcpy(&bits, &linear, sizeof(bits));
                    bits = CFSwapInt32HostToLittle(bits);
                    memcpy(pfmRow + (3 * x + c) * sizeof(bits), &bits, sizeof(bits));
                }
            }
        }
    }
    *peak = hdr ? linearPeak : srgb_to_linear(bytePeak / 255.0);
    if (pfm) {
        NSError *error = nil;
        if (![pfm writeToFile:pfmPath options:NSDataWritingAtomic error:&error]) {
            fprintf(stderr, "macOS PFM capture: %s\n", error.localizedDescription.UTF8String);
            return NO;
        }
    }
    if (!pngPath) return YES;

    CGDataProviderRef provider = CGDataProviderCreateWithData(NULL, pngBytes, pngRow * height, NULL);
    CGColorSpaceRef color = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGImageRef image = provider && color ? CGImageCreate(width, height, 8, 32, pngRow, color,
                            kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst,
                            provider, NULL, false, kCGRenderingIntentDefault) : NULL;
    NSMutableData *png = [NSMutableData data];
    CGImageDestinationRef destination = image ? CGImageDestinationCreateWithData(
        (__bridge CFMutableDataRef)png, CFSTR("public.png"), 1, NULL) : NULL;
    BOOL success = NO;
    if (destination) {
        CGImageDestinationAddImage(destination, image, NULL);
        NSError *error = nil;
        success = CGImageDestinationFinalize(destination) &&
                  [png writeToFile:pngPath options:NSDataWritingAtomic error:&error];
        if (error) fprintf(stderr, "macOS PNG capture: %s\n", error.localizedDescription.UTF8String);
        CFRelease(destination);
    }
    if (image) CGImageRelease(image);
    if (color) CGColorSpaceRelease(color);
    if (provider) CGDataProviderRelease(provider);
    return success;
}

@end
