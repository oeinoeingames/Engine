#ifndef WINDOWS_AUDIO_H
#define WINDOWS_AUDIO_H

#include "engine_host.h"

typedef struct WindowsAudio WindowsAudio;

/* Only interactive play may use the silent clock when no endpoint is present. */
WindowsAudio *windows_audio_start(const EngineApp *app, uint32_t requested_frames,
                                  int require_device);
/* A device or audio service failure after startup. Safe with a NULL handle. */
int windows_audio_failed(const WindowsAudio *audio);
/* Joins the worker, accumulates stats, and returns whether the worker failed.
   Safe with a NULL handle and with NULL stats. */
int windows_audio_stop(WindowsAudio *audio, EngineStats *stats);

/* Absolute QueryPerformanceCounter time, in nanoseconds. */
uint64_t windows_now_ns(void);

static inline uint64_t windows_audio_correlate(uint64_t observed_ns, uint64_t qpc_100ns,
                                               uint64_t queued_ns, uint64_t fallback_ns) {
    const uint64_t observed_100ns = observed_ns / 100;
    // A timestamp more than a second old or beyond the host's QPC reading is
    // unsuitable for mapping input. The upper bound also keeps scaling safe.
    if (qpc_100ns > observed_100ns || observed_100ns - qpc_100ns > UINT64_C(10000000))
        return fallback_ns;
    const uint64_t clock_ns = qpc_100ns * 100;
    if (queued_ns > UINT64_MAX - clock_ns) return fallback_ns;
    return clock_ns + queued_ns;
}

#endif
