#ifndef ENGINE_RESOLUTION_H
#define ENGINE_RESOLUTION_H
#include <stdbool.h>
#include <stdint.h>

// Use GPU timestamps only. CPU stalls, suspend and UI-only frames must not
// degrade the world. Aim for 60 fps: reserve headroom below the 16.7 ms budget.
typedef struct ResolutionScale {
    unsigned level, lowest, overload, spare, cooldown;
} ResolutionScale;

static inline uint32_t resolution_height(unsigned level) {
    const uint32_t heights[] = {720, 540, 450, 360};
    return heights[level < 4 ? level : 3];
}
static inline void resolution_sample(ResolutionScale *state, bool world, uint64_t gpu_ns) {
    if (!world || !gpu_ns) return;
    if (state->cooldown) {
        --state->cooldown;
        return;
    }
    if (gpu_ns > 16000000 && state->level < 3) {
        state->spare = 0;
        if (++state->overload < 6) return;
        ++state->level;
        if (state->level > state->lowest) state->lowest = state->level;
    } else if (gpu_ns < 9000000 && state->level > 0) {
        state->overload = 0;
        if (++state->spare < 120) return;
        --state->level;
    } else {
        state->overload = state->spare = 0;
        return;
    }
    state->cooldown = 30;
    state->overload = state->spare = 0;
}
#endif
