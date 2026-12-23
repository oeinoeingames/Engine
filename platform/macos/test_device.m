// Optional on-device check. All output samples are zero. The test window is
// transparent and inactive. No system event taps or global key injection.
#import <AppKit/AppKit.h>
#include "engine_host.h"
#include <assert.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static uint64_t last_tick, presented, updates_only;
static uint32_t downs, ups, suspended, resumed;
static atomic_uint_fast64_t callbacks;
static uint8_t color[] = {17, 23, 31, 96};
static const EngineVertex triangle[] = {
    {.position = {-0.8f, -0.8f, 0.5f}, .normal = {0, 0, -1}, .roughness = 0.5f, .emission = {2, 1, 0}},
    {.position = { 0.8f, -0.8f, 0.5f}, .normal = {0, 0, -1}, .roughness = 0.5f, .emission = {2, 1, 0}},
    {.position = { 0,     0.8f, 0.5f}, .normal = {0, 0, -1}, .roughness = 0.5f, .emission = {2, 1, 0}},
};

static void post_key(NSWindow *window, unsigned short key, NSString *c, BOOL down) {
    NSEvent *event = [NSEvent keyEventWithType:down ? NSEventTypeKeyDown : NSEventTypeKeyUp
                                      location:NSZeroPoint modifierFlags:0
                                     timestamp:NSProcessInfo.processInfo.systemUptime
                                  windowNumber:window.windowNumber context:nil
                                    characters:c charactersIgnoringModifiers:c
                                     isARepeat:NO keyCode:key];
    [NSApp postEvent:event atStart:NO];
}
static void later(int ms, dispatch_block_t block) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, ms * NSEC_PER_MSEC),dispatch_get_main_queue(),block);
}
void engine_test_window(NSWindow *window) {
    later(100, ^{
        post_key(window, 36, @"\r", YES);
        post_key(window, 36, @"\r", NO);
        post_key(window, 2, @"d", YES);
    });
    later(250, ^{
        [NSNotificationCenter.defaultCenter postNotificationName:NSApplicationDidResignActiveNotification object:NSApp];
    });
    later(400, ^{
        [NSNotificationCenter.defaultCenter postNotificationName:NSApplicationDidBecomeActiveNotification object:NSApp];
    });
    later(600, ^{
        post_key(window, 48, @"\t", YES);
        post_key(window, 48, @"\t", NO);
    });
    later(1200, ^{ [window performClose:nil]; });
}
static int32_t update(void *ctx, uint64_t t, const EngineEvent *events, uint32_t n, uint32_t will_present, EngineFrame *frame) {
    assert(will_present <= 1);
    (void)ctx;
    assert(t >= last_tick);
    last_tick = t;
    for (uint32_t i=0; i<n; ++i) {
        const EngineEvent *e = &events[i];
        assert(e->time_ns <= t);
        if (e->action == ENGINE_QUIT) return 0;
        if (e->action == ENGINE_SUSPEND) ++suspended;
        if (e->action == ENGINE_RESUME) ++resumed;
        if (e->pressed) downs |= 1u << e->action;
        else ups |= 1u << e->action;
    }
    if (!will_present) { ++updates_only; return 1; }
    ++presented;
    frame->rgba = color;
    frame->width = frame->height = 1;
    frame->scene.vertices = triangle;
    frame->scene.vertex_count = 3;
    frame->scene.shadow_size = 128;
    frame->scene.eye[2] = -3;
    for (unsigned i = 0; i < 16; i += 5) {
        frame->scene.view_projection[i] = 1;
        frame->scene.light_view_projection[i] = 1;
    }
    return 1;
}
static void mix(void *context, float *output, uint32_t count, uint64_t time_ns) {
    (void)context;
    assert(count > 0 && count <= 128 && time_ns);
    memset(output, 0, 2*count*sizeof(*output));
    atomic_fetch_add_explicit(&callbacks,1,memory_order_relaxed);
}
int main(void) {
    alarm(10);
    EngineSample samples[300] = {0};
    EngineOptions options = {.width=192, .height=108, .title="Engine Device Test", .audio_frames=128, .offscreen=2,
                             .samples=samples, .sample_capacity=300, .split_passes=1, .hdr=ENGINE_HDR_AUTO};
    EngineApp app = {.abi=ENGINE_ABI,.size=sizeof(app),.update=update,.mix=mix};
    EngineStats stats;
    int32_t status = engine_host_run(&app,&options,&stats);
    const uint32_t keys = (1u<<ENGINE_LANE_0)|(1u<<ENGINE_CONFIRM)|(1u<<ENGINE_TOGGLE_STAGE);
    printf("macOS device status=%d frames=%llu audio_frames=%llu callbacks=%llu underruns=%llu "
           "down=%x up=%x suspend=%u resume=%u\n",status,stats.frames,stats.audio_frames,
           atomic_load(&callbacks),stats.underruns,downs,ups,suspended,resumed);
    uint64_t audioFrames = 0, audioCalls = 0, audioMax = 0;
    uint32_t measured = 0;
    for (uint32_t i = 0; i < stats.profile_count; ++i) {
        EngineSample *sample = &samples[i];
        audioFrames += sample->audio_frames;
        audioCalls += sample->audio_calls;
        if (sample->audio_max_ns > audioMax) audioMax = sample->audio_max_ns;
        if (sample->gpu_ns && sample->overlay_ns && sample->world_ns &&
            sample->shadow_ns && sample->present_ns && sample->draws == 3) ++measured;
        assert(sample->cpu_ns >= sample->update_ns + sample->upload_ns + sample->encode_ns + sample->present_ns);
    }
    printf("profile: %u rows, %u GPU/present measurements, %llu callback samples, %llu calls, max %llu ns, "
           "output mode %u current %.3f potential %.3f\n", stats.profile_count, measured,
           audioFrames, audioCalls, audioMax, stats.output_mode, stats.headroom, stats.potential_headroom);
    printf("host updates: %llu presented, %llu without drawable\n", presented, updates_only);
    if (presented != stats.frames || !updates_only) return 1;
    if (stats.profile_count != stats.frames || audioFrames != stats.audio_frames ||
        audioCalls != atomic_load(&callbacks) || !audioMax || !measured) return 1;
    if (stats.potential_headroom > 1 && stats.output_mode != ENGINE_OUTPUT_EDR) return 1;
    if (status != 0 || stats.frames < 2 || stats.audio_frames < 1024 || stats.input_drops ||
        stats.underruns || !atomic_load(&callbacks) || (downs&keys) != keys || (ups&keys) != keys ||
        !suspended || resumed!=suspended) return 1;
    return 0;
}
