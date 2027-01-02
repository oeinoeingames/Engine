/* Ogg Opus and Vorbis held in memory to 48 kHz stereo float, a piece at a
   time. Uses the FFmpeg that video playback links. */
#include "engine_host.h"

#ifndef ENGINE_VIDEO
EngineOgg *engine_ogg_open(const uint8_t *data, size_t length) {
    (void)data; (void)length;
    return 0;
}
int64_t engine_ogg_read(EngineOgg *ogg, float *out, size_t frames) {
    (void)ogg; (void)out; (void)frames;
    return -1;
}
void engine_ogg_close(EngineOgg *ogg) { (void)ogg; }
#else
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libswresample/swresample.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { RATE = 48000, IO_BYTES = 4096 };

struct EngineOgg {
    const uint8_t *data;
    size_t length, position;
    AVIOContext *io;
    AVFormatContext *format;
    AVCodecContext *codec;
    SwrContext *resampler;
    AVPacket *packet;
    AVFrame *frame;
    float *pending; /* converted frames not yet handed out */
    size_t held, taken, capacity;
    int stream;
    int draining, ended, failed;
};

static int read_memory(void *opaque, uint8_t *out, int size) {
    EngineOgg *ogg = opaque;
    size_t left = ogg->length - ogg->position;
    if (!left) return AVERROR_EOF;
    if ((size_t)size > left) size = (int)left;
    memcpy(out, ogg->data + ogg->position, (size_t)size);
    ogg->position += (size_t)size;
    return size;
}

void engine_ogg_close(EngineOgg *ogg) {
    if (!ogg) return;
    swr_free(&ogg->resampler);
    av_frame_free(&ogg->frame);
    av_packet_free(&ogg->packet);
    avcodec_free_context(&ogg->codec);
    avformat_close_input(&ogg->format);
    if (ogg->io) av_freep(&ogg->io->buffer);
    avio_context_free(&ogg->io);
    free(ogg->pending);
    free(ogg);
}

EngineOgg *engine_ogg_open(const uint8_t *data, size_t length) {
    if (!data || !length) return NULL;
    EngineOgg *ogg = calloc(1, sizeof(*ogg));
    if (!ogg) return NULL;
    ogg->data = data;
    ogg->length = length;
    uint8_t *buffer = av_malloc(IO_BYTES);
    if (!buffer) goto error;
    /* No seek callback: the demuxer then reads straight through instead of
       visiting the end of the file first. */
    ogg->io = avio_alloc_context(buffer, IO_BYTES, 0, ogg, read_memory, NULL, NULL);
    if (!ogg->io) {
        av_free(buffer);
        goto error;
    }
    ogg->format = avformat_alloc_context();
    if (!ogg->format) goto error;
    ogg->format->pb = ogg->io;
    /* The headers name the codec, rate and channels, so there is no probing and
       no avformat_find_stream_info, which would decode ahead. */
    if (avformat_open_input(&ogg->format, NULL, av_find_input_format("ogg"), NULL) < 0) goto error;
    const AVCodec *decoder = NULL;
    for (unsigned i = 0; i < ogg->format->nb_streams && !decoder; ++i) {
        const AVCodecParameters *parameters = ogg->format->streams[i]->codecpar;
        if (parameters->codec_id == AV_CODEC_ID_OPUS || parameters->codec_id == AV_CODEC_ID_VORBIS) {
            decoder = avcodec_find_decoder(parameters->codec_id);
            ogg->stream = (int)i;
        }
    }
    if (!decoder) goto error;
    const AVStream *stream = ogg->format->streams[ogg->stream];
    ogg->codec = avcodec_alloc_context3(decoder);
    if (!ogg->codec || avcodec_parameters_to_context(ogg->codec, stream->codecpar) < 0) goto error;
    ogg->codec->pkt_timebase = stream->time_base; /* for trimming the ends */
    ogg->codec->request_sample_fmt = AV_SAMPLE_FMT_FLT;
    if (avcodec_open2(ogg->codec, decoder, NULL) < 0) goto error;
    ogg->packet = av_packet_alloc();
    ogg->frame = av_frame_alloc();
    if (!ogg->packet || !ogg->frame) goto error;
    return ogg;
error:
    engine_ogg_close(ogg);
    return NULL;
}

/* Append the conversion of one decoded frame, or with NULL the resampler's tail. */
static int convert(EngineOgg *ogg, const AVFrame *frame) {
    if (!ogg->resampler) {
        if (!frame) return 0;
        const AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
        if (swr_alloc_set_opts2(&ogg->resampler, &stereo, AV_SAMPLE_FMT_FLT, RATE,
                                &frame->ch_layout, frame->format, frame->sample_rate,
                                0, NULL) < 0 || swr_init(ogg->resampler) < 0) return -1;
    }
    int room = swr_get_out_samples(ogg->resampler, frame ? frame->nb_samples : 0);
    if (room <= 0) return room;
    if ((size_t)room > ogg->capacity) {
        float *grown = realloc(ogg->pending, (size_t)room * 2 * sizeof(float));
        if (!grown) return -1;
        ogg->pending = grown;
        ogg->capacity = (size_t)room;
    }
    uint8_t *out = (uint8_t *)ogg->pending;
    int made = swr_convert(ogg->resampler, &out, room,
                           frame ? (const uint8_t **)frame->extended_data : NULL,
                           frame ? frame->nb_samples : 0);
    if (made < 0) return -1;
    ogg->held = (size_t)made;
    ogg->taken = 0;
    return 0;
}

/* Decode until some frames are pending or the stream has ended. */
static int decode(EngineOgg *ogg) {
    for (;;) {
        int result = avcodec_receive_frame(ogg->codec, ogg->frame);
        if (result >= 0) {
            result = convert(ogg, ogg->frame);
            av_frame_unref(ogg->frame);
            if (result < 0) return -1;
            if (ogg->held) return 0;
            continue;
        }
        if (result == AVERROR_EOF) {
            ogg->ended = 1;
            return convert(ogg, NULL);
        }
        if (result != AVERROR(EAGAIN) || ogg->draining) return -1;
        result = av_read_frame(ogg->format, ogg->packet);
        if (result == AVERROR_EOF) {
            ogg->draining = 1;
            if (avcodec_send_packet(ogg->codec, NULL) < 0) return -1;
            continue;
        }
        if (result < 0) return -1;
        /* A damaged packet is skipped, as the ffmpeg command does. */
        if (ogg->packet->stream_index == ogg->stream) {
            result = avcodec_send_packet(ogg->codec, ogg->packet);
            if (result < 0 && result != AVERROR_INVALIDDATA) {
                av_packet_unref(ogg->packet);
                return -1;
            }
        }
        av_packet_unref(ogg->packet);
    }
}

int64_t engine_ogg_read(EngineOgg *ogg, float *out, size_t frames) {
    if (!ogg || !out || ogg->failed) return -1;
    size_t filled = 0;
    while (filled < frames) {
        if (ogg->taken == ogg->held) {
            if (ogg->ended) break;
            ogg->held = ogg->taken = 0;
            if (decode(ogg) < 0) {
                ogg->failed = 1;
                return filled ? (int64_t)filled : -1;
            }
            continue;
        }
        size_t count = ogg->held - ogg->taken;
        if (count > frames - filled) count = frames - filled;
        memcpy(out + filled * 2, ogg->pending + ogg->taken * 2, count * 2 * sizeof(float));
        ogg->taken += count;
        filled += count;
    }
    return (int64_t)filled;
}
#endif
