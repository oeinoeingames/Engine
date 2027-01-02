/* Decodes a file through the public video API on Windows. Needs no window,
   display or audio device, so it also runs over SSH.

     test_video.exe FILE WIDTH HEIGHT [DUMP_SECONDS OUT.rgba]

   RELAY_VIDEO_DECODER=cpu checks the fallback path. */
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include "engine_host.h"
#include "../video/source.h"

#define CHECK(condition) do { if (!(condition)) { \
    fprintf(stderr, "FAIL line %d: %s\n", __LINE__, #condition); return 1; } } while (0)

static double now_ms(void) {
    LARGE_INTEGER count, hz;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&hz);
    return (double)count.QuadPart * 1000.0 / (double)hz.QuadPart;
}

/* CPU time of every thread, to tell offloaded decoding from fast decoding. */
static double cpu_ms(void) {
    FILETIME created, exited, kernel, user;
    GetProcessTimes(GetCurrentProcess(), &created, &exited, &kernel, &user);
    return ((double)kernel.dwLowDateTime + kernel.dwHighDateTime * 4294967296.0 +
            user.dwLowDateTime + user.dwHighDateTime * 4294967296.0) / 10000.0;
}

/* The decoder runs on its own thread, so ask until it has caught up. */
static int await(EngineVideo *video, uint64_t time, uint8_t *rgba) {
    for (double start = now_ms(); now_ms() - start < 5000;) {
        if (engine_video_frame(video, time, rgba) == 1) return 1;
        Sleep(1);
    }
    return 0;
}

int main(int argc, char **argv) {
    CHECK(argc == 4 || argc == 6);
    uint32_t width = (uint32_t)atoi(argv[2]), height = (uint32_t)atoi(argv[3]);
    uint8_t *rgba = malloc((size_t)width * height * 4);
    CHECK(rgba);

    uint64_t duration = 0;
    VideoSource *source = video_source_open(argv[1], width, height, &duration);
    CHECK(source && duration);
    uint64_t time = 0, last = 0, dump = argc == 6 ? (uint64_t)(atof(argv[4]) * 1e9) : 0;
    uint32_t frames = 0, dumped = 0;
    double start = now_ms(), busy = cpu_ms();
    int result;
    while ((result = video_source_next(source, rgba, &time)) == 1) {
        CHECK(!frames || time > last);
        CHECK(rgba[3] == 255);
        last = time;
        ++frames;
        if (argc == 6 && !dumped && time + 1000000 >= dump) {
            FILE *file = fopen(argv[5], "wb");
            CHECK(file);
            fwrite(rgba, 4, (size_t)width * height, file);
            fclose(file);
            dumped = 1;
        }
    }
    double elapsed = now_ms() - start;
    busy = cpu_ms() - busy;
    uint32_t decoder = video_source_decoder(source);
    CHECK(result == 0 && frames);
    CHECK(video_source_seek(source, 0) == 0 && video_source_next(source, rgba, &time) == 1);
    CHECK(time < 100000000);
    video_source_close(source);

    EngineVideo *video = engine_video_open(argv[1], width, height);
    CHECK(video && engine_video_duration_ns(video) == duration);
    CHECK(await(video, 0, rgba));
    CHECK(await(video, duration / 2, rgba)); /* forward jump */
    CHECK(await(video, 0, rgba));            /* back, as a loop does */
    engine_video_close(video);
    CHECK(!engine_video_open("no-such-file.mp4", width, height));

    const char *names[] = {"CPU", "HW", "OS"};
    printf("PASS decoder=%s frames=%u duration_s=%.3f last_s=%.3f ms_per_frame=%.3f cpu_ms_per_frame=%.3f\n",
           names[decoder], frames, duration / 1e9, last / 1e9, elapsed / frames, busy / frames);
    free(rgba);
    return 0;
}
