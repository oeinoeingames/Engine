/* FFmpeg decoder, used by the Switch host. H.264 goes to the video engine
   (nvtegra) when it opens, and falls back to the CPU otherwise. */
#include "source.h"
#include "engine_host.h"

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/hwcontext.h>
#include <libswscale/swscale.h>
#include <stdio.h>
#include <stdlib.h>

struct VideoSource {
    AVFormatContext *format;
    AVCodecContext *codec;
    struct SwsContext *scaler;
    AVFrame *frame, *copy;
    AVBufferRef *device;
    int hardware, failed;
    uint64_t last_ns, resume_ns;
    AVPacket *packet;
    int stream;
    int64_t origin;
    uint32_t width, height;
};

void video_source_close(VideoSource *source) {
    if (!source) return;
    sws_freeContext(source->scaler);
    av_frame_free(&source->frame);
    av_frame_free(&source->copy);
    av_packet_free(&source->packet);
    avcodec_free_context(&source->codec);
    av_buffer_unref(&source->device);
    avformat_close_input(&source->format);
    free(source);
}

static enum AVPixelFormat choose_format(AVCodecContext *codec, const enum AVPixelFormat *formats) {
    VideoSource *source = codec->opaque;
    for (const enum AVPixelFormat *format = formats; *format != AV_PIX_FMT_NONE; ++format) {
        if (*format == AV_PIX_FMT_NVTEGRA) return *format;
    }
    /* This stream is beyond the hardware, so decode it on the CPU. */
    source->hardware = 0;
    return avcodec_default_get_format(codec, formats);
}

static int open_codec(VideoSource *source, const AVCodec *decoder,
                      const AVCodecParameters *parameters, int hardware) {
    avcodec_free_context(&source->codec);
    source->codec = avcodec_alloc_context3(decoder);
    if (!source->codec ||
        avcodec_parameters_to_context(source->codec, parameters) < 0) return -1;
    source->hardware = hardware;
    if (hardware) {
        if (av_hwdevice_ctx_create(&source->device, AV_HWDEVICE_TYPE_NVTEGRA,
                                   NULL, NULL, 0) < 0) return -1;
        source->codec->hw_device_ctx = av_buffer_ref(source->device);
        if (!source->codec->hw_device_ctx) return -1;
        source->codec->opaque = source;
        source->codec->get_format = choose_format;
        source->codec->thread_count = 1;
    } else {
        source->codec->thread_count = 3;
        source->codec->thread_type = FF_THREAD_FRAME | FF_THREAD_SLICE;
    }
    return avcodec_open2(source->codec, decoder, NULL) < 0 ? -1 : 0;
}

uint32_t video_source_decoder(const VideoSource *source) {
    return source->hardware ? ENGINE_VIDEO_HARDWARE : ENGINE_VIDEO_CPU;
}

/* Send one packet and remember a hardware decode failure. */
static void send(VideoSource *source, const AVPacket *packet) {
    int result = avcodec_send_packet(source->codec, packet);
    if (source->hardware && result < 0 && result != AVERROR(EAGAIN) && result != AVERROR_EOF)
        source->failed = 1;
}

/* Carry on from the last good frame on the CPU. Seen with B frames under
   emulation, where the video engine rejects some pictures. */
static int fall_back(VideoSource *source) {
    const AVCodecParameters *parameters = source->format->streams[source->stream]->codecpar;
    const AVCodec *decoder = avcodec_find_decoder(parameters->codec_id);
    source->failed = 0;
    if (!decoder || open_codec(source, decoder, parameters, 0) != 0) return -1;
    source->resume_ns = source->last_ns;
    return video_source_seek(source, source->last_ns);
}

VideoSource *video_source_open(const char *path, uint32_t width, uint32_t height,
                               uint64_t *duration_ns) {
    VideoSource *source = calloc(1, sizeof(*source));
    if (!source) return NULL;
    source->width = width;
    source->height = height;
    /* Without the prefix FFmpeg reads "romfs:" as a protocol name. */
    char url[1024];
    int length = snprintf(url, sizeof(url), "file:%s", path);
    if (length < 0 || (size_t)length >= sizeof(url) ||
        avformat_open_input(&source->format, url, NULL, NULL) < 0 ||
        avformat_find_stream_info(source->format, NULL) < 0) goto fail;
    const AVCodec *decoder = NULL;
    source->stream = av_find_best_stream(source->format, AVMEDIA_TYPE_VIDEO, -1, -1, &decoder, 0);
    if (source->stream < 0) goto fail;
    AVStream *stream = source->format->streams[source->stream];
#ifdef ENGINE_VIDEO_SOFTWARE
    const int hardware = 0;
#else
    const int hardware = stream->codecpar->codec_id == AV_CODEC_ID_H264;
#endif
    if (open_codec(source, decoder, stream->codecpar, hardware) != 0 &&
        (!hardware || open_codec(source, decoder, stream->codecpar, 0) != 0)) goto fail;
    source->frame = av_frame_alloc();
    source->copy = av_frame_alloc();
    source->packet = av_packet_alloc();
    if (!source->frame || !source->copy || !source->packet) goto fail;
    source->origin = stream->start_time == AV_NOPTS_VALUE ? 0 : stream->start_time;
    *duration_ns = source->format->duration > 0
        ? (uint64_t)source->format->duration * (1000000000ull / AV_TIME_BASE) : 0;
    return source;
fail:
    video_source_close(source);
    return NULL;
}

static uint64_t frame_time(const VideoSource *source) {
    int64_t ticks = source->frame->best_effort_timestamp - source->origin;
    AVRational base = source->format->streams[source->stream]->time_base;
    return ticks > 0 ? (uint64_t)av_rescale_q(ticks, base, (AVRational){ 1, 1000000000 }) : 0;
}

int video_source_next(VideoSource *source, uint8_t *rgba, uint64_t *time_ns) {
    for (;;) {
        if (source->failed && fall_back(source) != 0) return -1;
        int result = avcodec_receive_frame(source->codec, source->frame);
        if (result >= 0) {
            /* After a fallback, pass over what was already shown. */
            if (source->resume_ns && frame_time(source) <= source->resume_ns) continue;
            break;
        }
        if (result == AVERROR_EOF) return 0;
        if (result != AVERROR(EAGAIN)) return -1;
        if (av_read_frame(source->format, source->packet) < 0) {
            send(source, NULL);
            continue;
        }
        if (source->packet->stream_index == source->stream)
            send(source, source->packet);
        av_packet_unref(source->packet);
    }
    AVFrame *frame = source->frame;
    const int width = frame->width, height = frame->height;
    if (frame->format == AV_PIX_FMT_NVTEGRA) {
        /* Bring the surface back to memory the scaler can read. */
        av_frame_unref(source->copy);
        if (av_hwframe_transfer_data(source->copy, frame, 0) < 0) return -1;
        frame = source->copy;
    }
    source->scaler = sws_getCachedContext(source->scaler, width, height,
        frame->format, (int)source->width, (int)source->height, AV_PIX_FMT_RGBA,
        SWS_FAST_BILINEAR, NULL, NULL, NULL);
    if (!source->scaler) return -1;
    uint8_t *plane[4] = { rgba };
    int stride[4] = { (int)source->width * 4 };
    sws_scale(source->scaler, (const uint8_t *const *)frame->data, frame->linesize,
              0, height, plane, stride);
    *time_ns = source->last_ns = frame_time(source);
    source->resume_ns = 0;
    return 1;
}

int video_source_seek(VideoSource *source, uint64_t time_ns) {
    AVRational base = source->format->streams[source->stream]->time_base;
    int64_t target = source->origin +
        av_rescale_q((int64_t)time_ns, (AVRational){ 1, 1000000000 }, base);
    if (av_seek_frame(source->format, source->stream, target, AVSEEK_FLAG_BACKWARD) < 0) return -1;
    avcodec_flush_buffers(source->codec);
    return 0;
}
