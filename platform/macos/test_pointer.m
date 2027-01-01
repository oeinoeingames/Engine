// Live regression for the absolute cursor, buttons and wheel of a physical-input
// game. Mouse events go only to the probe window. The pointer is not moved.
#import <AppKit/AppKit.h>
#include "engine_host.h"
#include <assert.h>
#include <stdio.h>
#include <unistd.h>

static NSWindow *testWindow;
static uint32_t frames, checked;
static uint32_t lastPointer, lastWheel, wheels, pointers;

void engine_test_window(NSWindow *window) {
    testWindow = window;
    [window setContentSize:NSMakeSize(800, 700)]; // 16:9 leaves bars above and below
    // Prefer a Retina screen so points and pixels differ.
    NSScreen *sharpest = NSScreen.mainScreen;
    for (NSScreen *screen in NSScreen.screens)
        if (screen.backingScaleFactor > sharpest.backingScaleFactor) sharpest = screen;
    const NSRect visible = sharpest.visibleFrame;
    [window setFrameOrigin:NSMakePoint(NSMinX(visible) + 20, NSMinY(visible) + 20)];
}

// Stands in for events AppKit cannot synthesize for a window.
@interface FakeMouse : NSObject
@property NSEventType type;
@property NSWindow *window;
@property NSPoint locationInWindow;
@property NSInteger buttonNumber;
@property CGFloat scrollingDeltaX, scrollingDeltaY;
@property BOOL hasPreciseScrollingDeltas;
@end
@implementation FakeMouse
@end

static void fake(NSEventType type, NSInteger button, CGFloat x, CGFloat y, CGFloat dy, BOOL precise) {
    FakeMouse *event = [FakeMouse new];
    event.type = type;
    event.window = testWindow;
    event.locationInWindow = [testWindow.contentView convertPoint:NSMakePoint(x, y) toView:nil];
    event.buttonNumber = button;
    event.scrollingDeltaY = dy;
    event.hasPreciseScrollingDeltas = precise;
    dispatch_async(dispatch_get_main_queue(), ^{
        [(NSObject *)testWindow.delegate performSelectorOnMainThread:NSSelectorFromString(@"handleMouse:")
                                              withObject:event waitUntilDone:YES];
    });
}

static void click(CGFloat x, CGFloat y) { // through the real event monitor
    for (int down = 1; down >= 0; --down) {
        NSEvent *event = [NSEvent mouseEventWithType:down ? NSEventTypeLeftMouseDown : NSEventTypeLeftMouseUp
                                          location:[testWindow.contentView convertPoint:NSMakePoint(x, y) toView:nil]
                                     modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                                      windowNumber:testWindow.windowNumber context:nil eventNumber:1
                                        clickCount:1 pressure:down];
        [NSApp postEvent:event atStart:NO];
    }
}

// Each left press must follow the position it was made at.
static uint32_t expected[] = {0, 0x80008000, 0x40004000, UINT32_MAX, 0x80008000, 0x40004000};

static int32_t update(void *ctx, uint64_t now, const EngineEvent *events, uint32_t count,
                      uint32_t presenting, EngineFrame *frame) {
    (void)ctx;
    (void)now;
    frame->scene.clear_rgb[0] = 0.2f;
    static uint32_t buttons[3];
    for (uint32_t i = 0; i < count; ++i) {
        EngineEvent event = events[i];
        if (event.action == ENGINE_PHYSICAL_POINTER) {
            lastPointer = event.pressed;
            ++pointers;
        } else if (event.action == ENGINE_PHYSICAL_POINTER_LEFT) {
            lastPointer = UINT32_MAX;
            ++pointers;
        } else if (event.action == ENGINE_PHYSICAL_WHEEL) {
            lastWheel = event.pressed;
            ++wheels;
        } else if ((event.action & 0xffff0000u) == ENGINE_PHYSICAL_MOUSE && event.pressed) {
            uint32_t button = event.action & 0xff;
            assert(button < 3);
            ++buttons[button];
            if (button || checked >= sizeof(expected) / sizeof(*expected)) continue;
            if (checked) {
                printf("press %u at %08x (expected %08x)\n", checked, lastPointer, expected[checked]);
                assert(lastPointer == expected[checked]);
            }
            ++checked;
        }
    }
    const BOOL released = frames >= 8;
    engine_host_set_pointer_captured(!released);
    if (!presenting) return 1;
    engine_host_set_render_resolution(1920, 1080);
    switch (++frames) {
        case 3: // Captured, the default: buttons only.
            click(400, 350);
            fake(NSEventTypeScrollWheel, 0, 400, 350, -1, NO);
            break;
        case 8: assert(checked == 1 && !pointers && !wheels); break;
        case 12: click(400, 350); break;
        case 16: click(200, 462.5); break;
        case 20: fake(NSEventTypeScrollWheel, 0, 400, 350, -1, NO); break;
        case 23: assert(wheels == 1 && lastWheel == 120u << 16); break;
        case 24: fake(NSEventTypeScrollWheel, 0, 400, 350, 0.1, NO); break; // slow click, up
        case 27: assert(wheels == 2 && lastWheel == (uint32_t)(uint16_t)-120 << 16); break;
        case 28: fake(NSEventTypeScrollWheel, 0, 400, 350, -10, YES); break; // trackpad
        case 31: assert(wheels == 3 && lastWheel == 30u << 16); break;
        case 32: fake(NSEventTypeScrollWheel, 0, 400, 20, -1, NO); break; // letterbox
        case 35: assert(wheels == 3); break;
        case 36: click(400, 20); break; // letterbox
        case 40:
            fake(NSEventTypeRightMouseDown, 1, 400, 350, 0, NO);
            fake(NSEventTypeOtherMouseDown, 2, 400, 350, 0, NO);
            break;
        case 43:
            assert(buttons[1] == 1 && buttons[2] == 1);
            [testWindow setContentSize:NSMakeSize(960, 600)];
            break;
        case 50: click(480, 300); break;
        case 54: click(240, 435); break;
        case 60: assert(checked == sizeof(expected) / sizeof(*expected)); break;
        default: break;
    }
    return 1;
}

int main(void) {
    @autoreleasepool {
        alarm(30);
        EngineStats stats = {0};
        EngineOptions options = {
            .width = 800, .height = 700, .max_frames = 60, .title = "Pointer test",
            .keypad = ENGINE_KEYPAD_PHYSICAL
        };
        const EngineApp app = {.abi = ENGINE_ABI, .size = sizeof(app), .update = update};
        assert(engine_host_run_with_resolution(&app, &options, &stats, 1920, 1080) == 0);
        assert(stats.frames == 60 && checked == sizeof(expected) / sizeof(*expected));
        printf("backing scale %.0f: cursor, buttons and wheel map across letterbox and resize\n",
               testWindow.backingScaleFactor);
    }
    return 0;
}
