/* Silent video playback on a caller-owned clock. A worker decodes ahead into a
   small queue, so engine_video_frame never waits for the decoder. */
#include "engine_host.h"

#ifndef ENGINE_VIDEO
EngineVideo *engine_video_open(const char *path, uint32_t width, uint32_t height) {
    (void)path; (void)width; (void)height;
    return 0;
}
uint64_t engine_video_duration_ns(const EngineVideo *video) { (void)video; return 0; }
int32_t engine_video_frame(EngineVideo *video, uint64_t time_ns, uint8_t *rgba) {
    (void)video; (void)time_ns; (void)rgba;
    return -1;
}
void engine_video_close(EngineVideo *video) { (void)video; }
void engine_video_stats(EngineVideo *video, EngineVideoStats *stats) {
    (void)video;
    *stats = (EngineVideoStats){0};
}
#else
#include "source.h"

#ifdef _WIN32
#include "thread_win.h"
#else
#include <pthread.h>
#endif
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { SLOTS = 4, STACK_BYTES = 1024 * 1024 };
/* A forward step larger than this seeks instead of decoding through. */
static const uint64_t JUMP_NS = 1000000000ull;

struct EngineVideo {
    VideoSource *source;
    pthread_t thread;
    pthread_mutex_t lock;
    pthread_cond_t wake;
    uint8_t *slot[SLOTS];
    uint64_t time[SLOTS], duration_ns, asked_ns, shown_ns, seek_ns;
    size_t bytes;
    uint32_t head, count;
    bool shown, seek, ended, quit, asked;
    EngineVideoStats stats;
};

static uint64_t clock_us(void) {
#ifdef _WIN32
    LARGE_INTEGER count, hz;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&hz);
    return (uint64_t)(count.QuadPart / hz.QuadPart) * 1000000u +
           (uint64_t)(count.QuadPart % hz.QuadPart) * 1000000u / (uint64_t)hz.QuadPart;
#else
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000000u + (uint64_t)now.tv_nsec / 1000u;
#endif
}

static void *decode(void *arg) {
    EngineVideo *video = arg;
    pthread_mutex_lock(&video->lock);
    while (!video->quit) {
        if (video->seek) {
            uint64_t target = video->seek_ns;
            video->seek = false;
            pthread_mutex_unlock(&video->lock);
            int failed = video_source_seek(video->source, target);
            pthread_mutex_lock(&video->lock);
            video->ended = failed != 0;
            continue;
        }
        /* Wait for the first request. A game opens its video before the host has
           set up graphics, and hardware decoding started that early failed
           under emulation. */
        if (!video->asked || video->ended || video->count == SLOTS) {
            pthread_cond_wait(&video->wake, &video->lock);
            continue;
        }
        /* The slot past the queue is invisible to the consumer until counted. */
        uint32_t tail = (video->head + video->count) % SLOTS;
        uint64_t time = 0;
        pthread_mutex_unlock(&video->lock);
        uint64_t before = clock_us();
        int result = video_source_next(video->source, video->slot[tail], &time);
        uint32_t spent = (uint32_t)(clock_us() - before);
        uint32_t decoder = video_source_decoder(video->source);
        pthread_mutex_lock(&video->lock);
        video->stats.decoder = decoder;
        if (result == 1) {
            uint32_t smooth = video->stats.decode_us;
            video->stats.decode_us = video->stats.decoded++ ? (smooth * 15 + spent) / 16 : spent;
        }
        if (video->seek) continue;
        if (result != 1) {
            video->ended = true;
        } else {
            video->time[tail] = time;
            ++video->count;
        }
    }
    pthread_mutex_unlock(&video->lock);
    return NULL;
}

static void release(EngineVideo *video) {
    if (video->source) video_source_close(video->source);
    for (int i = 0; i < SLOTS; ++i) free(video->slot[i]);
    free(video);
}

EngineVideo *engine_video_open(const char *path, uint32_t width, uint32_t height) {
    if (!path || !width || !height || width > 4096 || height > 4096) return NULL;
    EngineVideo *video = calloc(1, sizeof(*video));
    if (!video) return NULL;
    video->bytes = (size_t)width * height * 4;
    for (int i = 0; i < SLOTS; ++i) {
        video->slot[i] = malloc(video->bytes);
        if (!video->slot[i]) { release(video); return NULL; }
    }
    video->source = video_source_open(path, width, height, &video->duration_ns);
    if (!video->source) { release(video); return NULL; }
    video->stats.decoder = video_source_decoder(video->source);
    pthread_mutex_init(&video->lock, NULL);
    pthread_cond_init(&video->wake, NULL);
    pthread_attr_t attributes;
    pthread_attr_init(&attributes);
    pthread_attr_setstacksize(&attributes, STACK_BYTES);
    int failed = pthread_create(&video->thread, &attributes, decode, video);
    pthread_attr_destroy(&attributes);
    if (failed) {
        pthread_cond_destroy(&video->wake);
        pthread_mutex_destroy(&video->lock);
        release(video);
        return NULL;
    }
    return video;
}

uint64_t engine_video_duration_ns(const EngineVideo *video) {
    return video ? video->duration_ns : 0;
}

int32_t engine_video_frame(EngineVideo *video, uint64_t time_ns, uint8_t *rgba) {
    if (!video || !rgba) return -1;
    int32_t result = 0;
    pthread_mutex_lock(&video->lock);
    bool back = video->shown && time_ns < video->shown_ns;
    if (back || time_ns > video->asked_ns + JUMP_NS) {
        video->seek = true;
        video->seek_ns = time_ns;
        video->count = 0;
        video->shown = false;
        video->ended = false;
        result = -1;
    } else if (!video->seek) {
        /* Skip frames that a later due frame replaces. */
        while (video->count > 1 && video->time[(video->head + 1) % SLOTS] <= time_ns) {
            video->head = (video->head + 1) % SLOTS;
            --video->count;
            ++video->stats.skipped;
        }
        if (video->count && video->time[video->head] <= time_ns) {
            memcpy(rgba, video->slot[video->head], video->bytes);
            video->shown_ns = video->time[video->head];
            video->shown = true;
            video->head = (video->head + 1) % SLOTS;
            --video->count;
            result = 1;
        }
    }
    video->asked_ns = time_ns;
    video->asked = true;
    pthread_cond_signal(&video->wake);
    pthread_mutex_unlock(&video->lock);
    return result;
}

void engine_video_stats(EngineVideo *video, EngineVideoStats *stats) {
    if (!video) {
        *stats = (EngineVideoStats){0};
        return;
    }
    pthread_mutex_lock(&video->lock);
    *stats = video->stats;
    pthread_mutex_unlock(&video->lock);
}

void engine_video_close(EngineVideo *video) {
    if (!video) return;
    pthread_mutex_lock(&video->lock);
    video->quit = true;
    pthread_cond_signal(&video->wake);
    pthread_mutex_unlock(&video->lock);
    pthread_join(video->thread, NULL);
    pthread_cond_destroy(&video->wake);
    pthread_mutex_destroy(&video->lock);
    release(video);
}
#endif
