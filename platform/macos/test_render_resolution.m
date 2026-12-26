// Live Metal resolution and pointer regression. Post mouse events only to the
// probe window. No global event taps or pointer movement.
#import <AppKit/AppKit.h>
#import <ImageIO/ImageIO.h>
#include "engine_host.h"
#include <assert.h>
#include <stdio.h>
#include <unistd.h>

enum { Width = 480, Height = 400, Count = 9 };
static const uint32_t requests[Count][2] = {
    {960, 540}, {800, 0}, {1280, 720}, {1920, 1080}, {2560, 1440},
    {3840, 2160}, {0, 0}, {1280, 720}, {1280, 720}
};
static NSWindow *testWindow;
static NSSize nativePixels;
static uint32_t presented, downs, ups, resizeCount;
static uint32_t lastExtent;

void engine_test_window(NSWindow *window) {
    testWindow = window;
    const NSRect bounds = window.contentView.bounds;
    assert(NSWidth(bounds) == Width && NSHeight(bounds) == Height);
    nativePixels = [window.contentView convertSizeToBacking:bounds.size];
}

static void click(CGPoint point) {
    for (int down = 1; down >= 0; --down) {
        NSEvent *event = [NSEvent mouseEventWithType:down ? NSEventTypeLeftMouseDown : NSEventTypeLeftMouseUp
                                          location:[testWindow.contentView convertPoint:point toView:nil]
                                     modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                                      windowNumber:testWindow.windowNumber context:nil eventNumber:1
                                        clickCount:1 pressure:down];
        [NSApp postEvent:event atStart:NO];
    }
}

static int32_t update(void *ctx, uint64_t now, const EngineEvent *events, uint32_t count,
                      uint32_t presenting, EngineFrame *frame) {
    (void)ctx;
    (void)now;
    frame->scene.clear_rgb[0] = 0.5f;
    const uint32_t expected[] = {
        1280 | (720 << 16), 960 | (540 << 16), 1280 | (720 << 16),
        1920 | (1080 << 16), 2560 | (1440 << 16), Width | (Height << 16), 1280 | (720 << 16)
    };
    for (uint32_t i = 0; i < count; ++i) {
        EngineEvent event = events[i];
        if (event.action == ENGINE_UI_RESIZE) {
            assert(resizeCount < sizeof(expected) / sizeof(*expected));
            assert(event.pressed == expected[resizeCount++]);
            lastExtent = event.pressed;
        } else if (event.action == ENGINE_UI_DOWN || event.action == ENGINE_UI_UP) {
            assert((event.pressed & 0xffff) == 32768 && (event.pressed >> 16) == 32768);
            if (event.action == ENGINE_UI_DOWN) ++downs;
            else ++ups;
        }
    }
    if (!presenting) return 1;
    assert(testWindow && presented < Count);
    assert(NSEqualSizes(testWindow.contentView.bounds.size, NSMakeSize(Width, Height)));
    if (presented == 1) {
        assert(lastExtent == (960 | (540 << 16)));
        click(CGPointMake(Width / 2, 10));         // Letterbox bar.
        click(CGPointMake(Width / 2, Height / 2)); // Exact game center.
    }
    engine_host_set_render_resolution(requests[presented][0], requests[presented][1]);
    ++presented;
    return 1;
}

static int32_t virtual_update(void *ctx, uint64_t now, const EngineEvent *events, uint32_t count,
                              uint32_t presenting, EngineFrame *frame) {
    (void)ctx;
    (void)now;
    (void)events;
    (void)count;
    (void)presenting;
    (void)frame;
    engine_host_set_render_resolution(1920, 1080);
    return 1;
}

int main(int argc, char **argv) {
    @autoreleasepool {
        assert(argc == 2);
        alarm(20);
        EngineSample samples[Count] = {0};
        EngineStats stats = {0};
        EngineOptions options = {
            .width = Width, .height = Height, .max_frames = Count, .title = "Metal resolution test",
            .capture_path = argv[1], .samples = samples, .sample_capacity = Count, .ui = 1
        };
        const EngineApp app = {.abi = ENGINE_ABI, .size = sizeof(app), .update = update};
        assert(engine_host_run_with_resolution(&app, &options, &stats, 1280, 720) == 0);
        assert(stats.frames == Count && stats.profile_count == Count);
        assert(resizeCount == 7 && downs == 1 && ups == 1);
        const uint64_t nativeWidth = (uint64_t)nativePixels.width;
        const uint64_t nativeHeight = (uint64_t)nativePixels.height;
        const uint64_t expected[Count][2] = {
            {1280,720}, {960,540}, {960,540}, {1280,720}, {1920,1080},
            {2560,1440}, {3840,2160}, {nativeWidth,nativeHeight}, {1280,720}
        };
        for (uint32_t i = 0; i < Count; ++i) {
            assert(samples[i].render_width == expected[i][0] && samples[i].render_height == expected[i][1]);
            printf("frame %u rendered %llux%llu on unchanged %llux%llu drawable\n",
                   i, samples[i].render_width, samples[i].render_height, nativeWidth, nativeHeight);
        }
        NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:argv[1]]];
        CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
        assert(source);
        CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
        assert(image && CGImageGetWidth(image) == 1280 && CGImageGetHeight(image) == 720);
        CGImageRelease(image);
        CFRelease(source);
        puts("capture 1280x720; center mapped to midpoint, black bar clicks discarded");

        options = (EngineOptions){.width = 320, .height = 200, .max_frames = 1, .offscreen = 1,
                                  .samples = samples, .sample_capacity = 1};
        const EngineApp virtualApp = {.abi = ENGINE_ABI, .size = sizeof(virtualApp), .update = virtual_update};
        assert(engine_host_run_with_resolution(&virtualApp, &options, &stats, 3840, 2160) == 0);
        assert(samples[0].render_width == 320 && samples[0].render_height == 200);
        puts("virtual render ignores both resolution hooks and keeps 320x200");
    }
    return 0;
}
