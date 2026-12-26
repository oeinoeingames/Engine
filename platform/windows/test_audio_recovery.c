/* Build this translation unit alone. The fixture drives the real retry loop
   without changing the machine's default WASAPI endpoint. */
#include "audio.c"
#include <assert.h>
#include <string.h>

typedef struct Probe {
    DWORD owner;
    uint32_t attempts, calls;
    uint64_t end_ns;
} Probe;

uint64_t windows_now_ns(void) {
    LARGE_INTEGER ticks, frequency;
    QueryPerformanceCounter(&ticks);
    QueryPerformanceFrequency(&frequency);
    uint64_t t = (uint64_t)ticks.QuadPart, f = (uint64_t)frequency.QuadPart;
    return t / f * NS_PER_SECOND + t % f * NS_PER_SECOND / f;
}

static void mix_stub(void *context, float *pcm, uint32_t frames, uint64_t at) {
    Probe *probe = context;
    assert(GetCurrentThreadId() == probe->owner);
    assert(frames > 0 && frames <= 128 && at >= probe->end_ns);
    ++probe->calls;
    probe->end_ns = at + frames_ns(frames);
    memset(pcm, 0, 2 * frames * sizeof(*pcm));
}

static HRESULT endpoint_stub(WindowsAudio *audio) {
    Probe *probe = audio->app->audio;
    switch (++probe->attempts) {
        case 1:
            return AUDCLNT_E_DEVICE_INVALIDATED;
        case 2:
            assert(probe->calls > 0);
            return HRESULT_FROM_WIN32(ERROR_NOT_FOUND);
        default:
            assert(probe->calls > 1);
            assert(audio->next_playback_ns >= probe->end_ns);
            return S_OK;
    }
}

int main(void) {
    Probe probe = {.owner = GetCurrentThreadId()};
    EngineApp app = {.audio = &probe, .mix = mix_stub};
    WindowsAudio audio = {.app = &app, .block_frames = 128, .require_device = 1};
    audio.ready = CreateEventW(NULL, TRUE, FALSE, NULL);
    audio.stop = CreateEventW(NULL, TRUE, FALSE, NULL);
    assert(audio.ready && audio.stop);

    assert(recover_output(&audio, endpoint_stub) == AUDCLNT_E_DEVICE_INVALIDATED);
    assert(probe.attempts == 1 && probe.calls == 0 && audio.frames == 0);
    probe.attempts = 0;
    audio.require_device = 0;
    audio.next_playback_ns = probe.end_ns = windows_now_ns() + frames_ns(128);
    assert(recover_output(&audio, endpoint_stub) == S_OK);
    assert(probe.attempts == 3 && probe.calls > 1);
    assert(audio.frames == (uint64_t)probe.calls * 128 && audio.underruns == 0);
    assert(SetEvent(audio.stop));
    assert(recover_output(&audio, endpoint_stub) == S_OK && probe.attempts == 3);
    CloseHandle(audio.stop);
    CloseHandle(audio.ready);
    printf("WASAPI recovery: two failed endpoints, %u serial silent callbacks, one successful retry\n", probe.calls);
    return 0;
}
