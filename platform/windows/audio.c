#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#define COBJMACROS
#include <windows.h>
#include <audioclient.h>
#include <avrt.h>
#include <mmdeviceapi.h>
#include <mmreg.h>
#include <process.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "audio.h"

#define NS_PER_SECOND UINT64_C(1000000000)

// The WASAPI identifiers are absent from some MinGW UUID import libraries.
static const CLSID device_enumerator_class = {
    0xbcde0395, 0xe52f, 0x467c, {0x8e, 0x3d, 0xc4, 0x57, 0x92, 0x91, 0x69, 0x2e}
};
static const IID device_enumerator_iid = {
    0xa95664d2, 0x9614, 0x4f35, {0xa7, 0x46, 0xde, 0x8d, 0xb6, 0x36, 0x17, 0xe6}
};
static const IID client_iid = {
    0x1cb9ad4c, 0xdbfa, 0x4c32, {0xb1, 0x78, 0xc2, 0xf5, 0x68, 0xa7, 0x03, 0xb2}
};
static const IID client3_iid = {
    0x7ed4ee07, 0x8e67, 0x4cd4, {0x8c, 0x1a, 0x2b, 0x7a, 0x59, 0x87, 0xad, 0x42}
};
// KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, for the shared mix format.
static const GUID float_subtype = {
    0x00000003, 0x0000, 0x0010, {0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71}
};
static const IID render_client_iid = {
    0xf294acfc, 0x3146, 0x4483, {0xa7, 0xbf, 0xad, 0xdc, 0xa7, 0xc2, 0x60, 0xe2}
};
static const IID clock_iid = {
    0xcd63314f, 0x3fba, 0x4a1b, {0x81, 0x2c, 0xef, 0x96, 0x35, 0x87, 0x28, 0xe7}
};

struct WindowsAudio {
    const EngineApp *app;
    HANDLE thread, ready, stop, render_event;
    uint32_t block_frames;
    int require_device;
    volatile LONG status; /* HRESULT; also published to the host after startup */
    uint64_t frames, underruns; /* Read by the host after joining. */
    uint64_t next_playback_ns; /* Worker-owned across endpoint replacements. */
    /* Worker-owned: frames of the current stream. target is how full it is kept. */
    uint32_t period, target, capacity;
};

typedef struct PlaybackClock {
    IAudioClock *device;
    uint64_t frequency;
    uint64_t written_frames;
    uint64_t period_ns;
} PlaybackClock;

static uint64_t frames_ns(uint64_t frames) {
    return frames / ENGINE_SAMPLE_RATE * NS_PER_SECOND
        + frames % ENGINE_SAMPLE_RATE * NS_PER_SECOND / ENGINE_SAMPLE_RATE;
}

static uint64_t playback_time(WindowsAudio *audio, PlaybackClock *clock, uint32_t padding) {
    uint64_t now = windows_now_ns();
    uint64_t playback = now + frames_ns(padding);
    UINT64 position, qpc_100ns;
    if (clock->device && IAudioClock_GetPosition(clock->device, &position, &qpc_100ns) == S_OK
        && position != 0) {
        // The endpoint reports the speaker position and its matching QPC sample.
        // Compare it with our write cursor to place the packet on the input timeline.
        uint64_t played_ns = position / clock->frequency * NS_PER_SECOND
            + (uint64_t)((double)(position % clock->frequency) * NS_PER_SECOND / clock->frequency);
        uint64_t written_ns = frames_ns(clock->written_frames);
        if (played_ns <= written_ns) {
            // GetPosition reports an already scaled QPC timestamp. Some
            // drivers report stale or out-of-domain values, which cannot time
            // input. Keep the queued-frame estimate unless the clocks agree.
            playback = windows_audio_correlate(windows_now_ns(), qpc_100ns,
                                                written_ns - played_ns, playback);
        } else if (padding == 0) {
            // An empty buffer at the normal event boundary is expected. Count
            // a gap only when the audio clock ran a full period past our writes.
            if (played_ns - written_ns >= clock->period_ns) ++audio->underruns;
            clock->written_frames = played_ns / NS_PER_SECOND * ENGINE_SAMPLE_RATE
                + played_ns % NS_PER_SECOND * ENGINE_SAMPLE_RATE / NS_PER_SECOND;
        }
    }
    if (playback < now) playback = now;
    if (playback < audio->next_playback_ns) playback = audio->next_playback_ns;
    return playback;
}

static HRESULT render_audio(WindowsAudio *audio, IAudioClient *client, IAudioRenderClient *render,
                            PlaybackClock *clock, UINT32 capacity) {
    UINT32 padding;
    HRESULT hr = IAudioClient_GetCurrentPadding(client, &padding);
    if (FAILED(hr)) return hr;
    if (padding > capacity) return E_UNEXPECTED;
    // Every queued frame delays new sound, so keep only what the engine needs
    // between wakes. An empty queue means that was too little: keep a bit more.
    uint64_t underruns = audio->underruns;
    uint64_t playback = playback_time(audio, clock, padding);
    if (!padding && audio->target >= 2 * audio->period) {
        if (audio->underruns == underruns) ++audio->underruns;
        uint32_t more = audio->target + audio->period / 2;
        audio->target = more < capacity ? more : capacity;
    }
    if (padding >= audio->target) return S_OK;
    UINT32 frames = audio->target - padding;
    BYTE *data;
    hr = IAudioRenderClient_GetBuffer(render, frames, &data);
    if (FAILED(hr)) return hr;
    float *pcm = (float *)data;
    for (UINT32 offset = 0; offset < frames;) {
        UINT32 count = frames - offset;
        if (count > audio->block_frames) count = audio->block_frames;
        audio->app->mix(audio->app->audio, pcm + (size_t)offset * 2, count,
                        playback + frames_ns(offset));
        offset += count;
    }
    audio->next_playback_ns = playback + frames_ns(frames);
    hr = IAudioRenderClient_ReleaseBuffer(render, frames, 0);
    if (SUCCEEDED(hr)) {
        clock->written_frames += frames;
        audio->frames += frames;
    }
    return hr;
}

static HRESULT render_without_device(WindowsAudio *audio) {
    // Keep the 48 kHz mixer and input in the same QPC timeline during retries.
    float pcm[480 * 2] = {0};
    uint32_t block = audio->block_frames < 480 ? audio->block_frames : 480;
    uint64_t start = windows_now_ns();
    if (start < audio->next_playback_ns) start = audio->next_playback_ns;
    uint64_t retry = start + UINT64_C(500000000);
    uint64_t mixed = 0;
    SetEvent(audio->ready);
    for (;;) {
        uint64_t next = start + frames_ns(mixed);
        uint64_t now = windows_now_ns();
        if (now >= retry) return S_FALSE;
        DWORD delay = next > now ? (DWORD)((next - now + 999999) / 1000000) : 0;
        DWORD result = WaitForSingleObject(audio->stop, delay);
        if (result == WAIT_OBJECT_0) return S_OK;
        if (result == WAIT_FAILED) return HRESULT_FROM_WIN32(GetLastError());
        if (delay) continue;
        audio->app->mix(audio->app->audio, pcm, block, next);
        mixed += block;
        audio->frames += block;
        audio->next_playback_ns = start + frames_ns(mixed);
    }
}

// Shared mode at the smallest period the driver offers (Windows 10). It takes only
// the engine's own format, so a device mixing in another one uses the old path.
static HRESULT open_low_latency(IMMDevice *device, IAudioClient **client, uint32_t *period) {
    IAudioClient3 *client3 = NULL;
    WAVEFORMATEX *mix = NULL;
    HRESULT hr = IMMDevice_Activate(device, &client3_iid, CLSCTX_INPROC_SERVER, NULL, (void **)&client3);
    if (FAILED(hr)) return hr;
    hr = IAudioClient3_GetMixFormat(client3, &mix);
    if (SUCCEEDED(hr)) {
        const WAVEFORMATEXTENSIBLE *wide = (const WAVEFORMATEXTENSIBLE *)mix;
        int floating = mix->wFormatTag == WAVE_FORMAT_IEEE_FLOAT
            || (mix->wFormatTag == WAVE_FORMAT_EXTENSIBLE && mix->cbSize >= 22
                && IsEqualGUID(&wide->SubFormat, &float_subtype));
        if (!floating || mix->nChannels != 2 || mix->wBitsPerSample != 32
            || mix->nSamplesPerSec != ENGINE_SAMPLE_RATE) hr = AUDCLNT_E_UNSUPPORTED_FORMAT;
    }
    UINT32 usual, step, least, most;
    if (SUCCEEDED(hr))
        hr = IAudioClient3_GetSharedModeEnginePeriod(client3, mix, &usual, &step, &least, &most);
    if (SUCCEEDED(hr))
        hr = IAudioClient3_InitializeSharedAudioStream(client3, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                                                       least, mix, NULL);
    CoTaskMemFree(mix);
    if (FAILED(hr)) {
        IAudioClient3_Release(client3);
        return hr;
    }
    *client = (IAudioClient *)client3;
    *period = least;
    return S_OK;
}

static HRESULT open_shared(IMMDevice *device, IAudioClient **client, uint32_t *period) {
    HRESULT hr = IMMDevice_Activate(device, &client_iid, CLSCTX_INPROC_SERVER, NULL, (void **)client);
    if (FAILED(hr)) return hr;
    WAVEFORMATEX format = {
        WAVE_FORMAT_IEEE_FLOAT, 2, ENGINE_SAMPLE_RATE, ENGINE_SAMPLE_RATE * 8, 8, 32, 0
    };
    DWORD flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    hr = IAudioClient_Initialize(*client, AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &format, NULL);
    if (FAILED(hr)) return hr;
    REFERENCE_TIME time;
    *period = 0; // unknown: keep the whole buffer full
    if (SUCCEEDED(IAudioClient_GetDevicePeriod(*client, &time, NULL)) && time > 0)
        *period = (uint32_t)(((uint64_t)time * ENGINE_SAMPLE_RATE + 9999999) / 10000000);
    return S_OK;
}

static HRESULT run_device(WindowsAudio *audio) {
    IMMDeviceEnumerator *enumerator = NULL;
    IMMDevice *device = NULL;
    IAudioClient *client = NULL;
    IAudioRenderClient *render = NULL;
    PlaybackClock clock = {0};
    HANDLE scheduling = NULL;
    BOOL started = FALSE;
    ResetEvent(audio->render_event);
    HRESULT hr = CoCreateInstance(&device_enumerator_class, NULL, CLSCTX_INPROC_SERVER,
                          &device_enumerator_iid, (void **)&enumerator);
    if (FAILED(hr)) goto done;
    hr = IMMDeviceEnumerator_GetDefaultAudioEndpoint(enumerator, eRender, eConsole, &device);
    if (FAILED(hr)) goto done;
    uint32_t period = 0;
    if (FAILED(open_low_latency(device, &client, &period))) {
        hr = open_shared(device, &client, &period);
        if (FAILED(hr)) goto done;
    }
    hr = IAudioClient_SetEventHandle(client, audio->render_event);
    if (FAILED(hr)) goto done;
    UINT32 capacity;
    hr = IAudioClient_GetBufferSize(client, &capacity);
    if (FAILED(hr)) goto done;
    if (!capacity) { hr = E_UNEXPECTED; goto done; }
    hr = IAudioClient_GetService(client, &render_client_iid, (void **)&render);
    if (FAILED(hr)) goto done;

    if (SUCCEEDED(IAudioClient_GetService(client, &clock_iid, (void **)&clock.device))
        && (FAILED(IAudioClock_GetFrequency(clock.device, &clock.frequency)) || !clock.frequency)) {
        IAudioClock_Release(clock.device);
        clock.device = NULL;
    }
    if (!period || period > capacity) period = capacity;
    clock.period_ns = frames_ns(period);
    audio->period = period;
    audio->capacity = capacity;
    audio->target = 2 * period < capacity ? 2 * period : capacity;

    // Prime the device with silence so the game is never given a time for audio
    // written before the endpoint has started its clock.
    BYTE *data;
    hr = IAudioRenderClient_GetBuffer(render, audio->target, &data);
    if (FAILED(hr)) goto done;
    hr = IAudioRenderClient_ReleaseBuffer(render, audio->target, AUDCLNT_BUFFERFLAGS_SILENT);
    if (FAILED(hr)) goto done;
    clock.written_frames = audio->target;
    DWORD task_index = 0;
    scheduling = AvSetMmThreadCharacteristicsW(L"Pro Audio", &task_index);

    hr = IAudioClient_Start(client);
    if (FAILED(hr)) goto done;
    started = TRUE;
    SetEvent(audio->ready);

    HANDLE events[] = {audio->stop, audio->render_event};
    for (;;) {
        DWORD result = WaitForMultipleObjects(2, events, FALSE, 2000);
        if (result == WAIT_OBJECT_0) break;
        if (result == WAIT_OBJECT_0 + 1 || result == WAIT_TIMEOUT) {
            // A timeout probes the endpoint when device invalidation also stops events.
            hr = render_audio(audio, client, render, &clock, capacity);
        } else {
            hr = HRESULT_FROM_WIN32(GetLastError());
        }
        if (FAILED(hr)) break;
    }

done:
    if (started) IAudioClient_Stop(client);
    if (scheduling) AvRevertMmThreadCharacteristics(scheduling);
    if (clock.device) IAudioClock_Release(clock.device);
    if (render) IAudioRenderClient_Release(render);
    if (client) IAudioClient_Release(client);
    if (device) IMMDevice_Release(device);
    if (enumerator) IMMDeviceEnumerator_Release(enumerator);
    return hr;
}

static HRESULT recover_output(WindowsAudio *audio, HRESULT (*open_and_run)(WindowsAudio *)) {
    BOOL silent = FALSE;
    HRESULT hr;
    do {
        DWORD stop = WaitForSingleObject(audio->stop, 0);
        if (stop == WAIT_OBJECT_0) return S_OK;
        if (stop == WAIT_FAILED) return HRESULT_FROM_WIN32(GetLastError());
        hr = open_and_run(audio);
        if (SUCCEEDED(hr) || audio->require_device) return hr;
        if (!silent) {
            fprintf(stderr, "Windows WASAPI output unavailable (0x%08lx). Running the mixer silently.\n",
                    (unsigned long)hr);
            silent = TRUE;
        }
        hr = render_without_device(audio);
    } while (hr == S_FALSE);
    return hr;
}

static unsigned __stdcall audio_worker(void *context) {
    WindowsAudio *audio = context;
    HRESULT hr = CoInitializeEx(NULL, COINIT_MULTITHREADED);
    if (SUCCEEDED(hr)) {
        /* RELAY_AUDIO=silent runs the mixer on the clock alone and never opens
           an endpoint, so device tests need no speakers. */
        const char *choice = getenv("RELAY_AUDIO");
        if (choice && strcmp(choice, "silent") == 0) {
            do hr = render_without_device(audio); while (hr == S_FALSE);
        } else {
            hr = recover_output(audio, run_device);
        }
        CoUninitialize();
    }
    if (FAILED(hr)) {
        InterlockedExchange(&audio->status, hr);
        fprintf(stderr, "Windows WASAPI output failed (0x%08lx)\n", (unsigned long)hr);
    }
    SetEvent(audio->ready);
    return 0;
}

WindowsAudio *windows_audio_start(const EngineApp *app, uint32_t requested_frames,
                                  int require_device) {
    if (!app || !app->mix) return NULL;
    WindowsAudio *audio = calloc(1, sizeof(*audio));
    if (!audio) return NULL;
    audio->app = app;
    audio->require_device = require_device;
    audio->block_frames = requested_frames ? requested_frames : 128;
    audio->ready = CreateEventW(NULL, TRUE, FALSE, NULL);
    audio->stop = CreateEventW(NULL, TRUE, FALSE, NULL);
    audio->render_event = CreateEventW(NULL, FALSE, FALSE, NULL);
    if (audio->ready && audio->stop && audio->render_event) {
        audio->thread = (HANDLE)_beginthreadex(NULL, 0, audio_worker, audio, 0, NULL);
        if (audio->thread && WaitForSingleObject(audio->ready, INFINITE) == WAIT_OBJECT_0
            && !windows_audio_failed(audio)) return audio;
    }
    windows_audio_stop(audio, NULL);
    return NULL;
}

int windows_audio_failed(const WindowsAudio *audio) {
    return audio && FAILED(InterlockedCompareExchange((volatile LONG *)&audio->status, 0, 0));
}

int windows_audio_stop(WindowsAudio *audio, EngineStats *stats) {
    if (!audio) return 0;
    if (audio->thread) {
        SetEvent(audio->stop);
        WaitForSingleObject(audio->thread, INFINITE);
        CloseHandle(audio->thread);
    }
    int failed = windows_audio_failed(audio);
    if (stats) {
        stats->audio_frames += audio->frames;
        stats->underruns += audio->underruns;
    }
    if (audio->render_event) CloseHandle(audio->render_event);
    if (audio->stop) CloseHandle(audio->stop);
    if (audio->ready) CloseHandle(audio->ready);
    free(audio);
    return failed;
}
