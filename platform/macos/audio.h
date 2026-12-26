#ifndef ENGINE_MAC_AUDIO_H
#define ENGINE_MAC_AUDIO_H

#import <Foundation/Foundation.h>
#import <AudioToolbox/AudioToolbox.h>
#include "engine_host.h"
#include <mach/mach_time.h>
#include <stdatomic.h>

typedef struct MacClock {
    uint32_t numerator;
    uint32_t denominator;
} MacClock;

static inline MacClock mac_clock_create(void) {
    mach_timebase_info_data_t info;
    mach_timebase_info(&info);
    return (MacClock){info.numer, info.denom};
}

static inline uint64_t mac_clock_ns(MacClock clock, uint64_t ticks) {
    return (uint64_t)((__uint128_t)ticks * clock.numerator / clock.denominator);
}

static inline uint64_t mac_now_ns(MacClock clock) {
    return mac_clock_ns(clock, mach_absolute_time());
}

static inline uint64_t mac_samples_ns(uint64_t frames) {
    return (uint64_t)((__uint128_t)frames * 1000000000 / ENGINE_SAMPLE_RATE);
}

typedef struct MacAudioContext {
    void (*mix)(void *, float *, uint32_t, uint64_t);
    void *user;
    MacClock clock;
    uint64_t latencyNS;
    uint64_t nextPlaybackNS;
    uint32_t block;
    BOOL hasSampleTime;
    Float64 nextSampleTime;
    atomic_uint_fast64_t frames;
    atomic_uint_fast64_t underruns;
    struct MacAudioProfile *profile;
} MacAudioContext;

OSStatus mac_audio_render(void *user, AudioUnitRenderActionFlags *flags,
                          const AudioTimeStamp *timestamp, UInt32 bus, UInt32 frames,
                          AudioBufferList *buffers);

@interface MacAudio : NSObject
@property(nonatomic, readonly) uint64_t framesMixed;
@property(nonatomic, readonly) uint64_t underruns;
@property(nonatomic, readonly) BOOL needsRestart;
- (instancetype)initWithApp:(const EngineApp *)app block:(uint32_t)block clock:(MacClock)clock;
- (BOOL)enableProfiling;
- (void)takeProfile:(EngineSample *)sample through:(uint64_t)timeNS;
- (BOOL)startRequiringDevice:(BOOL)requireDevice;
- (void)mixSilentlyThrough:(uint64_t)timeNS;
- (void)stop;
@end

#endif
