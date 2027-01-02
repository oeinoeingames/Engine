#ifndef ENGINE_WINDOWS_RENDERER_H
#define ENGINE_WINDOWS_RENDERER_H

#include "engine_host.h"

/* The caller keeps the HWND alive until renderer_drop. A null HWND renders
   into memory: in software for deterministic captures, or on the adapter when
   options->offscreen is 2 or RELAY_GRAPHICS_BACKEND names a backend. */
void *engine_windows_renderer_new(void *hwnd, const EngineOptions *options);
/* Returns 0 on success, -1 on error. Frame data is borrowed during this call. */
int32_t engine_windows_renderer_draw_frame(void *renderer, const EngineFrame *frame,
                                     uint32_t client_width, uint32_t client_height,
                                     uint64_t frame_index);
/* A nonzero render extent selects the internal color/depth target and an
   aspect-preserving viewport in the client. (0, 0) uses the legacy extent. */
int32_t engine_windows_renderer_draw_at_resolution(void *renderer, const EngineFrame *frame,
                                     uint32_t client_width, uint32_t client_height,
                                     uint32_t render_width, uint32_t render_height,
                                     uint64_t frame_index);
/* Poll completed GPU queries and fill original profile rows. When final_stats
   is set, also report percentiles of the measured frames in the timing window. */
void engine_windows_renderer_timing(void *renderer, EngineSample *samples,
                                    uint32_t sample_count, EngineStats *final_stats);
int32_t engine_windows_renderer_capture(void *renderer, const char *path);
void engine_windows_renderer_drop(void *renderer);

#endif
