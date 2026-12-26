// Simulate default-output loss by intercepting the CoreAudio lookup. The
// final restart opens the existing output with zero-valued PCM.
#import "audio.h"
#import <CoreAudio/CoreAudio.h>
#include <assert.h>
#include <unistd.h>

static BOOL missing;
static AudioObjectPropertyListenerBlock defaultListener;

static OSStatus probe_property(AudioObjectID object, const AudioObjectPropertyAddress *address,
                               UInt32 qualifierSize, const void *qualifier, UInt32 *size, void *data) {
    if (missing && object == kAudioObjectSystemObject &&
        address->mSelector == kAudioHardwarePropertyDefaultOutputDevice) {
        assert(*size >= sizeof(AudioDeviceID));
        *(AudioDeviceID *)data = kAudioObjectUnknown;
        *size = sizeof(AudioDeviceID);
        return noErr;
    }
    return AudioObjectGetPropertyData(object, address, qualifierSize, qualifier, size, data);
}

static OSStatus listen_default(AudioObjectID object, const AudioObjectPropertyAddress *address,
                               dispatch_queue_t queue, AudioObjectPropertyListenerBlock listener) {
    if (object == kAudioObjectSystemObject) {
        defaultListener = listener;
        return noErr;
    }
    return AudioObjectAddPropertyListenerBlock(object, address, queue, listener);
}

static OSStatus unlisten_default(AudioObjectID object, const AudioObjectPropertyAddress *address,
                                 dispatch_queue_t queue, AudioObjectPropertyListenerBlock listener) {
    if (object == kAudioObjectSystemObject) {
        defaultListener = nil;
        return noErr;
    }
    return AudioObjectRemovePropertyListenerBlock(object, address, queue, listener);
}

#define AudioObjectGetPropertyData probe_property
#define AudioObjectAddPropertyListenerBlock listen_default
#define AudioObjectRemovePropertyListenerBlock unlisten_default
#import "audio.m"
#undef AudioObjectGetPropertyData
#undef AudioObjectAddPropertyListenerBlock
#undef AudioObjectRemovePropertyListenerBlock

static atomic_uint_fast64_t calls, endNS;

static void mix_stub(void *context, float *pcm, uint32_t frames, uint64_t at) {
    (void)context;
    assert(frames > 0 && frames <= 128 && at >= atomic_load(&endNS));
    atomic_store(&endNS, at + mac_samples_ns(frames));
    atomic_fetch_add(&calls, 1);
    memset(pcm, 0, 2 * frames * sizeof(*pcm));
}

int main(void) {
    @autoreleasepool {
        MacClock clock = mac_clock_create();
        EngineApp withoutMixer = {0};
        MacAudio *noMixer = [[MacAudio alloc] initWithApp:&withoutMixer block:128 clock:clock];
        assert([noMixer startRequiringDevice:NO] && ![noMixer startRequiringDevice:YES]);
        EngineApp app = {.mix = mix_stub};
        MacAudio *audio = [[MacAudio alloc] initWithApp:&app block:128 clock:clock];
        const AudioObjectPropertyAddress change = {
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain
        };
        assert(defaultListener);
        missing = YES;
        assert(![audio startRequiringDevice:YES]);
        [audio mixSilentlyThrough:mac_now_ns(clock)];
        assert(!atomic_load(&calls) && !audio.framesMixed);

        assert([audio startRequiringDevice:NO]);
        uint64_t now = mac_now_ns(clock);
        [audio mixSilentlyThrough:now];
        [audio mixSilentlyThrough:now + UINT64_C(20000000)];
        uint64_t silentFrames = audio.framesMixed;
        assert(silentFrames >= 960 && atomic_load(&calls) > 1);
        [audio stop];
        [audio mixSilentlyThrough:now + UINT64_C(40000000)];
        assert(audio.framesMixed == silentFrames);

        missing = NO;
        defaultListener(1, &change);
        assert(audio.needsRestart);
        assert([audio startRequiringDevice:YES] && !audio.needsRestart);
        for (int tries = 0; tries < 100 && audio.framesMixed == silentFrames; ++tries)
            usleep(10000);
        [audio stop];
        assert(audio.framesMixed > silentFrames && !audio.underruns);
        uint64_t stoppedFrames = audio.framesMixed;
        usleep(20000);
        assert(audio.framesMixed == stoppedFrames);
        printf("CoreAudio recovery: %llu silent frames, %llu restored device frames\n",
               silentFrames, stoppedFrames - silentFrames);
    }
    return 0;
}
