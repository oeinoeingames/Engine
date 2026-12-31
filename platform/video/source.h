/* Decoder behind platform/video/video.c. Used from one thread at a time. */
#ifndef ENGINE_VIDEO_SOURCE_H
#define ENGINE_VIDEO_SOURCE_H
#include <stdint.h>

typedef struct VideoSource VideoSource;

/* Frames are scaled to width x height, tightly packed RGBA8 with alpha 255. */
VideoSource *video_source_open(const char *path, uint32_t width, uint32_t height,
                               uint64_t *duration_ns);
/* 1 wrote a frame and its time, 0 end of stream, -1 error. */
int video_source_next(VideoSource *source, uint8_t *rgba, uint64_t *time_ns);
/* Resume decoding at or before time_ns. Returns 0 on success. */
int video_source_seek(VideoSource *source, uint64_t time_ns);
/* EngineVideoDecoder now in use. It can change during playback. */
uint32_t video_source_decoder(const VideoSource *source);
void video_source_close(VideoSource *source);
#endif
