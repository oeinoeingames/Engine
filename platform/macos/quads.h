/* GPU drawing of EngineFrame.quads on Metal. Images are copied to textures
   once per key and revision and sampled with bilinear filtering and mipmaps,
   so scaled sprites stay smooth. The SDR overlay replacement for the CPU
   rasterizer; see platform/switch/quads.c for the deko3d counterpart. */
#ifndef ENGINE_MAC_QUADS_H
#define ENGINE_MAC_QUADS_H
#import <Metal/Metal.h>
#include "engine_host.h"

/* Submitted frames in flight. Each keeps its own instance buffer so the GPU
   reads a stable copy. Matches FrameSlots in renderer.m. */
#define MAC_QUAD_SLOTS 3

@interface MacQuads : NSObject
- (instancetype)initWithDevice:(id<MTLDevice>)device
                       library:(id<MTLLibrary>)library
                         queue:(id<MTLCommandQueue>)queue;
/* Build the instances and batches for this frame into ring slot `slot`, and
   upload any images whose key or revision changed. Accumulates bytes copied to
   the GPU in *uploaded when it is not NULL, and writes the draw-call count to
   *draws. Returns NO when the frame is malformed or a resource cannot be made. */
- (BOOL)prepareFrame:(const EngineFrame *)frame
               index:(uint64_t)index
                slot:(NSUInteger)slot
            uploaded:(uint64_t *)uploaded
               draws:(uint32_t *)draws;
/* Draw the prepared batches into an open encoder whose render target is a
   non-sRGB view of the colour attachment, so blending happens on the stored
   sRGB bytes exactly as the CPU rasterizer does. `width`/`height` are the
   frame's canvas pixels. The caller sets the target, viewport and load action. */
- (void)encode:(id<MTLRenderCommandEncoder>)encoder
          slot:(NSUInteger)slot
         width:(uint32_t)width
        height:(uint32_t)height;
@property(nonatomic, readonly) uint64_t residentBytes;
@end

#endif
