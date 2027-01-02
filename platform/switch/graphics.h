#ifndef SWITCH_GRAPHICS_H
#define SWITCH_GRAPHICS_H

#include <stdbool.h>
#include "engine_host.h"

typedef struct SwitchGraphics SwitchGraphics;

typedef struct SwitchGpuSample {
    uint64_t frame_index, total_ns, shadow_ns, world_ns, overlay_ns;
    bool submitted;
} SwitchGpuSample;

SwitchGraphics *switch_graphics_open(const EngineOptions *options);
bool switch_graphics_collect(SwitchGraphics *graphics, SwitchGpuSample *sample, uint64_t *wait_ns);
bool switch_graphics_present(SwitchGraphics *graphics, const EngineFrame *frame,
                             uint64_t frame_index, EngineSample *sample);
/* Change the output size (at most 1920x1080). Does nothing if it already has it. */
bool switch_graphics_resize(SwitchGraphics *graphics, uint32_t width, uint32_t height);
uint32_t switch_graphics_min_height(const SwitchGraphics *graphics);
uint64_t switch_graphics_peak_bytes(const SwitchGraphics *graphics);
void switch_graphics_close(SwitchGraphics *graphics);

#endif
