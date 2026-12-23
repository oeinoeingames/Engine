#include "engine_host.h"
#include "graphics.h"

#include <malloc.h>
#include <math.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <switch.h>

enum {
    AUDIO_BUFFERS = 3,
    AUDIO_MAX_FRAMES = 1024,
    INPUT_CAPACITY = 128,
    AUDIO_TRACE_CAPACITY = 256,
    TIMING_CAPACITY = 2048,
};

typedef struct AudioTrace {
    uint64_t elapsed[AUDIO_TRACE_CAPACITY];
    atomic_uint read, write, dropped;
    atomic_bool enabled;
} AudioTrace;

typedef struct SwitchAudio {
    const EngineApp *app;
    Thread thread;
    AudioOutBuffer buffers[AUDIO_BUFFERS];
    float samples[AUDIO_MAX_FRAMES * 2];
    atomic_bool stop, failed;
    uint32_t frames;
    uint64_t mixed_frames, underruns;
    uint64_t max_pending_frames, queue_samples, pending_frames_sum;
    AudioTrace *trace;
    bool initialized, created, running;
} SwitchAudio;

typedef struct Controls {
    Thread thread;
    atomic_bool stop;
    atomic_uint read, write, dropped;
    EngineEvent events[INPUT_CAPACITY];
} Controls;

typedef struct Timing {
    uint64_t count;
    uint64_t samples[TIMING_CAPACITY];
} Timing;

typedef struct AppletState {
    bool resumed;
} AppletState;

_Static_assert(sizeof(EngineOptions) == 88 && sizeof(EngineStats) == 104 &&
               sizeof(EngineSample) == 192, "engine host ABI");
_Static_assert(ATOMIC_INT_LOCK_FREE == 2 && ATOMIC_BOOL_LOCK_FREE == 2,
               "audio trace atomics must be lock-free");

static const struct {
    u64 buttons;
    uint32_t action;
} bindings[] = {
    { HidNpadButton_Left, ENGINE_LANE_0 },
    { HidNpadButton_Up, ENGINE_LANE_1 },
    { HidNpadButton_X, ENGINE_LANE_2 },
    { HidNpadButton_A, ENGINE_LANE_3 },
    { HidNpadButton_Plus, ENGINE_CONFIRM },
    { HidNpadButton_Minus, ENGINE_PAUSE },
    { HidNpadButton_B, ENGINE_BACK },
    { HidNpadButton_ZR, ENGINE_TOGGLE_STAGE },
    { HidNpadButton_ZL, ENGINE_TOGGLE_WALL },
    { HidNpadButton_L | HidNpadButton_R, ENGINE_QUIT },
};

static uint64_t ticks_to_ns(uint64_t tick) {
    return (tick / 12) * 625 + (tick % 12) * 625 / 12;
}

static uint64_t now_ns(void) {
    return ticks_to_ns(armGetSystemTick());
}

static bool thread_cpu_ticks(uint64_t *ticks) {
    InfoType info = hosversionAtLeast(13, 0, 0)
                    ? InfoType_ThreadTickCount : InfoType_ThreadTickCountDeprecated;
    return R_SUCCEEDED(svcGetInfo(ticks, info, CUR_THREAD_HANDLE, TickCountInfo_Total));
}

static uint64_t frames_to_ns(uint64_t frames) {
    return (frames * UINT64_C(1000000000)) / ENGINE_SAMPLE_RATE;
}

static void trace_audio(AudioTrace *trace, uint64_t elapsed) {
    unsigned write = atomic_load_explicit(&trace->write, memory_order_relaxed);
    unsigned read = atomic_load_explicit(&trace->read, memory_order_acquire);
    if (write - read >= AUDIO_TRACE_CAPACITY) {
        atomic_fetch_add_explicit(&trace->dropped, 1, memory_order_relaxed);
        return;
    }
    trace->elapsed[write % AUDIO_TRACE_CAPACITY] = elapsed;
    atomic_store_explicit(&trace->write, write + 1, memory_order_release);
}

static void collect_audio(SwitchAudio *audio, EngineSample *sample) {
    AudioTrace *trace = audio->trace;
    if (!trace) return;
    unsigned read = atomic_load_explicit(&trace->read, memory_order_relaxed);
    unsigned write = atomic_load_explicit(&trace->write, memory_order_acquire);
    unsigned dropped = atomic_exchange_explicit(&trace->dropped, 0, memory_order_relaxed);
    // An overrun means the complete interval is unknown.
    if (!dropped) {
        sample->audio_calls = write - read;
        sample->audio_frames = sample->audio_calls * audio->frames;
        for (unsigned i = read; i != write; ++i) {
            uint64_t elapsed = trace->elapsed[i % AUDIO_TRACE_CAPACITY];
            sample->audio_ns += elapsed;
            if (elapsed > sample->audio_max_ns) sample->audio_max_ns = elapsed;
        }
    }
    atomic_store_explicit(&trace->read, write, memory_order_release);
}

static bool fill_audio(SwitchAudio *audio, AudioOutBuffer *buffer, uint64_t start_ns) {
    uint32_t samples = audio->frames * 2;
    memset(audio->samples, 0, samples * sizeof(float));
    AudioTrace *trace = audio->trace;
    bool tracing = trace && atomic_load_explicit(&trace->enabled, memory_order_relaxed);
    uint64_t mix_start = tracing ? now_ns() : 0;
    audio->app->mix(audio->app->audio, audio->samples, audio->frames, start_ns);
    if (tracing) trace_audio(trace, now_ns() - mix_start);
    int16_t *pcm = buffer->buffer;
    for (uint32_t i = 0; i < samples; ++i) {
        float value = audio->samples[i];
        if (isnan(value)) value = 0.0f;
        if (value >= 1.0f) pcm[i] = INT16_MAX;
        else if (value <= -1.0f) pcm[i] = INT16_MIN;
        else pcm[i] = (int16_t)lrintf(fminf(value * 32768.0f, 32767.0f));
    }
    armDCacheFlush(pcm, buffer->data_size);
    if (R_FAILED(audoutAppendAudioOutBuffer(buffer))) return false;
    audio->mixed_frames += audio->frames;
    return true;
}

static void audio_worker(void *context) {
    SwitchAudio *audio = context;
    uint64_t base_count = 0;
    bool sample_clock = R_SUCCEEDED(audoutGetAudioOutPlayedSampleCount(&base_count));
    uint64_t submitted = 0;
    uint64_t start = now_ns();
    for (unsigned i = 0; i < AUDIO_BUFFERS; ++i) {
        if (!fill_audio(audio, &audio->buffers[i], start + frames_to_ns(submitted))) goto error;
        submitted += audio->frames;
    }
    if (R_FAILED(audoutStartAudioOut())) goto error;

    unsigned queued = AUDIO_BUFFERS;
    const uint64_t block_ns = frames_to_ns(audio->frames);
    while (!atomic_load_explicit(&audio->stop, memory_order_acquire)) {
        AudioOutBuffer *released[AUDIO_BUFFERS] = {0};
        u32 count = 0;
        Result rc = audoutWaitPlayFinish(&released[0], &count, block_ns);
        if (rc == MAKERESULT(Module_Kernel, KernelError_TimedOut)) continue;
        if (R_FAILED(rc)) goto error;
        if (count == 0) continue;

        unsigned n = 1;
        while (n < AUDIO_BUFFERS) {
            count = 0;
            if (R_FAILED(audoutGetReleasedAudioOutBuffer(&released[n], &count))) goto error;
            if (count == 0) break;
            ++n;
        }
        queued -= n;
        if (queued == 0) ++audio->underruns;

        uint64_t played = 0;
        uint64_t pending = (uint64_t)queued * audio->frames;
        if (sample_clock && R_SUCCEEDED(audoutGetAudioOutPlayedSampleCount(&played)) &&
            played >= base_count && played - base_count <= submitted) {
            pending = submitted - (played - base_count);
        }
        // Queue depth is an estimate from audout, separate from any physical
        // button-to-output measurement on a loopback recording.
        if (pending > audio->max_pending_frames) audio->max_pending_frames = pending;
        audio->pending_frames_sum += pending;
        ++audio->queue_samples;
        uint64_t playback = now_ns() + frames_to_ns(pending);
        for (unsigned i = 0; i < n; ++i) {
            if (atomic_load_explicit(&audio->stop, memory_order_acquire)) return;
            if (!released[i] || !fill_audio(audio, released[i], playback)) goto error;
            ++queued;
            submitted += audio->frames;
            playback += block_ns;
        }
    }
    return;

error:
    atomic_store_explicit(&audio->failed, true, memory_order_release);
}

static void stop_audio(SwitchAudio *audio, EngineStats *stats) {
    if (audio->running) {
        atomic_store_explicit(&audio->stop, true, memory_order_release);
        threadWaitForExit(&audio->thread);
        audio->running = false;
    }
    if (audio->created) {
        threadClose(&audio->thread);
        audio->created = false;
    }
    if (audio->initialized) {
        audoutStopAudioOut();
        if (hosversionAtLeast(4, 0, 0)) audoutFlushAudioOutBuffers(NULL);
        audoutExit();
        audio->initialized = false;
    }
    for (unsigned i = 0; i < AUDIO_BUFFERS; ++i) {
        free(audio->buffers[i].buffer);
        memset(&audio->buffers[i], 0, sizeof(audio->buffers[i]));
    }
    stats->audio_frames += audio->mixed_frames;
    stats->underruns += audio->underruns;
    audio->mixed_frames = audio->underruns = 0;
}

static bool start_audio(SwitchAudio *audio) {
    atomic_store_explicit(&audio->stop, false, memory_order_relaxed);
    atomic_store_explicit(&audio->failed, false, memory_order_relaxed);
    if (!audio->app->mix) return true;
    if (R_FAILED(audoutInitialize())) return false;
    audio->initialized = true;
    if (audoutGetSampleRate() != ENGINE_SAMPLE_RATE || audoutGetChannelCount() != 2 ||
        audoutGetPcmFormat() != PcmFormat_Int16) return false;
    for (unsigned i = 0; i < AUDIO_BUFFERS; ++i) {
        AudioOutBuffer *buffer = &audio->buffers[i];
        buffer->buffer = memalign(0x1000, 0x1000);
        if (!buffer->buffer) return false;
        buffer->buffer_size = 0x1000;
        buffer->data_size = audio->frames * 2 * sizeof(int16_t);
    }
    if (R_FAILED(threadCreate(&audio->thread, audio_worker, audio, NULL, 32 * 1024, 0x28, -2)))
        return false;
    audio->created = true;
    if (R_FAILED(threadStart(&audio->thread))) return false;
    audio->running = true;
    return true;
}

static void input_worker(void *context) {
    Controls *controls = context;
    PadState pad;
    padInitializeDefault(&pad);
    padUpdate(&pad);
    u64 previous = padGetButtons(&pad);
    while (!atomic_load_explicit(&controls->stop, memory_order_acquire)) {
        padUpdate(&pad);
        u64 current = padGetButtons(&pad);
        if (current != previous) {
            uint64_t timestamp = now_ns();
            unsigned next = atomic_load_explicit(&controls->write, memory_order_relaxed);
            for (size_t i = 0; i < sizeof(bindings) / sizeof(bindings[0]); ++i) {
                u64 mask = bindings[i].buttons;
                bool pressed = (current & mask) == mask;
                if (pressed == ((previous & mask) == mask)) continue;
                unsigned read = atomic_load_explicit(&controls->read, memory_order_acquire);
                if (next - read == INPUT_CAPACITY) {
                    atomic_fetch_add_explicit(&controls->dropped, 1, memory_order_relaxed);
                    continue;
                }
                controls->events[next % INPUT_CAPACITY] =
                    (EngineEvent){ timestamp, bindings[i].action, pressed };
                atomic_store_explicit(&controls->write, ++next, memory_order_release);
            }
            previous = current;
        }
        svcSleepThread(1000000);
    }
}

static uint32_t read_inputs(Controls *controls, EngineEvent *out, uint32_t capacity) {
    unsigned read = atomic_load_explicit(&controls->read, memory_order_relaxed);
    unsigned write = atomic_load_explicit(&controls->write, memory_order_acquire);
    if (!out) {
        atomic_store_explicit(&controls->read, write, memory_order_release);
        return 0;
    }
    unsigned count = write - read;
    if (count > capacity) count = capacity;
    for (unsigned i = 0; i < count; ++i)
        out[i] = controls->events[(read + i) % INPUT_CAPACITY];
    atomic_store_explicit(&controls->read, read + count, memory_order_release);
    return count;
}

static void record_timing(Timing *timing, uint64_t sample) {
    if (sample) timing->samples[timing->count++ % TIMING_CAPACITY] = sample;
}

static int compare_u64(const void *a, const void *b) {
    uint64_t first = *(const uint64_t *)a;
    uint64_t second = *(const uint64_t *)b;
    return (first > second) - (first < second);
}

static void get_percentiles(Timing *timing, uint64_t *p95, uint64_t *p99) {
    uint64_t count = timing->count < TIMING_CAPACITY ? timing->count : TIMING_CAPACITY;
    if (!count) return;
    qsort(timing->samples, count, sizeof(uint64_t), compare_u64);
    *p95 = timing->samples[(count * 95 + 99) / 100 - 1];
    *p99 = timing->samples[(count * 99 + 99) / 100 - 1];
}

static void applet_event(AppletHookType event, void *user) {
    AppletState *state = user;
    if (event == AppletHookType_OnResume) state->resumed = true;
}

// newlib's allocator tracks live bytes inside the application heap. The system
// process counter can also include reserved pages and has a separate meaning.
extern uint64_t engine_heap_budget(void);
static uint64_t peak_heap_bytes;
static uint64_t frame_span_ns, frame_p95_ns, frame_p99_ns, mean_queue_ns, max_queue_ns;
void engine_switch_timing(uint64_t *span, uint64_t *p95, uint64_t *p99, uint64_t *mean, uint64_t *max) {
    *span = frame_span_ns;
    *p95 = frame_p95_ns;
    *p99 = frame_p99_ns;
    *mean = mean_queue_ns;
    *max = max_queue_ns;
}
uint64_t engine_peak_heap_bytes(void) { return peak_heap_bytes; }

void engine_memory_sample(uint64_t *physical, uint64_t *available, uint64_t *footprint) {
    *physical = engine_heap_budget();
    *footprint = mallinfo().uordblks;
    if (*footprint > peak_heap_bytes) peak_heap_bytes = *footprint;
    *available = *physical > *footprint ? *physical - *footprint : 0;
}
static uint32_t min_height;
uint32_t engine_min_render_height(void) { return min_height; }

static bool collect_graphics(SwitchGraphics *graphics, Timing *timing,
                             const EngineOptions *options, uint32_t profile_count,
                             uint64_t *wait_ns) {
    SwitchGpuSample gpu;
    if (!switch_graphics_collect(graphics, &gpu, wait_ns)) return false;
    if (!gpu.submitted) return true;
    if (timing) record_timing(timing, gpu.total_ns);
    if (gpu.frame_index < profile_count) {
        EngineSample *sample = &options->samples[gpu.frame_index];
        sample->gpu_ns = gpu.total_ns;
        sample->shadow_ns = gpu.shadow_ns;
        sample->world_ns = gpu.world_ns;
        sample->overlay_ns = gpu.overlay_ns;
    }
    return true;
}

int32_t engine_host_run(const EngineApp *app, const EngineOptions *options, EngineStats *out) {
    if (out) memset(out, 0, sizeof(*out));
    if (!app || app->abi != ENGINE_ABI || app->size < sizeof(*app) || !app->update ||
        (options && options->offscreen)) return -1;

    EngineStats stats = { .output_mode = ENGINE_OUTPUT_SDR,
                          .headroom = 1.0f, .potential_headroom = 1.0f };
    uint32_t capacity = options && options->samples ? options->sample_capacity : 0;
    peak_heap_bytes = 0;
    min_height = 0;
    frame_span_ns = frame_p95_ns = frame_p99_ns = mean_queue_ns = max_queue_ns = 0;
    uint64_t last_present_ns = 0, previous_start_ns = 0;
    Timing *timings = calloc(3, sizeof(*timings));
    SwitchAudio *audio = calloc(1, sizeof(*audio));
    if (audio) {
        atomic_init(&audio->stop, false);
        atomic_init(&audio->failed, false);
        if (capacity && app->mix) {
            audio->trace = calloc(1, sizeof(*audio->trace));
            if (audio->trace) {
                atomic_init(&audio->trace->read, 0);
                atomic_init(&audio->trace->write, 0);
                atomic_init(&audio->trace->dropped, 0);
                atomic_init(&audio->trace->enabled, true);
            }
        }
    }
    SwitchGraphics *graphics = switch_graphics_open(options);
    Controls controls = {0};
    bool input_created = false, input_running = false, hooked = false;
    AppletState applet = {0};
    AppletHookCookie hook;
    int32_t result = -2;
    if (!timings || !audio || !graphics || (capacity && app->mix && !audio->trace)) goto done;
    audio->app = app;
    uint32_t frames = options && options->audio_frames ? options->audio_frames : 128;
    if (frames < 64) frames = 64;
    if (frames > AUDIO_MAX_FRAMES) frames = AUDIO_MAX_FRAMES;
    audio->frames = frames;

    appletSetFocusHandlingMode(AppletFocusHandlingMode_NoSuspend);
    appletSetRestartMessageEnabled(true);
    appletHook(&hook, applet_event, &applet);
    hooked = true;
    padConfigureInput(1, HidNpadStyleSet_NpadStandard);
    if (R_FAILED(threadCreate(&controls.thread, input_worker, &controls, NULL, 16 * 1024,
                              0x2A, -2))) goto done;
    input_created = true;
    if (R_FAILED(threadStart(&controls.thread))) goto done;
    input_running = true;

    bool suspended = false;
    bool audio_started = false;
    uint32_t held = 0;
    result = 0;
    while (appletMainLoop()) {
        bool recording = stats.frames < capacity;
        uint64_t fence_wait = 0;
        if (!collect_graphics(graphics, &timings[1], options, stats.profile_count,
                              recording ? &fence_wait : NULL)) {
            result = -3;
            break;
        }
        if (atomic_load_explicit(&audio->failed, memory_order_acquire)) {
            result = -4;
            break;
        }

        bool focused = appletGetFocusState() == AppletFocusState_InFocus;
        bool resumed = applet.resumed;
        applet.resumed = false;

        EngineEvent events[ENGINE_MAX_INPUTS];
        uint32_t count = 0;
        uint64_t timestamp = now_ns();
        if (!focused || resumed) {
            if (audio_started) {
                stop_audio(audio, &stats);
                audio_started = false;
            }
            read_inputs(&controls, NULL, 0);
            if (!suspended) {
                for (size_t i = 0; i < sizeof(bindings) / sizeof(bindings[0]); ++i) {
                    if (held & (1u << bindings[i].action))
                        events[count++] = (EngineEvent){ timestamp, bindings[i].action, 0 };
                }
                held = 0;
                events[count++] = (EngineEvent){ timestamp, ENGINE_SUSPEND, 1 };
                suspended = true;
            }
        }
        if (focused && suspended) {
            read_inputs(&controls, NULL, 0);
            events[count++] = (EngineEvent){ timestamp, ENGINE_RESUME, 1 };
            suspended = false;
        }
        if (focused && count == 0) {
            count = read_inputs(&controls, events, ENGINE_MAX_INPUTS);
            for (uint32_t i = 0; i < count; ++i) {
                uint32_t bit = 1u << events[i].action;
                if (events[i].pressed) held |= bit;
                else held &= ~bit;
            }
        }
        if (!focused && count == 0) {
            svcSleepThread(8000000);
            continue;
        }

        EngineFrame frame = {0};
        uint64_t cpu_start, cpu_end;
        bool cpu_clock = thread_cpu_ticks(&cpu_start);
        uint64_t start = now_ns();
        int32_t update = app->update(app->game, start, events, count, focused, &frame);
        EngineSample frame_sample;
        if (recording && focused) {
            frame_sample = (EngineSample){0};
            frame_sample.start_ns = start;
            frame_sample.interval_ns = stats.frames ? start - previous_start_ns : 0;
            frame_sample.update_ns = now_ns() - start;
            frame_sample.wait_ns = fence_wait;
        }
        if (update <= 0) {
            result = update;
            break;
        }
        if (!focused) continue;
        if (!audio_started) {
            if (!start_audio(audio)) {
                result = -4;
                break;
            }
            audio_started = true;
        }
        if (!switch_graphics_present(graphics, &frame, stats.frames,
                                     recording ? &frame_sample : NULL)) {
            result = -3;
            break;
        }
        if (cpu_clock && thread_cpu_ticks(&cpu_end) && cpu_end >= cpu_start)
            record_timing(&timings[0], ticks_to_ns(cpu_end - cpu_start));
        uint64_t present_ns = now_ns();
        if (last_present_ns) {
            record_timing(&timings[2], present_ns-last_present_ns);
            frame_span_ns += present_ns-last_present_ns;
        }
        last_present_ns = present_ns;
        previous_start_ns = start;
        uint64_t heap = mallinfo().uordblks;
        if (heap > peak_heap_bytes) peak_heap_bytes = heap;
        uint64_t used = 0;
        if (R_SUCCEEDED(svcGetInfo(&used, InfoType_UsedMemorySize, CUR_PROCESS_HANDLE, 0))) {
            if (used > stats.peak_bytes) stats.peak_bytes = used;
        } else {
            used = 0;
        }
        if (recording) {
            uint64_t excluded = frame_sample.wait_ns - fence_wait + frame_sample.present_ns;
            uint64_t wall = present_ns - start;
            frame_sample.cpu_ns = wall > excluded ? wall - excluded : 0;
            frame_sample.process_bytes = used;
            frame_sample.heap_bytes = heap;
            collect_audio(audio, &frame_sample);
            options->samples[stats.frames] = frame_sample;
            if (++stats.profile_count == capacity && audio->trace)
                atomic_store_explicit(&audio->trace->enabled, false, memory_order_relaxed);
        }
        ++stats.frames;
        if (options && options->max_frames && stats.frames >= options->max_frames) break;
    }

done:
    if (hooked) appletUnhook(&hook);
    if (input_running) {
        atomic_store_explicit(&controls.stop, true, memory_order_release);
        threadWaitForExit(&controls.thread);
    }
    if (input_created) threadClose(&controls.thread);
    stats.input_drops = atomic_load_explicit(&controls.dropped, memory_order_relaxed);
    if (audio) {
        stop_audio(audio, &stats);
        if (audio->queue_samples) {
            mean_queue_ns = frames_to_ns(audio->pending_frames_sum / audio->queue_samples);
            max_queue_ns = frames_to_ns(audio->max_pending_frames);
        }
        if (result == 0 && atomic_load_explicit(&audio->failed, memory_order_acquire))
            result = -4;
    }
    if (graphics) {
        if (!collect_graphics(graphics, timings ? &timings[1] : NULL, options,
                              stats.profile_count, NULL) && result == 0) result = -3;
        stats.gpu_bytes = switch_graphics_peak_bytes(graphics);
        min_height = switch_graphics_min_height(graphics);
        switch_graphics_close(graphics);
    }
    if (timings) {
        get_percentiles(&timings[0], &stats.cpu_p95_ns, &stats.cpu_p99_ns);
        get_percentiles(&timings[1], &stats.gpu_p95_ns, &stats.gpu_p99_ns);
        get_percentiles(&timings[2], &frame_p95_ns, &frame_p99_ns);
    }
    free(timings);
    if (audio) free(audio->trace);
    free(audio);
    if (out) *out = stats;
    return result;
}
