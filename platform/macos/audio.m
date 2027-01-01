#import "audio.h"
#import <CoreAudio/CoreAudio.h>
#include <math.h>
#include <stdio.h>

// Single producer (the serialized render callback) and single consumer (the main thread).
// Only allocated for a requested device profile. This holds about 175 seconds of 128-frame chunks.
enum { AudioProfileSlots = 65536 };

typedef struct MacAudioEvent {
    uint64_t endNS;
    uint64_t durationNS;
    uint32_t frames;
} MacAudioEvent;

typedef struct MacAudioProfile {
    atomic_uint_fast64_t write;
    atomic_uint_fast64_t read;
    atomic_uint_fast64_t dropped;
    MacAudioEvent events[AudioProfileSlots];
} MacAudioProfile;

static void record_audio(MacAudioProfile *profile, uint64_t startNS, uint64_t endNS, uint32_t frames) {
    uint64_t write = atomic_load_explicit(&profile->write, memory_order_relaxed);
    uint64_t read = atomic_load_explicit(&profile->read, memory_order_acquire);
    if (write - read >= AudioProfileSlots) {
        atomic_fetch_add_explicit(&profile->dropped, 1, memory_order_relaxed);
        return;
    }
    profile->events[write % AudioProfileSlots] = (MacAudioEvent){endNS, endNS - startNS, frames};
    atomic_store_explicit(&profile->write, write + 1, memory_order_release);
}

OSStatus mac_audio_render(void *user, AudioUnitRenderActionFlags *flags,
                          const AudioTimeStamp *timestamp, UInt32 bus, UInt32 frames,
                          AudioBufferList *buffers) {
    (void)bus;
    MacAudioContext *state = user;
    if (!frames) return noErr;

    size_t bytes = (size_t)frames * 2 * sizeof(float);
    if (!buffers || buffers->mNumberBuffers != 1 || buffers->mBuffers[0].mNumberChannels != 2 ||
        !buffers->mBuffers[0].mData || buffers->mBuffers[0].mDataByteSize < bytes) {
        if (buffers) {
            for (UInt32 i = 0; i < buffers->mNumberBuffers; ++i) {
                AudioBuffer buffer = buffers->mBuffers[i];
                if (buffer.mData) memset(buffer.mData, 0, buffer.mDataByteSize);
            }
        }
        *flags |= kAudioUnitRenderAction_OutputIsSilence;
        atomic_fetch_add_explicit(&state->underruns, 1, memory_order_relaxed);
        return noErr;
    }

    if (timestamp && (timestamp->mFlags & kAudioTimeStampSampleTimeValid)) {
        if (state->hasSampleTime && timestamp->mSampleTime > state->nextSampleTime + 1) {
            atomic_fetch_add_explicit(&state->underruns, 1, memory_order_relaxed);
        }
        state->nextSampleTime = timestamp->mSampleTime + frames;
        state->hasSampleTime = YES;
    } else {
        state->hasSampleTime = NO;
    }
    uint64_t playback = timestamp && (timestamp->mFlags & kAudioTimeStampHostTimeValid)
        ? mac_clock_ns(state->clock, timestamp->mHostTime)
        : mac_now_ns(state->clock) + mac_samples_ns(frames);
    playback += state->latencyNS;
    playback = MAX(playback, state->nextPlaybackNS);

    float *pcm = buffers->mBuffers[0].mData;
    for (UInt32 offset = 0; offset < frames;) {
        UInt32 count = MIN(frames - offset, state->block);
        uint64_t start = state->profile ? mac_now_ns(state->clock) : 0;
        state->mix(state->user, pcm + (size_t)offset * 2, count, playback + mac_samples_ns(offset));
        if (state->profile) record_audio(state->profile, start, mac_now_ns(state->clock), count);
        offset += count;
    }
    state->nextPlaybackNS = playback + mac_samples_ns(frames);
    atomic_fetch_add_explicit(&state->frames, frames, memory_order_relaxed);
    return noErr;
}

static const AudioObjectPropertyAddress DefaultOutput = {
    kAudioHardwarePropertyDefaultOutputDevice,
    kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyElementMain
};
static const AudioObjectPropertyAddress NominalRate = {
    kAudioDevicePropertyNominalSampleRate,
    kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyElementMain
};
static const AudioObjectPropertyAddress DeviceAlive = {
    kAudioDevicePropertyDeviceIsAlive,
    kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyElementMain
};
static const AudioObjectPropertyAddress BufferSize = {
    kAudioDevicePropertyBufferFrameSize,
    kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyElementMain
};

enum { PreferredBufferFrames = 128 };

static AudioDeviceID default_device(void) {
    AudioDeviceID device = kAudioObjectUnknown;
    UInt32 size = sizeof(device);
    AudioObjectGetPropertyData(kAudioObjectSystemObject, &DefaultOutput, 0, NULL, &size, &device);
    return device;
}

static uint32_t property_u32(AudioObjectID object, AudioObjectPropertySelector selector,
                             AudioObjectPropertyScope scope) {
    AudioObjectPropertyAddress address = {selector, scope, kAudioObjectPropertyElementMain};
    UInt32 value = 0;
    UInt32 size = sizeof(value);
    AudioObjectGetPropertyData(object, &address, 0, NULL, &size, &value);
    return value;
}

static uint32_t output_stream_latency(AudioDeviceID device) {
    const AudioObjectPropertyAddress address = {
        kAudioDevicePropertyStreams, kAudioDevicePropertyScopeOutput, kAudioObjectPropertyElementMain
    };
    UInt32 size = 0;
    if (AudioObjectGetPropertyDataSize(device, &address, 0, NULL, &size) != noErr || size == 0) {
        return 0;
    }
    AudioStreamID *streams = malloc(size);
    if (!streams) return 0;
    uint32_t latency = 0;
    if (AudioObjectGetPropertyData(device, &address, 0, NULL, &size, streams) == noErr) {
        for (UInt32 i = 0; i < size / sizeof(*streams); ++i) {
            const uint32_t frames = property_u32(streams[i], kAudioStreamPropertyLatency,
                                                  kAudioObjectPropertyScopeGlobal);
            latency = MAX(latency, frames);
        }
    }
    free(streams);
    return latency;
}

static uint64_t output_latency(AudioUnit unit, AudioDeviceID device) {
    Float64 unitSeconds = 0;
    UInt32 size = sizeof(unitSeconds);
    AudioUnitGetProperty(unit, kAudioUnitProperty_Latency, kAudioUnitScope_Global,
                         0, &unitSeconds, &size);
    if (!isfinite(unitSeconds) || unitSeconds < 0) unitSeconds = 0;
    Float64 rate = ENGINE_SAMPLE_RATE;
    size = sizeof(rate);
    AudioObjectGetPropertyData(device, &NominalRate, 0, NULL, &size, &rate);
    if (!isfinite(rate) || rate <= 0) rate = ENGINE_SAMPLE_RATE;
    uint64_t frames = property_u32(device, kAudioDevicePropertyLatency, kAudioDevicePropertyScopeOutput);
    frames += property_u32(device, kAudioDevicePropertySafetyOffset, kAudioDevicePropertyScopeOutput);
    frames += output_stream_latency(device);
    return (uint64_t)((unitSeconds + frames / rate) * 1e9);
}

// Asks for a short IO cycle, since new sound waits for the next one. The device
// default is usually 512 frames. This is this process's setting: CoreAudio runs
// the hardware at the smallest size any client asks for.
static uint32_t shorten_buffer(AudioDeviceID device) {
    const AudioObjectPropertyAddress limits = {
        kAudioDevicePropertyBufferFrameSizeRange, kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain
    };
    AudioValueRange range = {0, 0};
    UInt32 size = sizeof(range);
    if (AudioObjectGetPropertyData(device, &limits, 0, NULL, &size, &range) == noErr
        && range.mMaximum >= range.mMinimum && range.mMaximum > 0) {
        UInt32 frames = (UInt32)MIN(MAX((Float64)PreferredBufferFrames, range.mMinimum), range.mMaximum);
        // A refusal leaves the default, which still plays.
        AudioObjectSetPropertyData(device, &BufferSize, 0, NULL, sizeof(frames), &frames);
    }
    return property_u32(device, kAudioDevicePropertyBufferFrameSize, kAudioObjectPropertyScopeGlobal);
}

@implementation MacAudio {
    AudioUnit _unit;
    AudioDeviceID _device;
    uint32_t _bufferFrames;
    AudioObjectPropertyListenerBlock _changeListener;
    MacAudioContext _audio;
    BOOL _running;
    BOOL _silent;
}

- (instancetype)initWithApp:(const EngineApp *)app block:(uint32_t)block clock:(MacClock)clock {
    self = [super init];
    if (!self) return nil;
    _audio.mix = app->mix;
    _audio.user = app->audio;
    _audio.clock = clock;
    _audio.block = block;
    atomic_init(&_audio.frames, 0);
    atomic_init(&_audio.underruns, 0);
    if (!_audio.mix) return self;
    __weak MacAudio *weakSelf = self;
    _changeListener = ^(UInt32 count, const AudioObjectPropertyAddress *addresses) {
        MacAudio *audio = weakSelf;
        if (!audio) return;
        for (UInt32 i = 0; i < count; ++i) {
            // Our own buffer size request is reported here too.
            if (addresses[i].mSelector != kAudioDevicePropertyBufferFrameSize
                || property_u32(audio->_device, kAudioDevicePropertyBufferFrameSize,
                                kAudioObjectPropertyScopeGlobal) != audio->_bufferFrames) {
                audio->_needsRestart = YES;
            }
        }
    };
    AudioObjectAddPropertyListenerBlock(kAudioObjectSystemObject, &DefaultOutput,
                                        dispatch_get_main_queue(), _changeListener);
    return self;
}

- (BOOL)enableProfiling {
    if (!_audio.mix || _audio.profile) return YES;
    _audio.profile = calloc(1, sizeof(*_audio.profile));
    if (!_audio.profile) return NO;
    atomic_init(&_audio.profile->read, 0);
    atomic_init(&_audio.profile->write, 0);
    atomic_init(&_audio.profile->dropped, 0);
    return YES;
}

- (void)takeProfile:(EngineSample *)sample through:(uint64_t)timeNS {
    MacAudioProfile *profile = _audio.profile;
    if (!profile) return;
    uint64_t read = atomic_load_explicit(&profile->read, memory_order_relaxed);
    uint64_t write = atomic_load_explicit(&profile->write, memory_order_acquire);
    if (!sample) read = write;
    for (; read != write; ++read) {
        MacAudioEvent event = profile->events[read % AudioProfileSlots];
        if (event.endNS > timeNS) break;
        sample->audio_ns += event.durationNS;
        ++sample->audio_calls;
        sample->audio_max_ns = MAX(sample->audio_max_ns, event.durationNS);
        sample->audio_frames += event.frames;
    }
    atomic_store_explicit(&profile->read, read, memory_order_release);
}

- (BOOL)startRequiringDevice:(BOOL)requireDevice {
    if (!_audio.mix) return !requireDevice;
    if (_running) return YES;
    _silent = NO;
    _needsRestart = NO;
    _device = default_device();
    if (_device == kAudioObjectUnknown) {
        fprintf(stderr, "macOS Core Audio has no default output device\n");
        _silent = !requireDevice;
        return _silent;
    }
    _bufferFrames = shorten_buffer(_device);
    const AudioObjectPropertyAddress *properties[] = {&NominalRate, &DeviceAlive, &BufferSize};
    for (NSUInteger i = 0; i < sizeof(properties) / sizeof(*properties); ++i) {
        if (AudioObjectHasProperty(_device, properties[i])) {
            AudioObjectAddPropertyListenerBlock(_device, properties[i],
                                                dispatch_get_main_queue(), _changeListener);
        }
    }
    AudioComponentDescription desc = {
        kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput, kAudioUnitManufacturer_Apple, 0, 0
    };
    AudioComponent component = AudioComponentFindNext(NULL, &desc);
    OSStatus status = component ? AudioComponentInstanceNew(component, &_unit) : kAudio_ParamError;
    AudioStreamBasicDescription format = {
        .mSampleRate = ENGINE_SAMPLE_RATE,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = 2 * sizeof(float),
        .mFramesPerPacket = 1,
        .mBytesPerFrame = 2 * sizeof(float),
        .mChannelsPerFrame = 2,
        .mBitsPerChannel = 32
    };
    if (status == noErr) {
        status = AudioUnitSetProperty(_unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input,
                                      0, &format, sizeof(format));
    }
    if (status == noErr) {
        AURenderCallbackStruct callback = {mac_audio_render, &_audio};
        status = AudioUnitSetProperty(_unit, kAudioUnitProperty_SetRenderCallback,
                                      kAudioUnitScope_Input, 0, &callback, sizeof(callback));
    }
    if (status == noErr) status = AudioUnitInitialize(_unit);
    if (status == noErr) {
        _audio.latencyNS = output_latency(_unit, _device);
        _audio.hasSampleTime = NO;
        status = AudioOutputUnitStart(_unit);
    }
    if (status != noErr) {
        fprintf(stderr, "macOS Core Audio setup failed (%d)\n", (int)status);
        [self stop];
        _silent = !requireDevice;
        return _silent;
    }
    _running = YES;
    return YES;
}

- (void)mixSilentlyThrough:(uint64_t)timeNS {
    if (!_silent) return;
    // CoreAudio has already stopped. Advance the mixer on the owner thread
    // while its default-device listener waits for an output to return.
    const uint64_t catchUp = UINT64_C(100000000);
    if (!_audio.nextPlaybackNS || timeNS - MIN(timeNS, _audio.nextPlaybackNS) > catchUp)
        _audio.nextPlaybackNS = timeNS;
    float pcm[480 * 2] = {0};
    while (_audio.nextPlaybackNS <= timeNS) {
        uint64_t at = _audio.nextPlaybackNS;
        uint32_t frames = (uint32_t)MIN(_audio.block, MIN(480, 1 + (timeNS - at) * ENGINE_SAMPLE_RATE / 1000000000));
        uint64_t start = _audio.profile ? mac_now_ns(_audio.clock) : 0;
        _audio.mix(_audio.user, pcm, frames, at);
        if (_audio.profile) record_audio(_audio.profile, start, mac_now_ns(_audio.clock), frames);
        _audio.nextPlaybackNS += mac_samples_ns(frames);
        atomic_fetch_add_explicit(&_audio.frames, frames, memory_order_relaxed);
    }
}

- (void)stop {
    _silent = NO;
    if (_unit) {
        if (_running) AudioOutputUnitStop(_unit);
        AudioUnitUninitialize(_unit);
        AudioComponentInstanceDispose(_unit);
        _unit = NULL;
    }
    _running = NO;
    if (_device != kAudioObjectUnknown) {
        const AudioObjectPropertyAddress *properties[] = {&NominalRate, &DeviceAlive, &BufferSize};
        for (NSUInteger i = 0; i < sizeof(properties) / sizeof(*properties); ++i) {
            if (AudioObjectHasProperty(_device, properties[i])) {
                AudioObjectRemovePropertyListenerBlock(_device, properties[i],
                                                       dispatch_get_main_queue(), _changeListener);
            }
        }
        _device = kAudioObjectUnknown;
    }
}

- (uint64_t)framesMixed {
    return atomic_load_explicit(&_audio.frames, memory_order_relaxed);
}

- (uint64_t)underruns {
    return atomic_load_explicit(&_audio.underruns, memory_order_relaxed);
}

- (void)dealloc {
    [self stop];
    if (_audio.profile) {
        uint64_t dropped = atomic_load_explicit(&_audio.profile->dropped, memory_order_relaxed);
        if (dropped) fprintf(stderr, "macOS Core Audio missed %llu callback profile samples\n", dropped);
        free(_audio.profile);
    }
    if (_changeListener) {
        AudioObjectRemovePropertyListenerBlock(kAudioObjectSystemObject, &DefaultOutput,
                                               dispatch_get_main_queue(), _changeListener);
    }
}

@end
