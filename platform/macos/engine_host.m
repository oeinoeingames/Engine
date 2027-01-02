#import <AppKit/AppKit.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/CADisplayLink.h>
#import <GameController/GameController.h>
#import <IOKit/hidsystem/IOLLEvent.h>
#import "audio.h"
#import "renderer.h"
#include <mach/mach.h>
#include <malloc/malloc.h>
#include <math.h>
#include <stdatomic.h>
#include <stdio.h>

enum {
    DefaultAudioBlock = 128,
    OffscreenFPS = 60,
    OffscreenAudioFrames = ENGINE_SAMPLE_RATE / OffscreenFPS,
    HostArgumentError = -1,
    HostRenderError = -2,
    HostCaptureError = -3,
    HostWindowError = -4,
    HostAudioError = -5
};

_Static_assert(ENGINE_SAMPLE_RATE % OffscreenFPS == 0, "whole audio frames per offscreen frame");
_Static_assert(sizeof(EngineOptions) == 96 && sizeof(EngineStats) == 104 && sizeof(EngineSample) == 192,
               "native telemetry ABI layout");

void mac_timing_add(MacTiming *timing, uint64_t ns) {
    timing->samples[timing->total++ % MacTimingWindow] = ns;
}

static int compare_ns(const void *left, const void *right) {
    uint64_t a = *(const uint64_t *)left;
    uint64_t b = *(const uint64_t *)right;
    return (a > b) - (a < b);
}

void mac_timing_percentiles(MacTiming *timing, uint64_t *p95, uint64_t *p99) {
    size_t count = MIN(timing->total, (uint64_t)MacTimingWindow);
    if (!count) return;
    qsort(timing->samples, count, sizeof(*timing->samples), compare_ns);
    *p95 = timing->samples[(count * 95 + 99) / 100 - 1];
    *p99 = timing->samples[(count * 99 + 99) / 100 - 1];
}

static void sample_memory(EngineStats *stats, EngineSample *sample) {
    task_vm_info_data_t info;
    mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &count) == KERN_SUCCESS &&
        count >= TASK_VM_INFO_REV1_COUNT) {
        stats->peak_bytes = MAX(stats->peak_bytes, info.phys_footprint);
        if (sample) sample->process_bytes = info.phys_footprint;
    }
    if (sample) {
        malloc_statistics_t heap = {0};
        malloc_zone_statistics(NULL, &heap);
        sample->heap_bytes = heap.size_in_use;
    }
}

static void record_frame(EngineStats *stats, EngineSample *sample, MacTiming *cpu,
                         uint64_t wall, uint64_t *previous, uint64_t cpuNS,
                         uint64_t waitNS, uint64_t updateNS) {
    if (sample) {
        sample->start_ns = wall;
        sample->interval_ns = stats->frames ? wall - *previous : 0;
        sample->cpu_ns = cpuNS;
        sample->wait_ns = waitNS;
        sample->update_ns = updateNS;
    }
    *previous = wall;
    ++stats->frames;
    mac_timing_add(cpu, cpuNS);
    sample_memory(stats, sample);
}

// Use window points for consistent layout across Retina and 1x displays.
// Cap both axes together to limit allocation while preserving aspect ratio.
static uint32_t ui_extent(NSSize size) {
    if (size.width < 1 || size.height < 1) return 0;
    double scale = fmin(1, fmin(2560 / size.width, 1440 / size.height));
    uint32_t w = MAX(1, lround(size.width * scale));
    uint32_t h = MAX(1, lround(size.height * scale));
    return w | (h << 16);
}

static int32_t run_offscreen(const EngineApp *app, const EngineOptions *options, EngineStats *stats,
                             MacRenderer *renderer, MacTiming *cpu, MacClock clock,
                             NSString *png, NSString *pfm) {
    uint32_t block = options->audio_frames ?: DefaultAudioBlock;
    float pcm[OffscreenAudioFrames * 2];
    uint64_t previous = 0;
    BOOL hdr = options->hdr == ENGINE_HDR_ON;
    stats->output_mode = hdr ? ENGINE_OUTPUT_FLOAT : ENGINE_OUTPUT_SDR;
    stats->headroom = hdr ? (options->hdr_headroom > 0 ? fmaxf(options->hdr_headroom, 1) : 4) : 1;
    stats->potential_headroom = stats->headroom;
    while (options->max_frames == 0 || stats->frames < options->max_frames) {
        @autoreleasepool {
            uint64_t wall = mac_now_ns(clock);
            if (![renderer readyWaiting:YES options:options]) return HostRenderError;
            uint64_t start = mac_now_ns(clock);
            uint64_t startSample = stats->frames * OffscreenAudioFrames;
            EngineSample *sample = mac_sample(options, stats->frames);
            EngineFrame frame = {0};
            BOOL initial = options->ui && !stats->frames;
            EngineEvent resize = {0, ENGINE_UI_RESIZE, ui_extent(NSMakeSize(options->width, options->height))};
            int32_t result = app->update(app->game, mac_samples_ns(startSample), initial ? &resize : NULL,
                                         initial ? 1 : 0, 1, &frame);
            uint64_t updateNS = sample ? mac_now_ns(clock) - start : 0;
            if (result <= 0) return result;
            if (![renderer submitFrame:&frame drawable:nil width:options->width height:options->height
                            keepCapture:YES outputMode:stats->output_mode headroom:stats->headroom
                                 options:options index:stats->frames]) return HostRenderError;
            record_frame(stats, sample, cpu, wall, &previous, mac_now_ns(clock) - start,
                         start - wall, updateNS);
            if ((png || pfm) && options->capture_frame_plus_one == stats->frames) {
                if (![renderer writePNG:png pfm:pfm peak:&stats->peak_linear]) return HostCaptureError;
            }
            if (app->mix) {
                uint32_t frames = OffscreenAudioFrames;
                if (frame.end_sample_plus_one) {
                    uint64_t end = frame.end_sample_plus_one - 1;
                    frames = end <= startSample ? 0 : (uint32_t)MIN(end - startSample, OffscreenAudioFrames);
                }
                for (uint32_t i = 0; i < frames;) {
                    uint32_t count = MIN(block, frames - i);
                    uint64_t pos = startSample + i;
                    if (i && frame.next_event_sample == pos) {
                        result = app->update(app->game, mac_samples_ns(pos), NULL, 0, 0, &frame);
                        if (result <= 0) return result;
                    }
                    if (frame.next_event_sample > pos)
                        count = (uint32_t)MIN(count, frame.next_event_sample - pos);
                    uint64_t mixStart = sample ? mac_now_ns(clock) : 0;
                    app->mix(app->audio, pcm, count, mac_samples_ns(pos));
                    if (sample) {
                        uint64_t ns = mac_now_ns(clock) - mixStart;
                        sample->audio_ns += ns;
                        ++sample->audio_calls;
                        sample->audio_max_ns = MAX(sample->audio_max_ns, ns);
                        sample->audio_frames += count;
                    }
                    stats->audio_frames += count;
                    i += count;
                }
            }
        }
    }
    return 0;
}

@interface MacGameView : NSView
@property(nonatomic) BOOL pointerReleased;
@property(nonatomic) NSSize requestedRenderSize;
@property(nonatomic) NSSize renderSize;
- (NSRect)gameContentRect;
- (void)setGameCursorStyle:(uint32_t)style;
@end
@implementation MacGameView {
    NSCursor *_gameCursor;
    NSCursor *_transparentCursor;
    uint32_t _cursorStyle;
}

- (CALayer *)makeBackingLayer { return [CAMetalLayer layer]; }

- (void)setRenderSize:(NSSize)size {
    _renderSize = size;
    [self.window invalidateCursorRectsForView:self];
}

- (NSRect)gameContentRect {
    if (!_renderSize.width) return self.bounds;
    NSRect backing = [self convertRectToBacking:self.bounds];
    uint32_t width = (uint32_t)round(NSWidth(backing));
    uint32_t height = (uint32_t)round(NSHeight(backing));
    EngineRenderViewport viewport = engine_host_render_viewport(
        width, height, (uint32_t)_renderSize.width, (uint32_t)_renderSize.height);
    // AppKit view points are bottom-up. The drawable viewport is top-down.
    return [self convertRectFromBacking:NSMakeRect(
        NSMinX(backing) + viewport.x, NSMinY(backing) + height - viewport.y - viewport.height,
        viewport.width, viewport.height)];
}

- (void)resetCursorRects {
    [super resetCursorRects];
    NSRect rect = NSIntersectionRect(self.visibleRect, self.gameContentRect);
    if (_gameCursor && !NSIsEmptyRect(rect)) [self addCursorRect:rect cursor:_gameCursor];
}

- (void)setGameCursorStyle:(uint32_t)style {
    if (style > ENGINE_CURSOR_HIDDEN || (_gameCursor && _cursorStyle == style)) return;
    _cursorStyle = style;
    switch (style) {
        case ENGINE_CURSOR_HAND: _gameCursor = NSCursor.pointingHandCursor; break;
        case ENGINE_CURSOR_IBEAM: _gameCursor = NSCursor.IBeamCursor; break;
        case ENGINE_CURSOR_CROSSHAIR: _gameCursor = NSCursor.crosshairCursor; break;
        case ENGINE_CURSOR_RESIZE_HORIZONTAL:
            if (@available(macOS 15.0, *)) _gameCursor = NSCursor.columnResizeCursor;
            else _gameCursor = NSCursor.resizeLeftRightCursor;
            break;
        case ENGINE_CURSOR_RESIZE_VERTICAL:
            if (@available(macOS 15.0, *)) _gameCursor = NSCursor.rowResizeCursor;
            else _gameCursor = NSCursor.resizeUpDownCursor;
            break;
        case ENGINE_CURSOR_HIDDEN:
            // A transparent cursor stays inside AppKit's cursor rectangle.
            // The mouse-look capture independently owns its hide/unhide pair.
            if (!_transparentCursor) {
                NSImage *image = [NSImage imageWithSize:NSMakeSize(16, 16) flipped:NO
                                        drawingHandler:^BOOL(NSRect rect) { (void)rect; return YES; }];
                _transparentCursor = [[NSCursor alloc] initWithImage:image hotSpot:NSZeroPoint];
            }
            _gameCursor = _transparentCursor;
            break;
        default: _gameCursor = NSCursor.arrowCursor; break;
    }
    [self.window invalidateCursorRectsForView:self];
}
@end

// Main-thread only, and set only while an interactive game update is running.
static __weak MacGameView *cursorUpdateView;

// The view being updated, for display queries (also set in device tests).
static __weak MacGameView *displayView;

void engine_host_window_pixels(uint32_t *width, uint32_t *height) {
    MacGameView *view = NSThread.isMainThread ? displayView : nil;
    NSSize size = view ? [view convertSizeToBacking:view.bounds.size] : NSZeroSize;
    *width = (uint32_t)round(size.width);
    *height = (uint32_t)round(size.height);
}

uint32_t engine_host_display_modes(uint32_t *pairs, uint32_t capacity) {
    MacGameView *view = NSThread.isMainThread ? displayView : nil;
    NSScreen *screen = view.window.screen ?: (view ? NSScreen.mainScreen : nil);
    if (!screen || !pairs || !capacity) return 0;
    CGDirectDisplayID display = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    NSDictionary *all = @{(__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes: @YES};
    CFArrayRef modes = CGDisplayCopyAllDisplayModes(display, (__bridge CFDictionaryRef)all);
    if (!modes) return 0;
    const uint32_t panelMode = 0x02000000; // kDisplayModeNativeFlag
    size_t nativeW = 0, nativeH = 0;
    BOOL flagged = NO;
    uint32_t count = 1;
    for (CFIndex i = 0; i < CFArrayGetCount(modes); ++i) {
        CGDisplayModeRef mode = (CGDisplayModeRef)CFArrayGetValueAtIndex(modes, i);
        size_t w = CGDisplayModeGetPixelWidth(mode), h = CGDisplayModeGetPixelHeight(mode);
        BOOL panel = (CGDisplayModeGetIOFlags(mode) & panelMode) != 0;
        if ((panel && !flagged) || (panel == flagged && w * h > nativeW * nativeH)) {
            nativeW = w;
            nativeH = h;
            flagged = panel;
        }
        BOOL seen = NO;
        for (uint32_t k = 1; k < count && !seen; ++k) seen = pairs[2 * k] == w && pairs[2 * k + 1] == h;
        if (!seen && count < capacity) {
            pairs[2 * count] = (uint32_t)w;
            pairs[2 * count + 1] = (uint32_t)h;
            ++count;
        }
    }
    CFRelease(modes);
    if (!nativeW) return 0;
    pairs[0] = (uint32_t)nativeW;
    pairs[1] = (uint32_t)nativeH;
    return count;
}

void engine_host_set_cursor(uint32_t cursor) {
    if (NSThread.isMainThread) [cursorUpdateView setGameCursorStyle:cursor];
}

void engine_host_set_pointer_captured(uint32_t captured) {
    if (NSThread.isMainThread) cursorUpdateView.pointerReleased = !captured;
}

void engine_host_set_render_resolution(uint32_t width, uint32_t height) {
    if (NSThread.isMainThread && engine_host_render_resolution_valid(width, height))
        cursorUpdateView.requestedRenderSize = NSMakeSize(width, height);
}

@interface MacSession : NSObject <NSWindowDelegate, NSApplicationDelegate>
@property(nonatomic) NSSize initialRenderSize;
- (instancetype)initWithApp:(const EngineApp *)app options:(const EngineOptions *)options
                      stats:(EngineStats *)stats renderer:(MacRenderer *)renderer
                     timing:(MacTiming *)cpu clock:(MacClock)clock capture:(BOOL)capture;
- (int32_t)run;
- (void)displayTick;
- (void)legacyTick;
@end

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static CVReturn legacy_display_tick(CVDisplayLinkRef link, const CVTimeStamp *now,
                                    const CVTimeStamp *output, CVOptionFlags flags,
                                    CVOptionFlags *outputFlags, void *user) {
    (void)link;
    (void)now;
    (void)output;
    (void)flags;
    (void)outputFlags;
    [(__bridge MacSession *)user legacyTick];
    return kCVReturnSuccess;
}
#pragma clang diagnostic pop

@implementation MacSession {
    const EngineApp *_app;
    const EngineOptions *_options;
    EngineStats *_stats;
    MacRenderer *_renderer;
    MacTiming *_cpu;
    MacClock _clock;
    MacAudio *_audio;
    NSWindow *_window;
    MacGameView *_view;
    CAMetalLayer *_layer;
    id _displayLink;
    CVDisplayLinkRef _legacyDisplayLink;
    atomic_bool _legacyPending;
    id _inputMonitor;
    NSMutableArray *_workspaceObservers;
    NSMutableArray *_applicationObservers;
    EngineEvent _events[ENGINE_MAX_INPUTS];
    uint32_t _eventCount;
    uint32_t _keysHeld;
    uint32_t _uiExtent;
    uint32_t _padHeld;
    uint32_t _legacyPadHeld;
    BOOL _physicalKeys[256];
    BOOL _physicalMouse[3];
    double _wheelRest[2]; // trackpad fractions of a wheel unit
    uint64_t _pointerSent; // 0 not reported, 1 outside the picture, else packed position + 2
    GCController *_physicalControllers[ENGINE_PHYSICAL_PAD_COUNT];
    uint32_t _physicalPadButtons[ENGINE_PHYSICAL_PAD_COUNT];
    int16_t _physicalPadAxes[ENGINE_PHYSICAL_PAD_COUNT][ENGINE_PAD_AXIS_COUNT];
    BOOL _captured;
    BOOL _mouseInside;
    BOOL _mouseDown;
    BOOL _hasCapture;
    BOOL _finishing;
    BOOL _quitRequested;
    BOOL _sleeping;
    BOOL _inBackground;
    BOOL _minimized;
    BOOL _suspended;
    BOOL _startAudio;
    BOOL _outputConfigured;
    uint64_t _previousFrameStart;
    int32_t _result;
}

- (instancetype)initWithApp:(const EngineApp *)app options:(const EngineOptions *)options
                      stats:(EngineStats *)stats renderer:(MacRenderer *)renderer
                     timing:(MacTiming *)cpu clock:(MacClock)clock capture:(BOOL)capture {
    self = [super init];
    if (!self) return nil;
    _app = app;
    _options = options;
    _stats = stats;
    _renderer = renderer;
    _cpu = cpu;
    _clock = clock;
    _hasCapture = capture;
    _startAudio = YES;
    _audio = [[MacAudio alloc] initWithApp:app block:options->audio_frames ?: DefaultAudioBlock
                                   clock:clock];
    atomic_init(&_legacyPending, false);
    return self;
}

static int key_action(unsigned short code) {
    switch (code) {
        case 2: return ENGINE_LANE_0;  // D
        case 3: return ENGINE_LANE_1;  // F
        case 38: return ENGINE_LANE_2; // J
        case 40: return ENGINE_LANE_3; // K
        case 36:                      // Return
        case 76: return ENGINE_CONFIRM;
        case 53: return ENGINE_BACK;  // Escape
        case 49: return ENGINE_PAUSE; // Space
        case 48: return ENGINE_TOGGLE_STAGE;
        case 13: return ENGINE_TOGGLE_WALL;
        default: return -1;
    }
}

// Physical positions, so the active input source (e.g. Korean) does not matter.
// ,/kl;/iop/890 stands in for 0/123/456/789 on keyboards without a keypad.
static int keypad_action(unsigned short code) {
    static const unsigned char laptop[] = {43, 40, 37, 41, 34, 31, 35, 28, 25, 29};
    static const unsigned char keypad[] = {82, 83, 84, 85, 86, 87, 88, 89, 91, 92};
    for (int i = 0; i < 10; ++i)
        if (code == laptop[i] || code == keypad[i]) return ENGINE_DIGIT_0 + i;
    switch (code) {
        case 13: return ENGINE_MOVE_UP;    // W
        case 0: return ENGINE_MOVE_LEFT;   // A
        case 1: return ENGINE_MOVE_DOWN;   // S
        case 2: return ENGINE_MOVE_RIGHT;  // D
        case 12: return ENGINE_TURN_LEFT;  // Q
        case 14: return ENGINE_TURN_RIGHT; // E
        case 3:                            // F
        case 50: return ENGINE_TOGGLE_WALL; // ~ (left of 1)
        case 38: return -1;                // No lane keys in this mode.
        default: return key_action(code);
    }
}

- (BOOL)pushAction:(uint32_t)action pressed:(uint32_t)pressed time:(uint64_t)time {
    // Coalesce consecutive motion, preserving all button transitions.
    if (_eventCount && (action == ENGINE_UI_MOVE || action == ENGINE_PHYSICAL_POINTER) && _events[_eventCount - 1].action == action &&
        _events[_eventCount - 1].time_ns <= time) {
        _events[_eventCount - 1] = (EngineEvent){time, action, pressed};
        return YES;
    }
    // Leave space for releases and lifecycle events when a burst fills the input queue.
    uint32_t kind = action & 0xffff0000u;
    if (_eventCount >= ENGINE_MAX_INPUTS - 12 && action != ENGINE_QUIT &&
        action != ENGINE_SUSPEND && action != ENGINE_RESUME &&
        action != ENGINE_UI_UP && action != ENGINE_UI_CANCEL &&
        kind != ENGINE_PHYSICAL_DISCONNECTED && action != ENGINE_PHYSICAL_RESET && pressed) {
        ++_stats->input_drops;
        return NO;
    }
    if (_eventCount == ENGINE_MAX_INPUTS) {
        memmove(_events, _events + 1, (--_eventCount) * sizeof(*_events));
        ++_stats->input_drops;
    }
    uint32_t index = _eventCount++;
    while (index && _events[index - 1].time_ns > time) {
        _events[index] = _events[index - 1];
        --index;
    }
    _events[index] = (EngineEvent){time, action, pressed};
    return YES;
}

- (void)clearPhysicalState {
    memset(_physicalKeys, 0, sizeof(_physicalKeys));
    memset(_physicalMouse, 0, sizeof(_physicalMouse));
    for (unsigned i = 0; i < ENGINE_PHYSICAL_PAD_COUNT; ++i) _physicalControllers[i] = nil;
    memset(_physicalPadButtons, 0, sizeof(_physicalPadButtons));
    memset(_physicalPadAxes, 0, sizeof(_physicalPadAxes));
    _legacyPadHeld = 0;
    _pointerSent = 0;
}

- (void)releaseKeysAt:(uint64_t)time {
    for (uint32_t action = 0; action <= ENGINE_TURN_RIGHT; ++action) {
        if (_keysHeld & (1u << action)) [self pushAction:action pressed:0 time:time];
    }
    _keysHeld = 0;
}

- (void)cancelMouse {
    if (!_mouseInside && !_mouseDown) return;
    [self pushAction:ENGINE_UI_CANCEL pressed:0 time:mac_now_ns(_clock)];
    _mouseInside = _mouseDown = NO;
}

- (void)mouseExited:(NSEvent *)event {
    (void)event;
    [self cancelMouse];
}

- (void)sendExtent {
    NSSize size = _view.renderSize;
    uint32_t extent = ui_extent(size.width ? size : _view.bounds.size);
    if (extent && extent != _uiExtent &&
        [self pushAction:ENGINE_UI_RESIZE pressed:extent time:mac_now_ns(_clock)]) {
        _uiExtent = extent;
    }
}

// The window server keeps the pointer still while it is captured, so always
// restore it before the app stops receiving frames.
- (void)capturePointer:(BOOL)capture {
    if (_captured == capture) return;
    _captured = capture;
    if (capture) {
        [self cancelMouse];
        NSRect rect = [_window convertRectToScreen:[_view convertRect:_view.bounds toView:nil]];
        NSScreen *primary = NSScreen.screens.firstObject;
        if (primary && !NSPointInRect(NSEvent.mouseLocation, rect)) {
            CGWarpMouseCursorPosition(CGPointMake(NSMidX(rect), NSMaxY(primary.frame) - NSMidY(rect)));
        }
    }
    CGAssociateMouseAndMouseCursorPosition(!capture);
    if (capture) [NSCursor hide];
    else [NSCursor unhide];
}

- (void)updatePointerCapture {
    [self capturePointer:(_options->keypad & ENGINE_KEYPAD_LOOK) && _options->ui &&
                         !_options->offscreen && !_suspended && !_quitRequested &&
                         !_view.pointerReleased && NSApp.isActive && _window.isKeyWindow];
}

- (void)pushLook:(NSEvent *)event {
    int x = (int)lround(event.deltaX), y = (int)lround(event.deltaY);
    if (_eventCount && _events[_eventCount - 1].action == ENGINE_UI_LOOK) {
        uint32_t last = _events[--_eventCount].pressed;
        x += (int16_t)last;
        y += (int16_t)(last >> 16);
    }
    x = MAX(-32767, MIN(32767, x));
    y = MAX(-32767, MIN(32767, y));
    [self pushAction:ENGINE_UI_LOOK pressed:(uint16_t)x | ((uint32_t)(uint16_t)y << 16) time:mac_now_ns(_clock)];
}

// The absolute cursor, for a physical-input game that released pointer capture.
- (void)trackPointer:(NSPoint)location {
    if (!(_options->keypad & ENGINE_KEYPAD_PHYSICAL)) return;
    if (!_view.pointerReleased || _suspended) {
        _pointerSent = 0; // report again on the next release
        return;
    }
    NSPoint p = [_view convertPoint:location fromView:nil];
    NSRect content = _view.gameContentRect;
    uint64_t next = 1;
    if (NSPointInRect(p, content)) {
        // Round up so the game's own scaling lands on the pixel under the cursor.
        uint32_t x = MIN(65535, ceil((p.x - NSMinX(content)) * 65535 / NSWidth(content)));
        uint32_t y = MIN(65535, ceil((NSMaxY(content) - p.y) * 65535 / NSHeight(content)));
        next = (uint64_t)(x | (y << 16)) + 2;
    }
    if (next == _pointerSent) return;
    BOOL outside = next == 1;
    if ([self pushAction:outside ? ENGINE_PHYSICAL_POINTER_LEFT : ENGINE_PHYSICAL_POINTER
                 pressed:outside ? 0 : (uint32_t)(next - 2) time:mac_now_ns(_clock)]) {
        _pointerSent = next;
    }
}

// 120 units a notch, positive right and down.
- (void)pushWheel:(NSEvent *)event {
    // The wheel belongs to whatever the cursor is over.
    [self trackPointer:event.locationInWindow];
    if (_pointerSent < 2) return; // captured or outside the picture
    double delta[2] = {-event.scrollingDeltaX, -event.scrollingDeltaY};
    int32_t units[2];
    for (int i = 0; i < 2; ++i) {
        if (event.hasPreciseScrollingDeltas) {
            // Trackpad points: 40 make a notch.
            _wheelRest[i] += delta[i] * 3;
            double whole = trunc(_wheelRest[i]);
            _wheelRest[i] -= whole;
            units[i] = (int32_t)MAX(-32767, MIN(32767, whole));
        } else {
            // Wheel lines can be fractional for a slow click. Keep every click whole.
            double lines = delta[i] == 0 ? 0 : copysign(MAX(1, round(fabs(delta[i]))), delta[i]);
            units[i] = (int32_t)MAX(-32760, MIN(32760, lines * 120));
        }
    }
    if (_eventCount && _events[_eventCount - 1].action == ENGINE_PHYSICAL_WHEEL) {
        uint32_t last = _events[--_eventCount].pressed;
        units[0] = MAX(-32767, MIN(32767, units[0] + (int16_t)last));
        units[1] = MAX(-32767, MIN(32767, units[1] + (int16_t)(last >> 16)));
    }
    if (!units[0] && !units[1]) return;
    [self pushAction:ENGINE_PHYSICAL_WHEEL
             pressed:(uint16_t)units[0] | ((uint32_t)(uint16_t)units[1] << 16)
                time:mac_now_ns(_clock)];
}

- (void)handleMouse:(NSEvent *)event {
    if ((_options->keypad & ENGINE_KEYPAD_PHYSICAL) && !_suspended && event.window == _window &&
        _window.isKeyWindow) {
        NSEventType type = event.type;
        BOOL down = type == NSEventTypeLeftMouseDown || type == NSEventTypeRightMouseDown ||
                    type == NSEventTypeOtherMouseDown;
        BOOL up = type == NSEventTypeLeftMouseUp || type == NSEventTypeRightMouseUp ||
                  type == NSEventTypeOtherMouseUp;
        if (type == NSEventTypeScrollWheel) {
            [self pushWheel:event];
            return;
        }
        // The click's own position precedes its button.
        if (down || up) [self trackPointer:event.locationInWindow];
        if ((down || up) && event.buttonNumber >= 0 && event.buttonNumber < 3 &&
            down != _physicalMouse[event.buttonNumber] &&
            [self pushAction:ENGINE_PHYSICAL_MOUSE | (uint32_t)event.buttonNumber
                      pressed:down time:mac_now_ns(_clock)]) {
            _physicalMouse[event.buttonNumber] = down;
        }
    }

    if (event.type == NSEventTypeScrollWheel) return;

    if ((_options->keypad & ENGINE_KEYPAD_LOOK) && (_captured || _options->offscreen == 2)) {
        // A captured pointer has no useful window position.
        BOOL motion = event.type == NSEventTypeMouseMoved || event.type == NSEventTypeLeftMouseDragged;
        if (motion && !_suspended) [self pushLook:event];
        return;
    }
    if (_suspended || event.window != _window || !_options->ui ||
        event.type == NSEventTypeRightMouseDown || event.type == NSEventTypeRightMouseUp ||
        event.type == NSEventTypeOtherMouseDown || event.type == NSEventTypeOtherMouseUp) return;
    NSPoint p = [_view convertPoint:event.locationInWindow fromView:nil];
    NSRect bounds = _view.gameContentRect;
    if (!NSPointInRect(p, bounds)) {
        [self cancelMouse];
        return;
    }
    if ((event.type == NSEventTypeLeftMouseUp || event.type == NSEventTypeLeftMouseDragged) &&
        !_mouseDown) return;
    [self sendExtent];
    _mouseInside = YES;
    uint32_t x = lround((p.x - NSMinX(bounds)) * 65535 / NSWidth(bounds));
    uint32_t y = lround((NSMaxY(bounds) - p.y) * 65535 / NSHeight(bounds));
    uint32_t action = event.type == NSEventTypeLeftMouseDown ? ENGINE_UI_DOWN :
                      event.type == NSEventTypeLeftMouseUp ? ENGINE_UI_UP : ENGINE_UI_MOVE;
    if ([self pushAction:action pressed:(x | (y << 16)) time:mac_now_ns(_clock)] &&
        action != ENGINE_UI_MOVE) _mouseDown = action == ENGINE_UI_DOWN;
}

- (void)pollPhysicalControllers:(NSArray<GCController *> *)controllers time:(uint64_t)time {
    for (uint32_t i = 0; i < ENGINE_PHYSICAL_PAD_COUNT; ++i) {
        GCController *controller = _physicalControllers[i];
        if (!controller || [controllers containsObject:controller]) continue;
        uint32_t id = (i + 2) << 8;
        if ([self pushAction:ENGINE_PHYSICAL_DISCONNECTED | id pressed:0 time:time]) {
            _physicalControllers[i] = nil;
            _physicalPadButtons[i] = 0;
            memset(_physicalPadAxes[i], 0, sizeof(_physicalPadAxes[i]));
        }
    }
    for (GCController *controller in controllers) {
        GCExtendedGamepad *pad = controller.extendedGamepad;
        GCMicroGamepad *micro = pad ? nil : controller.microGamepad;
        if (!pad && !micro) continue;
        uint32_t slot = ENGINE_PHYSICAL_PAD_COUNT;
        for (uint32_t i = 0; i < ENGINE_PHYSICAL_PAD_COUNT; ++i) {
            if (_physicalControllers[i] == controller) {
                slot = i;
                break;
            }
            if (!_physicalControllers[i] && slot == ENGINE_PHYSICAL_PAD_COUNT) slot = i;
        }
        if (slot == ENGINE_PHYSICAL_PAD_COUNT) continue;
        uint32_t id = (slot + 2) << 8;
        if (!_physicalControllers[slot]) {
            if (![self pushAction:ENGINE_PHYSICAL_CONNECTED | id pressed:1 time:time]) continue;
            _physicalControllers[slot] = controller;
        }
        GCControllerDirectionPad *dpad = pad ? pad.dpad : micro.dpad;
        BOOL buttons[ENGINE_PAD_BUTTON_COUNT] = {
            [ENGINE_PAD_SOUTH] = pad.buttonA.isPressed || micro.buttonA.isPressed,
            [ENGINE_PAD_EAST] = pad.buttonB.isPressed,
            [ENGINE_PAD_WEST] = pad.buttonX.isPressed || micro.buttonX.isPressed,
            [ENGINE_PAD_NORTH] = pad.buttonY.isPressed,
            [ENGINE_PAD_LEFT_SHOULDER] = pad.leftShoulder.isPressed,
            [ENGINE_PAD_RIGHT_SHOULDER] = pad.rightShoulder.isPressed,
            [ENGINE_PAD_UP] = dpad.up.isPressed,
            [ENGINE_PAD_DOWN] = dpad.down.isPressed,
            [ENGINE_PAD_LEFT] = dpad.left.isPressed,
            [ENGINE_PAD_RIGHT] = dpad.right.isPressed
        };
        if (@available(macOS 10.14.1, *)) {
            buttons[ENGINE_PAD_LEFT_STICK] = pad.leftThumbstickButton.isPressed;
            buttons[ENGINE_PAD_RIGHT_STICK] = pad.rightThumbstickButton.isPressed;
        }
        if (@available(macOS 10.15, *)) {
            buttons[ENGINE_PAD_BACK] = pad.buttonOptions.isPressed;
            buttons[ENGINE_PAD_START] = pad.buttonMenu.isPressed;
        }
        for (uint32_t i = 0; i < ENGINE_PAD_BUTTON_COUNT; ++i) {
            uint32_t bit = 1u << i;
            if (buttons[i] != ((_physicalPadButtons[slot] & bit) != 0) &&
                [self pushAction:ENGINE_PHYSICAL_PAD_BUTTON | id | i pressed:buttons[i] time:time])
                _physicalPadButtons[slot] ^= bit;
        }
        float axes[ENGINE_PAD_AXIS_COUNT] = {
            pad.leftThumbstick.xAxis.value, pad.leftThumbstick.yAxis.value,
            pad.rightThumbstick.xAxis.value, pad.rightThumbstick.yAxis.value,
            pad.leftTrigger.value, pad.rightTrigger.value
        };
        for (uint32_t i = 0; i < ENGINE_PAD_AXIS_COUNT; ++i) {
            int16_t value = (int16_t)lroundf(fmaxf(-1, fminf(1, axes[i])) * INT16_MAX);
            if (value != _physicalPadAxes[slot][i] &&
                [self pushAction:ENGINE_PHYSICAL_PAD_AXIS | id | i pressed:(uint16_t)value time:time])
                _physicalPadAxes[slot][i] = value;
        }
    }
}

// Poll on the owner thread so disconnect, draw and input never race.
// The D-pad takes priority over the stick and a diagonal selects one axis.
- (void)pollGamepads {
    static const uint32_t actions[] = {
        ENGINE_UI_LEFT, ENGINE_UI_RIGHT, ENGINE_UI_UPWARD, ENGINE_UI_DOWNWARD, ENGINE_UI_ACTIVATE
    };
    NSArray<GCController *> *controllers = GCController.controllers;
    if ((_options->keypad & ENGINE_KEYPAD_PHYSICAL) && !_options->offscreen && _window.isKeyWindow)
        [self pollPhysicalControllers:controllers time:mac_now_ns(_clock)];
    if (!_options->ui) {
        if (_options->keypad || _options->offscreen || _suspended || !_window.isKeyWindow) return;
        uint32_t held = 0;
        for (GCController *controller in controllers) {
            GCExtendedGamepad *pad = controller.extendedGamepad;
            if (!pad) continue;
            if (pad.buttonX.isPressed) held |= 1u << ENGINE_LANE_0;
            if (pad.buttonA.isPressed) held |= 1u << ENGINE_LANE_1;
            if (pad.buttonB.isPressed) held |= 1u << ENGINE_LANE_2;
            if (pad.buttonY.isPressed) held |= 1u << ENGINE_LANE_3;
            if (pad.buttonMenu.isPressed) held |= 1u << ENGINE_CONFIRM;
            if (pad.buttonOptions.isPressed) held |= 1u << ENGINE_BACK;
            if (pad.leftShoulder.isPressed) held |= 1u << ENGINE_PAUSE;
            if (pad.rightShoulder.isPressed) held |= 1u << ENGINE_TOGGLE_STAGE;
            if (pad.leftTrigger.value >= 0.5f) held |= 1u << ENGINE_TOGGLE_WALL;
        }
        uint64_t now = mac_now_ns(_clock);
        for (uint32_t action = ENGINE_LANE_0; action <= ENGINE_TOGGLE_WALL; ++action) {
            uint32_t mask = 1u << action;
            if (((held ^ _legacyPadHeld) & mask) &&
                [self pushAction:action pressed:(held & mask) != 0 time:now])
                _legacyPadHeld ^= mask;
        }
        return;
    }
    uint32_t held = 0;
    for (GCController *controller in controllers) {
        GCExtendedGamepad *pad = controller.extendedGamepad;
        GCMicroGamepad *micro = pad ? nil : controller.microGamepad;
        GCControllerDirectionPad *dpad = pad ? pad.dpad : micro.dpad;
        float x = dpad.xAxis.value, y = dpad.yAxis.value;
        if (fabsf(x) < 0.5f && fabsf(y) < 0.5f) {
            x = pad.leftThumbstick.xAxis.value;
            y = pad.leftThumbstick.yAxis.value;
        }
        if (fmaxf(fabsf(x), fabsf(y)) >= 0.5f) {
            unsigned dir = fabsf(x) >= fabsf(y) ? (x < 0 ? 0 : 1) : (y > 0 ? 2 : 3);
            held |= 1u << dir;
        }
        if (pad.buttonA.isPressed || micro.buttonA.isPressed) held |= 1u << 4;
    }
    for (unsigned i = 0; i < sizeof(actions) / sizeof(*actions); ++i) {
        if (held & ~_padHeld & (1u << i))
            [self pushAction:actions[i] pressed:1 time:mac_now_ns(_clock)];
    }
    _padHeld = held;
}

/* AppKit virtual key codes identify positions independently of the layout. */
static uint8_t physical_key(unsigned short code) {
    static const uint8_t usages[] = {
         4,  22,   7,   9,  11,  10,  29,  27,   6,  25, 100,   5,  20,  26,   8,  21,
        28,  23,  30,  31,  32,  33,  35,  34,  46,  38,  36,  45,  37,  39,  48,  18,
        24,  47,  12,  19,  40,  15,  13,  52,  14,  51,  49,  54,  56,  17,  16,  55,
        43,  44,  53,  42,   0,  41, 231, 227, 225,  57, 226, 224, 229, 230, 228,   0,
       108,  99,   0,  85,   0,  87,   0,  83,   0,   0,   0,  84,  88,   0,  86, 109,
       110, 103,  98,  89,  90,  91,  92,  93,  94,  95, 111,  96,  97, 137, 135, 133,
        62,  63,  64,  60,  65,  66, 145,  68, 144, 104, 107, 105,   0,  67, 101,  69,
         0, 106,  73,  74,  75,  76,  61,  77,  59,  78,  58,  80,  79,  81,  82
    };
    return code < sizeof(usages) ? usages[code] : 0;
}

static BOOL physical_modifier_down(uint8_t usage, NSEventModifierFlags flags) {
    static const NSEventModifierFlags masks[] = {
        NX_DEVICELCTLKEYMASK, NX_DEVICELSHIFTKEYMASK, NX_DEVICELALTKEYMASK, NX_DEVICELCMDKEYMASK,
        NX_DEVICERCTLKEYMASK, NX_DEVICERSHIFTKEYMASK, NX_DEVICERALTKEYMASK, NX_DEVICERCMDKEYMASK
    };
    if (usage == 57) return (flags & NSEventModifierFlagCapsLock) != 0;
    if (usage >= 224 && usage < 224 + sizeof(masks) / sizeof(*masks))
        return (flags & masks[usage - 224]) != 0;
    return NO;
}

- (NSEvent *)handleKeyboard:(NSEvent *)event {
    if (event.window != _window) return event;
    BOOL physical = (_options->keypad & ENGINE_KEYPAD_PHYSICAL) != 0;
    uint8_t usage = physical ? physical_key(event.keyCode) : 0;
    if (usage && !_suspended && _window.isKeyWindow) {
        BOOL down = event.type == NSEventTypeFlagsChanged
            ? physical_modifier_down(usage, event.modifierFlags)
            : event.type == NSEventTypeKeyDown;
        BOOL reserved = event.type == NSEventTypeKeyDown &&
                        (event.modifierFlags & NSEventModifierFlagCommand);
        BOOL repeat = event.type == NSEventTypeKeyDown && event.isARepeat;
        if (down != _physicalKeys[usage] && (!down || (!repeat && !reserved))) {
            uint64_t now = mac_now_ns(_clock);
            uint64_t time = event.timestamp > 0 ? MIN(now, (uint64_t)(event.timestamp * 1e9)) : now;
            if ([self pushAction:ENGINE_PHYSICAL_KEY | usage pressed:down time:time])
                _physicalKeys[usage] = down;
        }
    }
    if (_options->ui && event.keyCode >= 123 && event.keyCode <= 126) {
        static const uint32_t arrows[] = {
            ENGINE_UI_LEFT, ENGINE_UI_RIGHT, ENGINE_UI_DOWNWARD, ENGINE_UI_UPWARD
        };
        if (event.modifierFlags & (NSEventModifierFlagCommand | NSEventModifierFlagControl)) return event;
        if (!_suspended && event.type == NSEventTypeKeyDown && !event.isARepeat)
            [self pushAction:arrows[event.keyCode - 123] pressed:1 time:mac_now_ns(_clock)];
        return nil;
    }
    if (physical)
        return usage && event.type != NSEventTypeFlagsChanged &&
               !(event.modifierFlags & NSEventModifierFlagCommand) ? nil : event;
    BOOL modifier = event.type == NSEventTypeFlagsChanged;
    int action = modifier ? ENGINE_CONTROL :
                 (_options->keypad & ENGINE_KEYPAD_KEYS) ? keypad_action(event.keyCode) : key_action(event.keyCode);
    if (action < 0) return event;
    uint32_t mask = 1u << action;
    BOOL pressed = modifier ? (event.modifierFlags & NSEventModifierFlagControl) != 0 :
                              event.type == NSEventTypeKeyDown;
    if ((pressed && ((!modifier && event.isARepeat) || _suspended)) || (!pressed && !(_keysHeld & mask))) return nil;
    NSEventModifierFlags reserved = NSEventModifierFlagCommand;
    if (!(_options->keypad & ENGINE_KEYPAD_KEYS)) reserved |= NSEventModifierFlagControl;
    if (pressed && (event.modifierFlags & reserved)) {
        return event;
    }
    if (pressed && (_keysHeld & mask)) return nil;
    uint64_t now = mac_now_ns(_clock);
    uint64_t time = event.timestamp > 0 ? MIN(now, (uint64_t)(event.timestamp * 1e9)) : now;
    if ([self pushAction:(uint32_t)action pressed:pressed time:time]) {
        if (pressed) _keysHeld |= mask;
        else _keysHeld &= ~mask;
    }
    return nil;
}

- (void)updateSuspension {
    BOOL suspended = _sleeping || _inBackground || _minimized;
    if (_suspended == suspended) return;
    _suspended = suspended;
    uint64_t now = mac_now_ns(_clock);
    if (suspended) {
        [_audio stop];
        _startAudio = NO;
        [self capturePointer:NO];
        [self releaseKeysAt:now];
        [self clearPhysicalState];
        [self cancelMouse];
        [self pushAction:ENGINE_SUSPEND pressed:1 time:now];
    } else {
        [self pushAction:ENGINE_RESUME pressed:1 time:now];
        _startAudio = YES;
    }
    // A hidden view can stop its display link before the lifecycle event is processed.
    dispatch_async(dispatch_get_main_queue(), ^{ [self displayTick]; });
}

- (void)requestQuit:(id)sender {
    (void)sender;
    if (_finishing || _quitRequested) return;
    _quitRequested = YES;
    [self pushAction:ENGINE_QUIT pressed:1 time:mac_now_ns(_clock)];
    dispatch_async(dispatch_get_main_queue(), ^{ [self displayTick]; });
}

- (BOOL)windowShouldClose:(NSWindow *)window {
    [self requestQuit:window];
    return NO;
}

- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender {
    [self requestQuit:sender];
    return NSTerminateCancel;
}

- (void)windowDidResignKey:(NSNotification *)notification {
    (void)notification;
    [self capturePointer:NO];
    if ((_options->keypad & ENGINE_KEYPAD_PHYSICAL) && !_suspended) {
        [self clearPhysicalState];
        [self pushAction:ENGINE_PHYSICAL_RESET pressed:0 time:mac_now_ns(_clock)];
    }
}

- (void)windowDidMiniaturize:(NSNotification *)notification {
    (void)notification;
    _minimized = YES;
    [self updateSuspension];
}

- (void)windowDidDeminiaturize:(NSNotification *)notification {
    (void)notification;
    _minimized = NO;
    [self updateSuspension];
}

- (void)windowDidChangeScreen:(NSNotification *)notification {
    (void)notification;
    [self selectLegacyScreen];
}

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
- (void)selectLegacyScreen {
    if (!_legacyDisplayLink) return;
    NSNumber *number = _window.screen.deviceDescription[@"NSScreenNumber"];
    if (number) CVDisplayLinkSetCurrentCGDisplay(_legacyDisplayLink, number.unsignedIntValue);
}

- (BOOL)startDisplayLink {
    if (@available(macOS 14.0, *)) {
        _displayLink = [_view displayLinkWithTarget:self selector:@selector(displayLinkFired:)];
        if (_displayLink) {
            [_displayLink addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
            return YES;
        }
    }
    if (CVDisplayLinkCreateWithActiveCGDisplays(&_legacyDisplayLink) != kCVReturnSuccess) return NO;
    [self selectLegacyScreen];
    return CVDisplayLinkSetOutputCallback(_legacyDisplayLink, legacy_display_tick,
                                          (__bridge void *)self) == kCVReturnSuccess &&
           CVDisplayLinkStart(_legacyDisplayLink) == kCVReturnSuccess;
}

- (void)stopDisplayLink {
    if (@available(macOS 14.0, *)) [_displayLink invalidate];
    _displayLink = nil;
    if (_legacyDisplayLink) {
        CVDisplayLinkStop(_legacyDisplayLink);
        CVDisplayLinkRelease(_legacyDisplayLink);
        _legacyDisplayLink = NULL;
    }
}
#pragma clang diagnostic pop

- (void)legacyTick {
    if (atomic_exchange_explicit(&_legacyPending, true, memory_order_relaxed)) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        atomic_store_explicit(&self->_legacyPending, false, memory_order_relaxed);
        [self displayTick];
    });
}

- (void)displayLinkFired:(CADisplayLink *)link API_AVAILABLE(macos(14.0)) {
    (void)link;
    [self displayTick];
}

- (void)stopWithResult:(int32_t)result {
    if (_finishing) return;
    _finishing = YES;
    _result = result;
    [_audio stop];
    [NSApp stop:nil];
    // AppKit's run loop checks the stop flag after processing an application event.
    [NSApp postEvent:[NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                       location:NSZeroPoint modifierFlags:0 timestamp:0
                                   windowNumber:0 context:nil subtype:0 data1:0 data2:0] atStart:YES];
}

- (void)refreshOutput {
    NSScreen *screen = _window.screen;
    float potential = fmaxf(1, screen.maximumPotentialExtendedDynamicRangeColorComponentValue);
    BOOL hdr = _options->hdr != ENGINE_HDR_SDR && potential > 1.0f;
    uint32_t mode = hdr ? ENGINE_OUTPUT_EDR : ENGINE_OUTPUT_SDR;
    if (!_outputConfigured || mode != _stats->output_mode) {
        if (_outputConfigured) ++_stats->hdr_switches;
        _outputConfigured = YES;
        _layer.wantsExtendedDynamicRangeContent = hdr;
        _layer.pixelFormat = hdr ? MacHDRFormat : MacColorFormat;
        CGColorSpaceRef color = CGColorSpaceCreateWithName(hdr ? kCGColorSpaceExtendedLinearSRGB
                                                               : kCGColorSpaceSRGB);
        _layer.colorspace = color;
        if (color) CGColorSpaceRelease(color);
        _stats->output_mode = mode;
    }
    _stats->potential_headroom = potential;
    _stats->headroom = hdr ? fmaxf(1, fminf(potential, screen.maximumExtendedDynamicRangeColorComponentValue))
                            : 1;
}

- (void)displayTick {
    if (_finishing) return;
    @autoreleasepool {
        uint64_t wall = mac_now_ns(_clock);
        if (!_suspended && !_startAudio && _audio.needsRestart) {
            [_audio stop];
            [self clearPhysicalState];
            [self pushAction:ENGINE_SUSPEND pressed:1 time:wall];
            [self pushAction:ENGINE_RESUME pressed:1 time:wall];
            _startAudio = YES;
        }
        if (_suspended && !_eventCount) return;
        // Apply a request before the next game update so its resize event,
        // UI coordinates and camera all use the same internal extent.
        NSSize renderSize = _view.requestedRenderSize;
        if (!_suspended && !_quitRequested && !NSEqualSizes(renderSize, _view.renderSize)) {
            [self cancelMouse];
            _view.renderSize = renderSize;
        }
        if (!_suspended && !_quitRequested) [_audio mixSilentlyThrough:wall];
        uint64_t waitNS = 0;
        id<CAMetalDrawable> drawable = nil;
        if (!_suspended && !_quitRequested) {
            uint64_t waitStart = mac_now_ns(_clock);
            BOOL ready = [_renderer readyWaiting:NO options:_options];
            waitNS = mac_now_ns(_clock) - waitStart;
            if (_renderer.failed) {
                [self stopWithResult:HostRenderError];
                return;
            }
            if (ready) {
                [self refreshOutput];
                NSSize size = [_view convertSizeToBacking:_view.bounds.size];
                if (size.width >= 1 && size.height >= 1 && size.width <= 16384 && size.height <= 16384) {
                    CGSize pixelSize = CGSizeMake(round(size.width), round(size.height));
                    if (!CGSizeEqualToSize(_layer.drawableSize, pixelSize)) _layer.drawableSize = pixelSize;
                    waitStart = mac_now_ns(_clock);
                    drawable = [_layer nextDrawable];
                    waitNS += mac_now_ns(_clock) - waitStart;
                    if (drawable.texture.pixelFormat != _layer.pixelFormat) drawable = nil;
                }
            }
        }
        EngineFrame frame = {0};
        if (!_suspended && !_quitRequested) {
            if (_options->ui) [self sendExtent];
            // Polling also covers a resize or capture release under a still mouse.
            if (!_options->offscreen && NSApp.isActive && _window.isKeyWindow)
                [self trackPointer:_window.mouseLocationOutsideOfEventStream];
            [self pollGamepads];
        }
        [self updatePointerCapture];
        uint32_t count = _eventCount;
        _eventCount = 0;
        EngineSample *sample = drawable ? mac_sample(_options, _stats->frames) : NULL;
        uint64_t start = mac_now_ns(_clock);
        MacGameView *previousCursorView = cursorUpdateView;
        cursorUpdateView = _options->offscreen ? nil : _view;
        MacGameView *previousDisplayView = displayView;
        displayView = _view;
        int32_t result = _app->update(_app->game, start, _events, count, drawable != nil, &frame);
        cursorUpdateView = previousCursorView;
        displayView = previousDisplayView;
        uint64_t updateNS = sample ? mac_now_ns(_clock) - start : 0;
        if (result <= 0 || _quitRequested) {
            [self stopWithResult:MIN(result, 0)];
            return;
        }
        [self updatePointerCapture];
        if (_startAudio && !_suspended) {
            _startAudio = NO;
            if (![_audio startRequiringDevice:_options->offscreen == 2]) {
                [self stopWithResult:HostAudioError];
                return;
            }
        }
        if (!drawable) return;
        renderSize = _view.renderSize;
        if (![_renderer submitFrame:&frame drawable:drawable
                              width:renderSize.width ? (NSUInteger)renderSize.width : drawable.texture.width
                             height:renderSize.height ? (NSUInteger)renderSize.height : drawable.texture.height
                        keepCapture:_hasCapture
                         outputMode:_stats->output_mode headroom:_stats->headroom
                            options:_options index:_stats->frames]) {
            [self stopWithResult:HostRenderError];
            return;
        }
        uint64_t cpuNS = mac_now_ns(_clock) - start;
        [_audio takeProfile:sample through:wall];
        record_frame(_stats, sample, _cpu, wall, &_previousFrameStart, cpuNS, waitNS, updateNS);
        if (_options->max_frames && _stats->frames >= _options->max_frames) [self stopWithResult:0];
    }
}

- (void)registerObservers {
    __weak MacSession *weakSelf = self;
    NSNotificationCenter *app = NSNotificationCenter.defaultCenter;
    NSNotificationCenter *workspace = NSWorkspace.sharedWorkspace.notificationCenter;
    _applicationObservers = [NSMutableArray array];
    _workspaceObservers = [NSMutableArray array];
    [_applicationObservers addObject:
        [app addObserverForName:NSApplicationDidResignActiveNotification object:NSApp queue:nil
                    usingBlock:^(NSNotification *event) {
        (void)event;
        MacSession *session = weakSelf;
        if (!session) return;
        session->_inBackground = YES;
        [session updateSuspension];
    }]];
    [_applicationObservers addObject:
        [app addObserverForName:NSApplicationDidBecomeActiveNotification object:NSApp queue:nil
                    usingBlock:^(NSNotification *event) {
        (void)event;
        MacSession *session = weakSelf;
        if (!session) return;
        session->_inBackground = NO;
        [session updateSuspension];
    }]];
    [_workspaceObservers addObject:
        [workspace addObserverForName:NSWorkspaceWillSleepNotification object:nil
                                queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *event) {
        (void)event;
        MacSession *session = weakSelf;
        if (!session) return;
        session->_sleeping = YES;
        [session updateSuspension];
    }]];
    [_workspaceObservers addObject:
        [workspace addObserverForName:NSWorkspaceDidWakeNotification object:nil
                                queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *event) {
        (void)event;
        MacSession *session = weakSelf;
        if (!session) return;
        session->_sleeping = NO;
        [session updateSuspension];
    }]];
    NSEventMask mask = NSEventMaskKeyDown | NSEventMaskKeyUp;
    if (_options->keypad & (ENGINE_KEYPAD_KEYS | ENGINE_KEYPAD_PHYSICAL)) mask |= NSEventMaskFlagsChanged;
    if (_options->keypad & ENGINE_KEYPAD_PHYSICAL) {
        mask |= NSEventMaskLeftMouseDown | NSEventMaskLeftMouseUp |
                NSEventMaskRightMouseDown | NSEventMaskRightMouseUp |
                NSEventMaskOtherMouseDown | NSEventMaskOtherMouseUp | NSEventMaskScrollWheel;
    }
    if (_options->ui) {
        _window.acceptsMouseMovedEvents = YES;
        mask |= NSEventMaskMouseMoved | NSEventMaskLeftMouseDown | NSEventMaskLeftMouseDragged |
                NSEventMaskLeftMouseUp;
        [_view addTrackingArea:[[NSTrackingArea alloc] initWithRect:NSZeroRect
            options:NSTrackingMouseEnteredAndExited | NSTrackingInVisibleRect | NSTrackingActiveInKeyWindow
            owner:self userInfo:nil]];
    }
    _inputMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:mask
                                                       handler:^NSEvent *(NSEvent *event) {
        MacSession *session = weakSelf;
        if (!session) return event;
        if (event.type == NSEventTypeKeyDown || event.type == NSEventTypeKeyUp ||
            event.type == NSEventTypeFlagsChanged)
            return [session handleKeyboard:event];
        [session handleMouse:event];
        return event;
    }];
}

- (int32_t)run {
    NSApplication *app = NSApplication.sharedApplication;
    if (app.isRunning || !NSScreen.screens.count) return HostWindowError;
    if (mac_sample(_options, 0) && ![_audio enableProfiling]) return HostAudioError;
    id<NSApplicationDelegate> oldDelegate = app.delegate;
    NSMenu *oldMenu = app.mainMenu;
    NSApplicationActivationPolicy oldPolicy = app.activationPolicy;
    BOOL background = _options->offscreen == 2;
    [app setActivationPolicy:background ? NSApplicationActivationPolicyAccessory : NSApplicationActivationPolicyRegular];
    app.delegate = self;

    NSString *title = _options->title ? [NSString stringWithUTF8String:_options->title] : nil;
    if (!title.length) title = @"Game";
    NSMenu *menu = [NSMenu new];
    NSMenuItem *applicationItem = [NSMenuItem new];
    [menu addItem:applicationItem];
    applicationItem.submenu = [[NSMenu alloc] initWithTitle:title];
    NSMenuItem *quit = [applicationItem.submenu addItemWithTitle:
        [NSString stringWithFormat:@"Quit %@", title] action:@selector(requestQuit:) keyEquivalent:@"q"];
    quit.target = self;
    app.mainMenu = menu;

    NSRect content = NSMakeRect(0, 0, _options->width, _options->height);
    _window = [[NSWindow alloc] initWithContentRect:content
                                         styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                                                   NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
                                           backing:NSBackingStoreBuffered defer:NO];
    _window.title = title;
    _window.delegate = self;
    _window.releasedWhenClosed = NO;
    _view = [[MacGameView alloc] initWithFrame:content];
    _view.renderSize = _view.requestedRenderSize = self.initialRenderSize;
    _view.wantsLayer = YES;
    _layer = (CAMetalLayer *)_view.layer;
    _layer.device = _renderer.device;
    _layer.framebufferOnly = !_hasCapture;
    _window.contentView = _view;
    [_window center];
    [self registerObservers];
    if (background) {
        _window.ignoresMouseEvents = YES;
        _window.alphaValue = 0;
        [_window orderBack:nil];
    } else {
        [_window makeKeyAndOrderFront:nil];
        if (@available(macOS 14.0, *)) {
            [app activate];
        } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
            [app activateIgnoringOtherApps:YES];
#pragma clang diagnostic pop
        }
    }
#ifdef ENGINE_DEVICE_TEST
    extern void engine_test_window(NSWindow *window);
    engine_test_window(_window);
#endif

    [self refreshOutput];
    if (_layer && [self startDisplayLink]) [app run];
    else _result = HostWindowError;
    _finishing = YES;
    [self capturePointer:NO];
    [self stopDisplayLink];
    [_audio stop];
    if (_stats->frames) [_audio takeProfile:mac_sample(_options, _stats->frames - 1) through:UINT64_MAX];
    _stats->audio_frames = _audio.framesMixed;
    _stats->underruns = _audio.underruns;
    if (_inputMonitor) [NSEvent removeMonitor:_inputMonitor];
    for (id token in _applicationObservers) [NSNotificationCenter.defaultCenter removeObserver:token];
    for (id token in _workspaceObservers) [NSWorkspace.sharedWorkspace.notificationCenter removeObserver:token];
    _window.delegate = nil;
    [_window close];
    app.mainMenu = oldMenu;
    app.delegate = oldDelegate;
    [app setActivationPolicy:oldPolicy];
    return _result;
}

@end

static BOOL same_capture_path(NSString *a, NSString *b) {
    return a && b && [a.stringByStandardizingPath isEqualToString:b.stringByStandardizingPath];
}

static BOOL start_metal_trace(id<MTLDevice> device, NSString *path) {
    MTLCaptureManager *manager = MTLCaptureManager.sharedCaptureManager;
    if ([NSFileManager.defaultManager fileExistsAtPath:path]) {
        fprintf(stderr, "macOS Metal trace path already exists: %s\n", path.fileSystemRepresentation);
        return NO;
    }
    if (![manager supportsDestination:MTLCaptureDestinationGPUTraceDocument]) {
        fprintf(stderr, "macOS Metal trace recording is unavailable. Set MTL_CAPTURE_ENABLED=1 before launching.\n");
        return NO;
    }
    MTLCaptureDescriptor *capture = [MTLCaptureDescriptor new];
    capture.captureObject = device;
    capture.destination = MTLCaptureDestinationGPUTraceDocument;
    capture.outputURL = [NSURL fileURLWithPath:path];
    NSError *error = nil;
    if ([manager startCaptureWithDescriptor:capture error:&error]) return YES;
    fprintf(stderr, "macOS Metal trace capture failed: %s\n", error.localizedDescription.UTF8String ?: "unknown error");
    return NO;
}

int32_t engine_host_run_with_resolution(const EngineApp *app, const EngineOptions *options,
                                        EngineStats *stats, uint32_t width, uint32_t height) {
    EngineStats localStats = {0};
    if (!stats) stats = &localStats;
    *stats = (EngineStats){0};
    if (!app || app->abi != ENGINE_ABI || app->size < sizeof(*app) || !app->update || !options ||
        options->offscreen > 2 || !options->width || !options->height || options->width > 16384 || options->height > 16384 ||
        options->debug_view > ENGINE_VIEW_OCCLUSION || options->hdr > ENGINE_HDR_ON ||
        !isfinite(options->exposure_ev) || !isfinite(exp2f(options->exposure_ev)) ||
        !isfinite(options->hdr_headroom) || options->hdr_headroom > 65504 ||
        !NSThread.isMainThread) {
        fprintf(stderr, "macOS host requires a valid ABI, dimensions and the main thread\n");
        return HostArgumentError;
    }
    @autoreleasepool {
        NSString *png = options->capture_path ? [NSString stringWithUTF8String:options->capture_path] : nil;
        NSString *pfm = options->hdr_capture_path ? [NSString stringWithUTF8String:options->hdr_capture_path] : nil;
        NSString *trace = options->metal_trace_path ? [NSString stringWithUTF8String:options->metal_trace_path] : nil;
        if ((options->capture_path && !png.length) || (options->hdr_capture_path && !pfm.length) ||
            (options->metal_trace_path && ![trace.pathExtension.lowercaseString isEqualToString:@"gputrace"]) ||
            same_capture_path(png, pfm) || same_capture_path(trace, png) || same_capture_path(trace, pfm)) {
            fprintf(stderr, "macOS capture paths must be valid and distinct, and trace paths must end in .gputrace\n");
            return HostArgumentError;
        }
        MacTiming cpu = {0}, gpu = {0};
        MacClock clock = mac_clock_create();
        MacRenderer *renderer = [[MacRenderer alloc] initWithTiming:&gpu];
        if (!renderer) return HostRenderError;
        if (trace && !start_metal_trace(renderer.device, trace)) return HostCaptureError;
        sample_memory(stats, NULL);
        int32_t result;
        if (options->offscreen == 1) {
            MacGameView *previousCursorView = cursorUpdateView;
            cursorUpdateView = nil;
            result = run_offscreen(app, options, stats, renderer, &cpu, clock, png, pfm);
            cursorUpdateView = previousCursorView;
        } else {
            MacSession *session = [[MacSession alloc] initWithApp:app options:options stats:stats
                                                        renderer:renderer timing:&cpu clock:clock
                                                         capture:png != nil || pfm != nil];
            if (!options->offscreen && engine_host_render_resolution_valid(width, height))
                session.initialRenderSize = NSMakeSize(width, height);
            result = [session run];
        }
        [renderer finish:options];
        if (trace) [MTLCaptureManager.sharedCaptureManager stopCapture];
        if (!result && renderer.failed) result = HostRenderError;
        if (!result && (png || pfm)) {
            if (options->offscreen == 1 && options->capture_frame_plus_one) {
                if (stats->frames < options->capture_frame_plus_one) result = HostCaptureError;
            } else if (![renderer writePNG:png pfm:pfm peak:&stats->peak_linear]) result = HostCaptureError;
        }
        mac_timing_percentiles(&cpu, &stats->cpu_p95_ns, &stats->cpu_p99_ns);
        mac_timing_percentiles(&gpu, &stats->gpu_p95_ns, &stats->gpu_p99_ns);
        stats->gpu_bytes = renderer.peakGPUBytes;
        if (options->samples) stats->profile_count = (uint32_t)MIN(stats->frames, options->sample_capacity);
        sample_memory(stats, NULL);
        if (result == HostRenderError) fprintf(stderr, "macOS host rendering failed\n");
        if (result == HostCaptureError) fprintf(stderr, "macOS host failed to capture the final frame\n");
        if (result == HostWindowError) fprintf(stderr, "macOS host could not start the AppKit display loop\n");
        return result;
    }
}

int32_t engine_host_run(const EngineApp *app, const EngineOptions *options, EngineStats *stats) {
    return engine_host_run_with_resolution(app, options, stats, 0, 0);
}

// Sample on the game thread at 1 Hz. Metal and CPU share the physical footprint,
// so currentAllocatedSize is diagnostic and must not be added a second time.
void engine_memory_sample(uint64_t *physical, uint64_t *available, uint64_t *footprint) {
    *physical = NSProcessInfo.processInfo.physicalMemory;
    *available = *physical / 4;
    mach_port_t host = mach_host_self();
    vm_statistics64_data_t vm = {0};
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    if (host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&vm, &count) == KERN_SUCCESS) {
        *available = ((uint64_t)vm.free_count + vm.inactive_count) * vm_kernel_page_size;
    }
    mach_port_deallocate(mach_task_self(), host);
    EngineStats stats = {0};
    sample_memory(&stats, NULL);
    *footprint = stats.peak_bytes;
}
