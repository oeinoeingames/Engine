#import <AppKit/AppKit.h>
#import <CoreVideo/CoreVideo.h>
#import <QuartzCore/CADisplayLink.h>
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
_Static_assert(sizeof(EngineOptions) == 88 && sizeof(EngineStats) == 104 && sizeof(EngineSample) == 192,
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
            int32_t result = app->update(app->game, mac_samples_ns(startSample), NULL, 0, 1, &frame);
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
@end
@implementation MacGameView
- (CALayer *)makeBackingLayer { return [CAMetalLayer layer]; }
@end

@interface MacSession : NSObject <NSWindowDelegate, NSApplicationDelegate>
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
    id _keyMonitor;
    NSMutableArray *_workspaceObservers;
    NSMutableArray *_applicationObservers;
    EngineEvent _events[ENGINE_MAX_INPUTS];
    uint32_t _eventCount;
    uint32_t _keysHeld;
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

- (BOOL)pushAction:(uint32_t)action pressed:(uint32_t)pressed time:(uint64_t)time {
    // Leave space for releases and lifecycle events when a burst fills the input queue.
    if (_eventCount >= ENGINE_MAX_INPUTS - 12 && action != ENGINE_QUIT &&
        action != ENGINE_SUSPEND && action != ENGINE_RESUME && pressed) {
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

- (void)releaseKeysAt:(uint64_t)time {
    for (uint32_t action = 0; action <= ENGINE_TOGGLE_WALL; ++action) {
        if (_keysHeld & (1u << action)) [self pushAction:action pressed:0 time:time];
    }
    _keysHeld = 0;
}

- (NSEvent *)handleKeyboard:(NSEvent *)event {
    if (event.window != _window) return event;
    int action = key_action(event.keyCode);
    if (action < 0) return event;
    uint32_t mask = 1u << action;
    BOOL pressed = event.type == NSEventTypeKeyDown;
    if ((pressed && (event.isARepeat || _suspended)) || (!pressed && !(_keysHeld & mask))) return nil;
    if (pressed && (event.modifierFlags & (NSEventModifierFlagCommand | NSEventModifierFlagControl))) {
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
        [self releaseKeysAt:now];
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
            [self pushAction:ENGINE_SUSPEND pressed:1 time:wall];
            [self pushAction:ENGINE_RESUME pressed:1 time:wall];
            _startAudio = YES;
        }
        if (_suspended && !_eventCount) return;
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
        uint32_t count = _eventCount;
        _eventCount = 0;
        EngineSample *sample = drawable ? mac_sample(_options, _stats->frames) : NULL;
        uint64_t start = mac_now_ns(_clock);
        int32_t result = _app->update(_app->game, start, _events, count, drawable != nil, &frame);
        uint64_t updateNS = sample ? mac_now_ns(_clock) - start : 0;
        if (result <= 0 || _quitRequested) {
            [self stopWithResult:MIN(result, 0)];
            return;
        }
        if (_startAudio && !_suspended) {
            _startAudio = NO;
            if (![_audio start]) {
                [self stopWithResult:HostAudioError];
                return;
            }
        }
        if (!drawable) return;
        if (![_renderer submitFrame:&frame drawable:drawable width:drawable.texture.width
                             height:drawable.texture.height keepCapture:_hasCapture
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
    _keyMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown | NSEventMaskKeyUp
                                                       handler:^NSEvent *(NSEvent *event) {
        MacSession *session = weakSelf;
        return session ? [session handleKeyboard:event] : event;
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
#ifdef ENGINE_DEVICE_TEST
        extern void engine_test_window(NSWindow *window);
        engine_test_window(_window);
#endif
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

    [self refreshOutput];
    if (_layer && [self startDisplayLink]) [app run];
    else _result = HostWindowError;
    _finishing = YES;
    [self stopDisplayLink];
    [_audio stop];
    if (_stats->frames) [_audio takeProfile:mac_sample(_options, _stats->frames - 1) through:UINT64_MAX];
    _stats->audio_frames = _audio.framesMixed;
    _stats->underruns = _audio.underruns;
    if (_keyMonitor) [NSEvent removeMonitor:_keyMonitor];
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

int32_t engine_host_run(const EngineApp *app, const EngineOptions *options, EngineStats *stats) {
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
            result = run_offscreen(app, options, stats, renderer, &cpu, clock, png, pfm);
        } else {
            MacSession *session = [[MacSession alloc] initWithApp:app options:options stats:stats
                                                        renderer:renderer timing:&cpu clock:clock
                                                         capture:png != nil || pfm != nil];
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
