/* Media Foundation decoder, used by the Windows host. Decoding and scaling run
   on a Direct3D 11 device (DXVA) when one opens, and on the CPU otherwise.
   RELAY_VIDEO_DECODER=cpu skips the graphics device. */
#define COBJMACROS
#include <windows.h>
#include <d3d11.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfobjects.h>
#include <mfreadwrite.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "source.h"
#include "engine_host.h"

#define RELEASE(type, object) do { if (object) { type##_Release(object); (object) = NULL; } } while (0)
static const DWORD STREAM = (DWORD)MF_SOURCE_READER_FIRST_VIDEO_STREAM;

struct VideoSource {
    IMFSourceReader *reader;
    IMFDXGIDeviceManager *manager;
    ID3D11Device *device;
    WCHAR path[1024];
    uint32_t width, height;
    LONG stride; /* for buffers without a 2D interface; negative is bottom-up */
    int hardware, h264;
    /* The reader counts the B-frame delay into every timestamp. */
    uint64_t origin_ns, last_ns, resume_ns;
};

static INIT_ONCE started = INIT_ONCE_STATIC_INIT;
static BOOL started_ok;

static BOOL CALLBACK start(PINIT_ONCE once, PVOID parameter, PVOID *context) {
    (void)once; (void)parameter; (void)context;
    /* Keeps the multithreaded apartment alive for every thread that has not
       chosen one, so no call here depends on the caller's CoInitialize. */
    CO_MTA_USAGE_COOKIE cookie;
    started_ok = SUCCEEDED(CoIncrementMTAUsage(&cookie)) &&
                 SUCCEEDED(MFStartup(MF_VERSION, MFSTARTUP_LITE));
    return TRUE;
}

static void drop_reader(VideoSource *source) {
    RELEASE(IMFSourceReader, source->reader);
    RELEASE(IMFDXGIDeviceManager, source->manager);
    RELEASE(ID3D11Device, source->device);
    source->hardware = 0;
}

/* Whether the adapter has a fixed-function H.264 decoder. */
static int decodes_h264(ID3D11Device *device) {
    static const GUID profile = /* D3D11_DECODER_PROFILE_H264_VLD_NOFGT */
        {0x1b81be68, 0xa0c7, 0x11d3, {0xb9, 0x84, 0x00, 0xc0, 0x4f, 0x2e, 0x73, 0xc5}};
    static const GUID video_device = /* IID_ID3D11VideoDevice */
        {0x10ec4d5b, 0x975a, 0x4689, {0xb9, 0xe4, 0xd0, 0xaa, 0xc3, 0x0f, 0xe3, 0x33}};
    ID3D11VideoDevice *video = NULL;
    BOOL supported = FALSE;
    if (FAILED(ID3D11Device_QueryInterface(device, &video_device, (void **)&video))) return 0;
    if (FAILED(ID3D11VideoDevice_CheckVideoDecoderFormat(video, &profile, DXGI_FORMAT_NV12,
                                                         &supported))) supported = FALSE;
    ID3D11VideoDevice_Release(video);
    return supported != FALSE;
}

static int open_device(VideoSource *source) {
    static const GUID multithread = /* IID_ID3D10Multithread */
        {0x9b7e4e00, 0x342c, 0x4106, {0xa1, 0x9f, 0x4f, 0x27, 0x04, 0xf6, 0x89, 0xf0}};
    ID3D10Multithread *lock = NULL;
    UINT token = 0;
    if (FAILED(D3D11CreateDevice(NULL, D3D_DRIVER_TYPE_HARDWARE, NULL,
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            NULL, 0, D3D11_SDK_VERSION, &source->device, NULL, NULL))) return -1;
    if (FAILED(ID3D11Device_QueryInterface(source->device, &multithread, (void **)&lock))) return -1;
    ID3D10Multithread_SetMultithreadProtected(lock, TRUE);
    ID3D10Multithread_Release(lock);
    if (FAILED(MFCreateDXGIDeviceManager(&token, &source->manager)) ||
        FAILED(IMFDXGIDeviceManager_ResetDevice(source->manager, (IUnknown *)source->device, token)))
        return -1;
    return 0;
}

static int read_stride(VideoSource *source) {
    IMFMediaType *type = NULL;
    UINT64 size = 0;
    UINT32 stride = 0;
    if (FAILED(IMFSourceReader_GetCurrentMediaType(source->reader, STREAM, &type))) return -1;
    HRESULT sized = IMFMediaType_GetUINT64(type, &MF_MT_FRAME_SIZE, &size);
    source->stride = SUCCEEDED(IMFMediaType_GetUINT32(type, &MF_MT_DEFAULT_STRIDE, &stride))
        ? (LONG)stride : (LONG)source->width * 4;
    IMFMediaType_Release(type);
    return SUCCEEDED(sized) && size == ((UINT64)source->width << 32 | source->height) ? 0 : -1;
}

/* The processor letterboxes to keep the picture's shape. Other platforms
   stretch, so describe output pixels that make the shapes equal. */
static UINT64 stretched_pixels(IMFMediaType *native, uint32_t width, uint32_t height) {
    UINT64 size = 0, par = 0;
    if (FAILED(IMFMediaType_GetUINT64(native, &MF_MT_FRAME_SIZE, &size))) return (UINT64)1 << 32 | 1;
    if (FAILED(IMFMediaType_GetUINT64(native, &MF_MT_PIXEL_ASPECT_RATIO, &par)) ||
        !(par >> 32) || !(UINT32)par) par = (UINT64)1 << 32 | 1;
    uint64_t x = (size >> 32) * (par >> 32) * height;
    uint64_t y = (uint64_t)(UINT32)size * (UINT32)par * width;
    for (uint64_t a = x, b = y; ; ) {
        if (!b) {
            if (a) { x /= a; y /= a; }
            break;
        }
        uint64_t rest = a % b;
        a = b;
        b = rest;
    }
    while (x > UINT32_MAX || y > UINT32_MAX) { x >>= 1; y >>= 1; }
    return x && y ? x << 32 | y : (UINT64)1 << 32 | 1;
}

static int open_reader(VideoSource *source, int hardware) {
    IMFAttributes *attributes = NULL;
    IMFMediaType *native = NULL, *type = NULL;
    int result = -1;
    drop_reader(source);
    if (hardware && open_device(source) != 0) goto done;
    if (FAILED(MFCreateAttributes(&attributes, 3)) ||
        /* Lets the reader convert to RGB and scale to the requested size. */
        FAILED(IMFAttributes_SetUINT32(attributes, &MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, TRUE)))
        goto done;
    if (hardware &&
        (FAILED(IMFAttributes_SetUnknown(attributes, &MF_SOURCE_READER_D3D_MANAGER, (IUnknown *)source->manager)) ||
         FAILED(IMFAttributes_SetUINT32(attributes, &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, TRUE))))
        goto done;
    if (FAILED(MFCreateSourceReaderFromURL(source->path, attributes, &source->reader)) ||
        FAILED(IMFSourceReader_SetStreamSelection(source->reader, (DWORD)MF_SOURCE_READER_ALL_STREAMS, FALSE)) ||
        FAILED(IMFSourceReader_SetStreamSelection(source->reader, STREAM, TRUE)) ||
        FAILED(IMFSourceReader_GetNativeMediaType(source->reader, STREAM, 0, &native)))
        goto done;
    GUID codec;
    source->h264 = SUCCEEDED(IMFMediaType_GetGUID(native, &MF_MT_SUBTYPE, &codec)) &&
                   IsEqualGUID(&codec, &MFVideoFormat_H264);
    if (FAILED(MFCreateMediaType(&type)) ||
        FAILED(IMFMediaType_SetGUID(type, &MF_MT_MAJOR_TYPE, &MFMediaType_Video)) ||
        FAILED(IMFMediaType_SetGUID(type, &MF_MT_SUBTYPE, &MFVideoFormat_RGB32)) ||
        FAILED(IMFMediaType_SetUINT64(type, &MF_MT_FRAME_SIZE, (UINT64)source->width << 32 | source->height)) ||
        FAILED(IMFMediaType_SetUINT64(type, &MF_MT_PIXEL_ASPECT_RATIO,
                                       stretched_pixels(native, source->width, source->height))) ||
        FAILED(IMFSourceReader_SetCurrentMediaType(source->reader, STREAM, NULL, type)) ||
        read_stride(source) != 0)
        goto done;
    source->hardware = hardware;
    result = 0;
done:
    RELEASE(IMFMediaType, type);
    RELEASE(IMFMediaType, native);
    RELEASE(IMFAttributes, attributes);
    if (result != 0) drop_reader(source);
    return result;
}

/* Media Foundation takes neither the \\?\ prefix nor every relative form. */
static int wide_path(const char *path, WCHAR *out, DWORD capacity) {
    WCHAR raw[1024];
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, raw, 1024)) return -1;
    WCHAR *start = raw;
    if (wcsncmp(start, L"\\\\?\\UNC\\", 8) == 0) { start += 6; *start = L'\\'; }
    else if (wcsncmp(start, L"\\\\?\\", 4) == 0) start += 4;
    DWORD length = GetFullPathNameW(start, capacity, out, NULL);
    return length && length < capacity ? 0 : -1;
}

int video_source_seek(VideoSource *source, uint64_t time_ns);

/* The first picture's time, which playback calls zero. */
static int read_origin(VideoSource *source) {
    for (;;) {
        DWORD flags = 0;
        LONGLONG time = 0;
        IMFSample *sample = NULL;
        if (FAILED(IMFSourceReader_ReadSample(source->reader, STREAM, 0, NULL, &flags, &time, &sample)) ||
            (flags & (MF_SOURCE_READERF_ERROR | MF_SOURCE_READERF_ENDOFSTREAM))) {
            RELEASE(IMFSample, sample);
            return -1;
        }
        if (!sample) continue;
        IMFSample_Release(sample);
        source->origin_ns = time > 0 ? (uint64_t)time * 100 : 0;
        return video_source_seek(source, 0);
    }
}

VideoSource *video_source_open(const char *path, uint32_t width, uint32_t height,
                               uint64_t *duration_ns) {
    InitOnceExecuteOnce(&started, start, NULL, NULL);
    if (!started_ok) return NULL;
    VideoSource *source = (VideoSource *)calloc(1, sizeof(*source));
    if (!source) return NULL;
    source->width = width;
    source->height = height;
    const char *choice = getenv("RELAY_VIDEO_DECODER");
    int hardware = !choice || _stricmp(choice, "cpu") != 0;
    if (wide_path(path, source->path, 1024) != 0 ||
        GetFileAttributesW(source->path) == INVALID_FILE_ATTRIBUTES ||
        (!(hardware && open_reader(source, 1) == 0 && read_origin(source) == 0) &&
         !(open_reader(source, 0) == 0 && read_origin(source) == 0))) {
        video_source_close(source);
        return NULL;
    }
    PROPVARIANT value;
    PropVariantInit(&value);
    *duration_ns = 0;
    if (SUCCEEDED(IMFSourceReader_GetPresentationAttribute(source->reader,
            (DWORD)MF_SOURCE_READER_MEDIASOURCE, &MF_PD_DURATION, &value)) && value.vt == VT_UI8)
        *duration_ns = value.uhVal.QuadPart * 100;
    PropVariantClear(&value);
    return source;
}

static void copy_rgba(uint8_t *out, const uint8_t *row, LONG pitch, uint32_t width, uint32_t height) {
    for (uint32_t y = 0; y < height; ++y, row += pitch) {
        const uint8_t *in = row;
        for (uint32_t x = 0; x < width; ++x, in += 4, out += 4) {
            out[0] = in[2];
            out[1] = in[1];
            out[2] = in[0];
            out[3] = 255;
        }
    }
}

static int copy_sample(VideoSource *source, IMFSample *sample, uint8_t *rgba) {
    static const GUID two_d = /* IID_IMF2DBuffer */
        {0x7dc9d5f9, 0x9ed9, 0x44ec, {0x9b, 0xbf, 0x06, 0x00, 0xbb, 0x58, 0x9f, 0xbb}};
    IMFMediaBuffer *buffer = NULL;
    IMF2DBuffer *surface = NULL;
    BYTE *data = NULL;
    LONG pitch = 0;
    DWORD length = 0;
    int result = -1;
    if (FAILED(IMFSample_ConvertToContiguousBuffer(sample, &buffer))) return -1;
    if (SUCCEEDED(IMFMediaBuffer_QueryInterface(buffer, &two_d, (void **)&surface))) {
        if (SUCCEEDED(IMF2DBuffer_Lock2D(surface, &data, &pitch))) {
            copy_rgba(rgba, data, pitch, source->width, source->height);
            IMF2DBuffer_Unlock2D(surface);
            result = 1;
        }
        IMF2DBuffer_Release(surface);
    } else if (SUCCEEDED(IMFMediaBuffer_Lock(buffer, &data, NULL, &length))) {
        size_t row = (size_t)(source->stride < 0 ? -source->stride : source->stride);
        if (length >= row * source->height) {
            const uint8_t *top = source->stride < 0 ? data + row * (source->height - 1) : data;
            copy_rgba(rgba, top, source->stride, source->width, source->height);
            result = 1;
        }
        IMFMediaBuffer_Unlock(buffer);
    }
    IMFMediaBuffer_Release(buffer);
    return result;
}

/* Carry on after the last good frame on the CPU. */
static int fall_back(VideoSource *source) {
    fprintf(stderr, "video: graphics decoding failed, continuing on the CPU\n");
    if (open_reader(source, 0) != 0) return -1;
    source->resume_ns = source->last_ns;
    return video_source_seek(source, source->last_ns);
}

int video_source_next(VideoSource *source, uint8_t *rgba, uint64_t *time_ns) {
    for (;;) {
        if (!source->reader) return -1;
        DWORD flags = 0;
        LONGLONG time = 0;
        IMFSample *sample = NULL;
        HRESULT read = IMFSourceReader_ReadSample(source->reader, STREAM, 0, NULL, &flags, &time, &sample);
        int failed = FAILED(read) || (flags & MF_SOURCE_READERF_ERROR) ||
                     ((flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) && read_stride(source) != 0);
        uint64_t now = time > 0 ? (uint64_t)time * 100 : 0;
        now = now > source->origin_ns ? now - source->origin_ns : 0;
        int result = 0;
        if (!failed && sample) {
            /* After a fallback, pass over what was already shown. */
            if (source->resume_ns && now <= source->resume_ns) {
                IMFSample_Release(sample);
                continue;
            }
            result = copy_sample(source, sample, rgba);
            failed = result < 0;
        }
        RELEASE(IMFSample, sample);
        if (failed) {
            if (source->hardware && fall_back(source) == 0) continue;
            return -1;
        }
        if (result == 1) {
            *time_ns = source->last_ns = now;
            source->resume_ns = 0;
            return 1;
        }
        if (flags & MF_SOURCE_READERF_ENDOFSTREAM) return 0;
    }
}

int video_source_seek(VideoSource *source, uint64_t time_ns) {
    static const GUID format_100ns = {0};
    PROPVARIANT position;
    PropVariantInit(&position);
    position.vt = VT_I8;
    position.hVal.QuadPart = (LONGLONG)((time_ns + source->origin_ns) / 100);
    if (!source->reader) return -1;
    return SUCCEEDED(IMFSourceReader_SetCurrentPosition(source->reader, &format_100ns, &position)) ? 0 : -1;
}

uint32_t video_source_decoder(const VideoSource *source) {
    if (!source->hardware) return ENGINE_VIDEO_CPU;
    return source->h264 && decodes_h264(source->device) ? ENGINE_VIDEO_HARDWARE : ENGINE_VIDEO_SYSTEM;
}

void video_source_close(VideoSource *source) {
    if (!source) return;
    drop_reader(source);
    free(source);
}
