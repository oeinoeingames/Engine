#ifndef ENGINE_MAC_RENDERER_H
#define ENGINE_MAC_RENDERER_H

#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#include "engine_host.h"

enum { MacTimingWindow = 8192 };

typedef struct MacTiming {
    uint64_t samples[MacTimingWindow];
    uint64_t total;
} MacTiming;

void mac_timing_add(MacTiming *timing, uint64_t ns);
void mac_timing_percentiles(MacTiming *timing, uint64_t *p95, uint64_t *p99);

#define MacColorFormat MTLPixelFormatBGRA8Unorm_sRGB
#define MacHDRFormat MTLPixelFormatRGBA16Float

static inline EngineSample *mac_sample(const EngineOptions *options, uint64_t index) {
    return options->samples && index < options->sample_capacity ? &options->samples[index] : NULL;
}

@interface MacRenderer : NSObject
@property(nonatomic, readonly) id<MTLDevice> device;
@property(nonatomic, readonly) BOOL failed;
@property(nonatomic, readonly) uint64_t peakGPUBytes;
- (instancetype)initWithTiming:(MacTiming *)timing;
- (BOOL)readyWaiting:(BOOL)wait options:(const EngineOptions *)options;
- (BOOL)submitFrame:(const EngineFrame *)frame drawable:(id<CAMetalDrawable>)drawable
              width:(NSUInteger)width height:(NSUInteger)height keepCapture:(BOOL)keepCapture
         outputMode:(uint32_t)outputMode headroom:(float)headroom
            options:(const EngineOptions *)options index:(uint64_t)index;
- (void)finish:(const EngineOptions *)options;
- (BOOL)writePNG:(NSString *)pngPath pfm:(NSString *)pfmPath peak:(float *)peak;
@end

#endif
