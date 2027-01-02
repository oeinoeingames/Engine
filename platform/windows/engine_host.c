#define WIN32_LEAN_AND_MEAN
#define UNICODE
#include <windows.h>
#include <windowsx.h>
#include <psapi.h>
#include <xinput.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "engine_host.h"
#include "audio.h"
#include "renderer.h"

enum { TICK_HZ = 60, TICK_AUDIO = ENGINE_SAMPLE_RATE / TICK_HZ,
       TIMING_WINDOW = 2048, DEFAULT_AUDIO_BLOCK = 128 };
enum { HOST_INVALID = -1, HOST_RENDER = -2, HOST_CAPTURE = -3,
       HOST_WINDOW = -4, HOST_AUDIO = -5 };

_Static_assert(sizeof(EngineOptions) == 96 && sizeof(EngineStats) == 104 &&
               sizeof(EngineSample) == 192 && sizeof(EngineFrame) == 440 &&
               sizeof(EngineApp) == 40 && sizeof(EngineEvent) == 16,
               "Windows host ABI layout");

typedef struct WindowsHost {
    const EngineOptions *options;
    EngineStats *stats;
    HWND window;
    EngineEvent events[ENGINE_MAX_INPUTS];
    uint32_t event_count, width, height, ui_extent;
    uint32_t render_width, render_height;
    uint32_t keyboard, controller, navigation, cursor;
    uint8_t keys[257], key_counts[ENGINE_TURN_RIGHT + 1];
    uint8_t physical_keys[256], mouse_buttons[3];
    uint64_t pointer_sent; /* 0 not reported, 1 outside the picture, else packed position + 2 */
    struct {
        BOOL active;
        UINT32 pointer;
    } touches[10];
    struct {
        BOOL connected;
        uint32_t buttons;
        int16_t axes[ENGINE_PAD_AXIS_COUNT];
    } pads[ENGINE_PHYSICAL_PAD_COUNT];
    BOOL active, minimized, sleeping, suspended, closing, raw_mouse, background;
    BOOL looking, pointer_released, mouse_down, mouse_inside;
    BOOL fullscreen, fullscreen_transition;
    uint8_t fullscreen_enter;
    LONG_PTR windowed_style;
    WINDOWPLACEMENT windowed_placement;
    uint64_t times[TIMING_WINDOW], previous_frame;
} WindowsHost;

#if defined(_MSC_VER)
static __declspec(thread) WindowsHost *updating_host;
#else
static _Thread_local WindowsHost *updating_host;
#endif

static void apply_cursor(const WindowsHost *host) {
    static const LPCWSTR shapes[] = {
        IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_CROSS, IDC_SIZEWE, IDC_SIZENS
    };
    SetCursor(host->looking || host->cursor == ENGINE_CURSOR_HIDDEN
              ? NULL : LoadCursorW(NULL, shapes[host->cursor]));
}

static BOOL pointer_over_client(const WindowsHost *host) {
    POINT pointer;
    RECT rect;
    return GetCursorPos(&pointer) && WindowFromPoint(pointer) == host->window &&
           ScreenToClient(host->window, &pointer) && GetClientRect(host->window, &rect) &&
           PtInRect(&rect, pointer);
}

void engine_host_set_cursor(uint32_t cursor) {
    WindowsHost *host = updating_host;
    if (!host || cursor > ENGINE_CURSOR_HIDDEN || host->cursor == cursor) return;
    host->cursor = cursor;
    if (!host->suspended && pointer_over_client(host)) apply_cursor(host);
}

void engine_host_set_pointer_captured(uint32_t captured) {
    if (updating_host) updating_host->pointer_released = !captured;
}

void engine_host_window_pixels(uint32_t *width, uint32_t *height) {
    *width = updating_host ? updating_host->width : 0;
    *height = updating_host ? updating_host->height : 0;
}

uint32_t engine_host_display_modes(uint32_t *pairs, uint32_t capacity) {
    if (!updating_host || !pairs || !capacity) return 0;
    MONITORINFOEXW info;
    memset(&info, 0, sizeof(info));
    info.cbSize = sizeof(info);
    if (!GetMonitorInfoW(MonitorFromWindow(updating_host->window, MONITOR_DEFAULTTONEAREST),
                         (MONITORINFO *)&info)) return 0;
    DEVMODEW mode;
    memset(&mode, 0, sizeof(mode));
    mode.dmSize = sizeof(mode);
    uint32_t count = 1, native_width = 0, native_height = 0;
    for (DWORD i = 0; EnumDisplaySettingsW(info.szDevice, i, &mode); ++i) {
        uint32_t width = mode.dmPelsWidth, height = mode.dmPelsHeight;
        if ((uint64_t)width * height > (uint64_t)native_width * native_height) {
            native_width = width;
            native_height = height;
        }
        BOOL seen = FALSE;
        for (uint32_t k = 1; k < count && !seen; ++k)
            seen = pairs[2 * k] == width && pairs[2 * k + 1] == height;
        if (!seen && count < capacity) {
            pairs[2 * count] = width;
            pairs[2 * count + 1] = height;
            ++count;
        }
    }
    if (!native_width) return 0;
    pairs[0] = native_width;
    pairs[1] = native_height;
    return count;
}

void engine_host_set_render_resolution(uint32_t width, uint32_t height) {
    if (!updating_host || !engine_host_render_resolution_valid(width, height)) return;
    updating_host->render_width = width;
    updating_host->render_height = height;
}

static void mouse_look(WindowsHost *host, BOOL enable);
static void send_extent(WindowsHost *host);

static int32_t update_interactive(WindowsHost *host, const EngineApp *app,
                                  uint64_t time, BOOL present, EngineFrame *frame) {
    WindowsHost *previous_host = updating_host;
    updating_host = host->background ? NULL : host;
    uint32_t render_width = host->render_width, render_height = host->render_height;
    int32_t result = app->update(app->game, time, host->events, host->event_count, present, frame);
    updating_host = previous_host;
    host->event_count = 0;
    if (result > 0 && (render_width != host->render_width || render_height != host->render_height))
        send_extent(host);
    BOOL capture = host->raw_mouse && !host->suspended && !host->pointer_released;
    if (result > 0 && host->looking != capture) mouse_look(host, capture);
    return result;
}

uint64_t windows_now_ns(void) {
    LARGE_INTEGER qpc, frequency;
    QueryPerformanceCounter(&qpc);
    QueryPerformanceFrequency(&frequency);
    uint64_t ticks = (uint64_t)qpc.QuadPart, hz = (uint64_t)frequency.QuadPart;
    return ticks / hz * 1000000000ull + ticks % hz * 1000000000ull / hz;
}

static uint64_t samples_to_ns(uint64_t samples) {
    return samples / ENGINE_SAMPLE_RATE * 1000000000ull +
           samples % ENGINE_SAMPLE_RATE * 1000000000ull / ENGINE_SAMPLE_RATE;
}

void engine_memory_sample(uint64_t *physical, uint64_t *available, uint64_t *footprint) {
    MEMORYSTATUSEX memory = {.dwLength = sizeof(memory)};
    PROCESS_MEMORY_COUNTERS counters = {.cb = sizeof(counters)};
    if (GlobalMemoryStatusEx(&memory)) {
        *physical = memory.ullTotalPhys;
        *available = memory.ullAvailPhys;
    }
    if (GetProcessMemoryInfo(GetCurrentProcess(), &counters, sizeof(counters)))
        *footprint = counters.WorkingSetSize;
}

static EngineSample *sample_at(WindowsHost *host) {
    if (!host->options->samples || host->stats->frames >= host->options->sample_capacity)
        return NULL;
    return &host->options->samples[host->stats->frames];
}

static void record_frame(WindowsHost *host, EngineSample *sample,
                         uint64_t wall, uint64_t update, uint64_t finish) {
    EngineStats *stats = host->stats;
    uint64_t cpu = finish - wall;
    if (sample) {
        sample->start_ns = wall;
        sample->interval_ns = stats->frames ? wall - host->previous_frame : 0;
        sample->cpu_ns = cpu;
        sample->update_ns = update - wall;
        sample->present_ns = finish - update;
        sample->render_width = host->render_width ? host->render_width : host->options->width;
        sample->render_height = host->render_height ? host->render_height : host->options->height;
        ++stats->profile_count;
    }
    uint64_t physical = 0, available = 0, working_set = 0;
    engine_memory_sample(&physical, &available, &working_set);
    if (sample) sample->process_bytes = working_set;
    if (working_set > stats->peak_bytes) stats->peak_bytes = working_set;
    host->previous_frame = wall;
    host->times[stats->frames % TIMING_WINDOW] = cpu;
    ++stats->frames;
}

static int compare_ns(const void *left, const void *right) {
    uint64_t a = *(const uint64_t *)left, b = *(const uint64_t *)right;
    return (a > b) - (a < b);
}

static int32_t signed_motion(uint32_t value) {
    return (value & 0x8000u) ? (int32_t)(value & 0xffffu) - 65536 : (int32_t)(value & 0xffffu);
}

static uint16_t signed_axis(LONG value) {
    if (value > INT16_MAX) value = INT16_MAX;
    if (value < INT16_MIN) value = INT16_MIN;
    return (uint16_t)value;
}

static BOOL queue(WindowsHost *host, uint32_t action, uint32_t value, uint64_t time) {
    uint32_t count = host->event_count;
    EngineEvent *last = count ? &host->events[count - 1] : NULL;
    if (last && last->action == action && last->time_ns <= time) {
        if (action == ENGINE_UI_MOVE || action == ENGINE_UI_RESIZE) {
            *last = (EngineEvent){time, action, value};
            return TRUE;
        }
        if (action == ENGINE_UI_LOOK) {
            int32_t x = signed_motion(last->pressed) + signed_motion(value);
            int32_t y = signed_motion(last->pressed >> 16) + signed_motion(value >> 16);
            *last = (EngineEvent){time, action, signed_axis(x) | ((uint32_t)signed_axis(y) << 16)};
            return TRUE;
        }
    }
    uint32_t kind = action & 0xffff0000u;
    if (last && last->action == action && last->time_ns <= time &&
        (action == ENGINE_PHYSICAL_POINTER || kind == ENGINE_PHYSICAL_TOUCH_MOVE)) {
        *last = (EngineEvent){time, action, value};
        return TRUE;
    }
    BOOL physical_release = kind >= ENGINE_PHYSICAL_KEY && kind <= ENGINE_PHYSICAL_PAD_AXIS && !value;
    BOOL critical = physical_release || kind == ENGINE_PHYSICAL_DISCONNECTED ||
                    kind == ENGINE_PHYSICAL_TOUCH_UP || kind == ENGINE_PHYSICAL_TOUCH_CANCEL ||
                    action == ENGINE_PHYSICAL_RESET || action == ENGINE_QUIT || action == ENGINE_SUSPEND ||
                    action == ENGINE_RESUME || action == ENGINE_UI_UP ||
                    action == ENGINE_UI_CANCEL || (action <= ENGINE_TURN_RIGHT && !value);
    if (!critical && count >= ENGINE_MAX_INPUTS - 16) {
        ++host->stats->input_drops;
        return FALSE;
    }
    if (count == ENGINE_MAX_INPUTS) {
        memmove(host->events, host->events + 1, (--count) * sizeof(host->events[0]));
        ++host->stats->input_drops;
    }
    uint32_t index = count;
    while (index && host->events[index - 1].time_ns > time) {
        host->events[index] = host->events[index - 1];
        --index;
    }
    host->events[index] = (EngineEvent){time, action, value};
    host->event_count = count + 1;
    return TRUE;
}

static uint64_t message_time(void) {
    uint64_t now = windows_now_ns();
    DWORD age = GetTickCount() - (DWORD)GetMessageTime();
    return age < 1000 && now >= (uint64_t)age * 1000000
        ? now - (uint64_t)age * 1000000 : now;
}

static uint32_t packed_extent(uint32_t width, uint32_t height) {
    if (width > 2560) {
        height = (uint32_t)((uint64_t)height * 2560 / width);
        width = 2560;
    }
    if (height > 1440) {
        width = (uint32_t)((uint64_t)width * 1440 / height);
        height = 1440;
    }
    return (width ? width : 1) | ((height ? height : 1) << 16);
}

static void send_extent(WindowsHost *host) {
    if (!host->options->ui || !host->width || !host->height) return;
    uint32_t width = host->render_width ? host->render_width : host->width;
    uint32_t height = host->render_height ? host->render_height : host->height;
    uint32_t extent = packed_extent(width, height);
    if (extent != host->ui_extent && queue(host, ENGINE_UI_RESIZE, extent, windows_now_ns()))
        host->ui_extent = extent;
}

static void resize(WindowsHost *host) {
    RECT rect;
    if (!GetClientRect(host->window, &rect)) return;
    host->width = (uint32_t)rect.right;
    host->height = (uint32_t)rect.bottom;
    send_extent(host);
}

static uint32_t normalized_axis(int value, uint32_t size) {
    if (value <= 0 || !size) return 0;
    if ((uint32_t)value >= size) return 65535;
    return (uint32_t)value * 65535u / size;
}

static void cancel_mouse(WindowsHost *host) {
    BOOL tracked = host->mouse_down || host->mouse_inside;
    host->mouse_down = host->mouse_inside = FALSE;
    if (tracked && host->options->ui)
        queue(host, ENGINE_UI_CANCEL, 0, windows_now_ns());
    if (GetCapture() == host->window) ReleaseCapture();
}

/* Windows also turns touch and pen into mouse messages. A physical-input game
   already received those as touch. */
static BOOL emulated_mouse(void) {
    return (GetMessageExtraInfo() & 0xffffff00) == 0xff515700;
}

/* The picture position of a client point as 0..65535 fractions, rounded up so
   the game's own scaling lands on the same pixel. False outside the picture,
   with the position clamped to its edge. */
static BOOL picture_point(const WindowsHost *host, POINT at, uint32_t *packed) {
    EngineRenderViewport viewport = engine_host_render_viewport(
        host->width, host->height, host->render_width, host->render_height);
    if (!viewport.width || !viewport.height) {
        *packed = 0;
        return FALSE;
    }
    int64_t px = (int64_t)at.x - viewport.x, py = (int64_t)at.y - viewport.y;
    BOOL inside = px >= 0 && py >= 0 && px < viewport.width && py < viewport.height;
    px = px < 0 ? 0 : px > viewport.width ? viewport.width : px;
    py = py < 0 ? 0 : py > viewport.height ? viewport.height : py;
    uint32_t x = (uint32_t)((px * 65535 + viewport.width - 1) / viewport.width);
    uint32_t y = (uint32_t)((py * 65535 + viewport.height - 1) / viewport.height);
    *packed = x | (y << 16);
    return inside;
}

/* The absolute cursor, for a physical-input game that released pointer capture. */
static void track_pointer(WindowsHost *host, POINT at, BOOL over) {
    if (!(host->options->keypad & ENGINE_KEYPAD_PHYSICAL)) return;
    if (!host->pointer_released || host->suspended || host->looking) {
        host->pointer_sent = 0; /* report again on the next release */
        return;
    }
    uint32_t packed;
    uint64_t next = picture_point(host, at, &packed) && over ? (uint64_t)packed + 2 : 1;
    if (next == host->pointer_sent) return;
    if (queue(host, next == 1 ? ENGINE_PHYSICAL_POINTER_LEFT : ENGINE_PHYSICAL_POINTER,
              next == 1 ? 0 : packed, windows_now_ns()))
        host->pointer_sent = next;
}

/* 120 units a notch like WHEEL_DELTA, positive right and down. */
static void wheel(WindowsHost *host, UINT message, WPARAM key, LPARAM data) {
    if (host->suspended || emulated_mouse() ||
        !(host->options->keypad & ENGINE_KEYPAD_PHYSICAL)) return;
    POINT at = {GET_X_LPARAM(data), GET_Y_LPARAM(data)}; /* screen coordinates */
    if (!ScreenToClient(host->window, &at)) return;
    track_pointer(host, at, TRUE);
    if (host->pointer_sent < 2) return; /* captured or outside the picture */
    int32_t delta = GET_WHEEL_DELTA_WPARAM(key);
    int32_t x = message == WM_MOUSEHWHEEL ? delta : 0;
    int32_t y = message == WM_MOUSEWHEEL ? -delta : 0;
    uint32_t count = host->event_count;
    if (count && host->events[count - 1].action == ENGINE_PHYSICAL_WHEEL) {
        x += signed_motion(host->events[count - 1].pressed);
        y += signed_motion(host->events[count - 1].pressed >> 16);
        --host->event_count;
    }
    if (x || y)
        queue(host, ENGINE_PHYSICAL_WHEEL, signed_axis(x) | ((uint32_t)signed_axis(y) << 16), message_time());
}

/* Covers a resize or capture release under a still mouse. */
static void poll_pointer(WindowsHost *host) {
    POINT at;
    CURSORINFO cursor = {.cbSize = sizeof(cursor)};
    if (GetForegroundWindow() != host->window || !GetCursorPos(&at)) return;
    /* Touch and pen drag the system cursor along and hide it. That is not the mouse. */
    if (GetCursorInfo(&cursor) && (cursor.flags & CURSOR_SUPPRESSED)) return;
    BOOL over = WindowFromPoint(at) == host->window;
    if (ScreenToClient(host->window, &at)) track_pointer(host, at, over);
}

/* Fingers and pens, for a physical-input game. The caller still passes the
   message on, so Windows keeps emulating the mouse for UI events. */
static void touch(WindowsHost *host, UINT message, WPARAM key, LPARAM data) {
    if (host->suspended || !(host->options->keypad & ENGINE_KEYPAD_PHYSICAL)) return;
    UINT32 pointer = GET_POINTERID_WPARAM(key);
    POINTER_INPUT_TYPE type;
    if (!GetPointerType(pointer, &type) || (type != PT_TOUCH && type != PT_PEN)) return;
    const uint32_t count = sizeof(host->touches) / sizeof(host->touches[0]);
    uint32_t id = 0;
    while (id < count && !(host->touches[id].active && host->touches[id].pointer == pointer)) ++id;
    uint32_t kind = ENGINE_PHYSICAL_TOUCH_MOVE;
    if (message == WM_POINTERDOWN) {
        if (id < count) return;
        for (id = 0; id < count && host->touches[id].active; ++id) {}
        kind = ENGINE_PHYSICAL_TOUCH_DOWN;
    } else if (message == WM_POINTERUP) {
        kind = IS_POINTER_CANCELED_WPARAM(key) ? ENGINE_PHYSICAL_TOUCH_CANCEL
                                               : ENGINE_PHYSICAL_TOUCH_UP;
    } else if (message == WM_POINTERCAPTURECHANGED) {
        kind = ENGINE_PHYSICAL_TOUCH_CANCEL;
    }
    if (id == count) return;
    POINT at = {0, 0};
    uint32_t packed = 0;
    if (message != WM_POINTERCAPTURECHANGED) {
        at = (POINT){GET_X_LPARAM(data), GET_Y_LPARAM(data)};
        if (!ScreenToClient(host->window, &at)) return;
    }
    BOOL inside = picture_point(host, at, &packed);
    if (kind == ENGINE_PHYSICAL_TOUCH_DOWN && !inside) return;
    if (!queue(host, kind | id, packed, message_time())) return;
    host->touches[id].active = kind == ENGINE_PHYSICAL_TOUCH_DOWN || kind == ENGINE_PHYSICAL_TOUCH_MOVE;
    host->touches[id].pointer = pointer;
}

static void mouse_look(WindowsHost *host, BOOL enable) {
    if (enable) {
        RECT box;
        if (!GetClientRect(host->window, &box) || box.right <= 0 || box.bottom <= 0) return;
        POINT corners[] = {{box.left, box.top}, {box.right, box.bottom}};
        ClientToScreen(host->window, &corners[0]);
        ClientToScreen(host->window, &corners[1]);
        RECT clip = {corners[0].x, corners[0].y, corners[1].x, corners[1].y};
        if (!ClipCursor(&clip)) return;
        if (!host->looking) {
            cancel_mouse(host);
            SetCursorPos(clip.left + (clip.right - clip.left) / 2,
                         clip.top + (clip.bottom - clip.top) / 2);
            SetCursor(NULL);
        }
    } else if (host->looking) {
        ClipCursor(NULL);
    }
    host->looking = enable;
    if (!enable && pointer_over_client(host)) {
        if (host->suspended) SetCursor(LoadCursorW(NULL, IDC_ARROW));
        else apply_cursor(host);
    }
}

static uint32_t transition_buttons(WindowsHost *host, uint32_t before, uint32_t after, uint64_t now) {
    uint32_t changed = before ^ after;
    for (uint32_t i = 0; changed && i <= ENGINE_TURN_RIGHT; ++i) {
        uint32_t bit = 1u << i;
        if (!(changed & bit)) continue;
        if (!queue(host, i, (after & bit) != 0, now)) after ^= bit;
        changed &= ~bit;
    }
    return after;
}

static void suspend(WindowsHost *host) {
    BOOL suspended = (!host->active && !host->background) || host->minimized || host->sleeping;
    BOOL changed = suspended != host->suspended;
    host->suspended = suspended;
    if (changed || host->raw_mouse)
        mouse_look(host, !suspended && host->raw_mouse && !host->pointer_released);
    if (!changed) return;
    uint64_t now = windows_now_ns();
    if (suspended) {
        transition_buttons(host, host->keyboard | host->controller, 0, now);
        host->keyboard = host->controller = host->navigation = 0;
        memset(host->keys, 0, sizeof(host->keys));
        memset(host->key_counts, 0, sizeof(host->key_counts));
        memset(host->physical_keys, 0, sizeof(host->physical_keys));
        host->fullscreen_enter = 0;
        memset(host->mouse_buttons, 0, sizeof(host->mouse_buttons));
        host->pointer_sent = 0;
        memset(host->touches, 0, sizeof(host->touches));
        memset(host->pads, 0, sizeof(host->pads));
        cancel_mouse(host);
    }
    queue(host, suspended ? ENGINE_SUSPEND : ENGINE_RESUME, 1, now);
}

static int key_action(const WindowsHost *host, WPARAM key) {
    if (host->options->keypad & ENGINE_KEYPAD_KEYS) {
        if (key >= VK_NUMPAD0 && key <= VK_NUMPAD9) return ENGINE_DIGIT_0 + (int)(key - VK_NUMPAD0);
        if (key >= '0' && key <= '9') return ENGINE_DIGIT_0 + (int)(key - '0');
        switch (key) {
        case VK_CONTROL: return ENGINE_CONTROL;
        case 'W': return ENGINE_MOVE_UP;
        case 'A': return ENGINE_MOVE_LEFT;
        case 'S': return ENGINE_MOVE_DOWN;
        case 'D': return ENGINE_MOVE_RIGHT;
        case 'Q': return ENGINE_TURN_LEFT;
        case 'E': return ENGINE_TURN_RIGHT;
        case 'F': case VK_OEM_3: return ENGINE_TOGGLE_WALL;
        }
    } else {
        switch (key) {
        case 'D': return ENGINE_LANE_0;
        case 'F': return ENGINE_LANE_1;
        case 'J': return ENGINE_LANE_2;
        case 'K': return ENGINE_LANE_3;
        case 'W': return ENGINE_TOGGLE_WALL;
        }
    }
    switch (key) {
    case VK_RETURN: return ENGINE_CONFIRM;
    case VK_ESCAPE: return ENGINE_BACK;
    case VK_SPACE: case 'P': return ENGINE_PAUSE;
    case VK_TAB: case 'V': return ENGINE_TOGGLE_STAGE;
    default: return -1;
    }
}

/* Translate the hardware scan position rather than the layout-dependent VK. */
static uint8_t physical_key(WPARAM key, LPARAM data) {
    static const uint8_t scans[] = {
        0, 41, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46, 42, 43,
        20, 26, 8, 21, 23, 28, 24, 12, 18, 19, 47, 48, 40, 224, 4, 22,
        7, 9, 10, 11, 13, 14, 15, 51, 52, 53, 225, 49, 29, 27, 6, 25,
        5, 17, 16, 54, 55, 56, 229, 85, 226, 44, 57, 58, 59, 60, 61, 62,
        63, 64, 65, 66, 67, 83, 71, 95, 96, 97, 86, 92, 93, 94, 87, 89,
        90, 91, 98, 99, 0, 0, 100, 68, 69
    };
    unsigned scan = ((uint32_t)data >> 16) & 0xff;
    if (key == VK_PAUSE) return 72;
    if (!(data & (1L << 24))) {
        if (scan >= 0x64 && scan <= 0x6e) return (uint8_t)(scan - 0x64 + 104); /* F13-F23 */
        if (scan == 0x76) return 115; /* F24 */
        return scan < sizeof(scans) ? scans[scan] : 0;
    }
    switch (scan) {
    case 0x1c: return 88;  /* numpad Enter */
    case 0x1d: return 228; /* right Ctrl */
    case 0x35: return 84;  /* numpad divide */
    case 0x37: return 70;  /* Print Screen */
    case 0x38: return 230; /* right Alt */
    case 0x47: return 74;  /* Home */
    case 0x48: return 82;
    case 0x49: return 75;
    case 0x4b: return 80;
    case 0x4d: return 79;
    case 0x4f: return 77;
    case 0x50: return 81;
    case 0x51: return 78;
    case 0x52: return 73;
    case 0x53: return 76;
    case 0x5b: return 227; /* left Meta */
    case 0x5c: return 231;
    case 0x5d: return 101; /* application menu */
    default: return 0;
    }
}

static BOOL keyboard(WindowsHost *host, UINT message, WPARAM key, LPARAM data) {
    BOOL down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    BOOL repeat = (data & (1L << 30)) != 0;
    BOOL physical = (host->options->keypad & ENGINE_KEYPAD_PHYSICAL) != 0;
    uint8_t usage = physical ? physical_key(key, data) : 0;
    if (!host->suspended && usage && (down != host->physical_keys[usage]) && (!down || !repeat)) {
        if (queue(host, ENGINE_PHYSICAL_KEY | usage, down, message_time()))
            host->physical_keys[usage] = (uint8_t)down;
    }
    // Keep system shortcuts (e.g. Alt+F4) available.
    if (message == WM_SYSKEYDOWN || message == WM_SYSKEYUP) return FALSE;
    if (host->options->ui && key >= VK_LEFT && key <= VK_DOWN) {
        static const uint32_t directions[] = {
            ENGINE_UI_LEFT, ENGINE_UI_UPWARD, ENGINE_UI_RIGHT, ENGINE_UI_DOWNWARD
        };
        if (down && !repeat && !host->suspended)
            queue(host, directions[key - VK_LEFT], 1, message_time());
        return TRUE;
    }
    if (physical) return usage != 0;
    int action = key_action(host, key);
    if (action < 0 || key >= 256) return FALSE;
    uint32_t index = key == VK_CONTROL && (data & (1L << 24)) ? 256 : (uint32_t)key;
    if (host->suspended || down == host->keys[index] || (down && repeat)) return TRUE;
    uint32_t bit = 1u << action, before = host->keyboard | host->controller;
    uint32_t next = down ? host->key_counts[action] + 1u : host->key_counts[action] - 1u;
    uint32_t keys = next ? host->keyboard | bit : host->keyboard & ~bit;
    uint32_t after = keys | host->controller;
    if (before == after || queue(host, (uint32_t)action, (after & bit) != 0, message_time())) {
        host->keys[index] = (uint8_t)down;
        host->key_counts[action] = (uint8_t)next;
        host->keyboard = keys;
    }
    return TRUE;
}

static void poll_physical_pad(WindowsHost *host, DWORD index, const XINPUT_GAMEPAD *pad, uint64_t now) {
    static const WORD masks[] = {
        XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y,
        XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_RIGHT_SHOULDER,
        XINPUT_GAMEPAD_BACK, XINPUT_GAMEPAD_START, XINPUT_GAMEPAD_LEFT_THUMB, XINPUT_GAMEPAD_RIGHT_THUMB,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT
    };
    _Static_assert(XUSER_MAX_COUNT == ENGINE_PHYSICAL_PAD_COUNT && sizeof(masks) / sizeof(*masks) == ENGINE_PAD_BUTTON_COUNT,
                   "physical gamepad control count");
    uint32_t id = (index + 2u) << 8;
    if (!pad) {
        if (host->pads[index].connected && queue(host, ENGINE_PHYSICAL_DISCONNECTED | id, 0, now))
            memset(&host->pads[index], 0, sizeof(host->pads[index]));
        return;
    }
    if (!host->pads[index].connected) {
        if (!queue(host, ENGINE_PHYSICAL_CONNECTED | id, 1, now)) return;
        host->pads[index].connected = TRUE;
    }
    for (uint32_t i = 0; i < ENGINE_PAD_BUTTON_COUNT; ++i) {
        uint32_t bit = 1u << i;
        BOOL down = (pad->wButtons & masks[i]) != 0;
        if (down != ((host->pads[index].buttons & bit) != 0) &&
            queue(host, ENGINE_PHYSICAL_PAD_BUTTON | id | i, down, now))
            host->pads[index].buttons ^= bit;
    }
    int16_t axes[] = {
        pad->sThumbLX, pad->sThumbLY, pad->sThumbRX, pad->sThumbRY,
        (int16_t)((uint32_t)pad->bLeftTrigger * 32767u / 255u),
        (int16_t)((uint32_t)pad->bRightTrigger * 32767u / 255u)
    };
    for (uint32_t i = 0; i < ENGINE_PAD_AXIS_COUNT; ++i) {
        int16_t value = axes[i] == INT16_MIN ? -INT16_MAX : axes[i];
        if (value != host->pads[index].axes[i] &&
            queue(host, ENGINE_PHYSICAL_PAD_AXIS | id | i, (uint16_t)value, now))
            host->pads[index].axes[i] = value;
    }
}

static void poll_controller(WindowsHost *host) {
    static const WORD pad_buttons[] = {XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B,
        XINPUT_GAMEPAD_Y, XINPUT_GAMEPAD_START, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_RIGHT_SHOULDER};
    static const uint32_t actions[] = {ENGINE_LANE_0, ENGINE_LANE_1, ENGINE_LANE_2, ENGINE_LANE_3,
        ENGINE_CONFIRM, ENGINE_BACK, ENGINE_PAUSE, ENGINE_TOGGLE_STAGE};
    static const uint32_t ui_actions[] = {ENGINE_UI_LEFT, ENGINE_UI_RIGHT,
        ENGINE_UI_UPWARD, ENGINE_UI_DOWNWARD, ENGINE_UI_ACTIVATE};
    if (host->suspended) return;
    uint32_t buttons = 0, nav = 0;
    XINPUT_STATE state;
    uint64_t now = windows_now_ns();
    BOOL physical = (host->options->keypad & ENGINE_KEYPAD_PHYSICAL) != 0;
    for (DWORD index = 0; index < XUSER_MAX_COUNT; ++index) {
        BOOL connected = XInputGetState(index, &state) == ERROR_SUCCESS;
        if (physical) poll_physical_pad(host, index, connected ? &state.Gamepad : NULL, now);
        if (!connected) continue;
        WORD pressed = state.Gamepad.wButtons;
        if (host->options->ui) {
            if (!physical && (pressed & XINPUT_GAMEPAD_B)) buttons |= 1u << ENGINE_BACK;
            SHORT x = state.Gamepad.sThumbLX, y = state.Gamepad.sThumbLY;
            if ((pressed & XINPUT_GAMEPAD_DPAD_LEFT) || x < -16000) nav |= 1;
            if ((pressed & XINPUT_GAMEPAD_DPAD_RIGHT) || x > 16000) nav |= 2;
            if ((pressed & XINPUT_GAMEPAD_DPAD_UP) || y > 16000) nav |= 4;
            if ((pressed & XINPUT_GAMEPAD_DPAD_DOWN) || y < -16000) nav |= 8;
            if (pressed & XINPUT_GAMEPAD_A) nav |= 16;
        } else if (!physical) {
            for (size_t i = 0; i < sizeof(actions) / sizeof(actions[0]); ++i)
                if (pressed & pad_buttons[i]) buttons |= 1u << actions[i];
            if (state.Gamepad.bLeftTrigger >= XINPUT_GAMEPAD_TRIGGER_THRESHOLD)
                buttons |= 1u << ENGINE_TOGGLE_WALL;
        }
    }
    uint32_t held = transition_buttons(host, host->keyboard | host->controller,
                                       host->keyboard | buttons, now);
    host->controller = (held & ~host->keyboard) | (buttons & host->keyboard);
    for (uint32_t i = 0; i < 5; ++i)
        if ((nav & ~host->navigation) & (1u << i)) queue(host, ui_actions[i], 1, now);
    host->navigation = nav;
}

static BOOL set_window_style(HWND window, LONG_PTR style) {
    SetLastError(0);
    return SetWindowLongPtrW(window, GWL_STYLE, style) || GetLastError() == 0;
}

static BOOL cover_monitor(HWND window, HMONITOR monitor) {
    MONITORINFO info = {.cbSize = sizeof(info)};
    if (!GetMonitorInfoW(monitor, &info)) return FALSE;
    RECT rect = info.rcMonitor;
    return SetWindowPos(window, NULL, rect.left, rect.top, rect.right - rect.left,
                        rect.bottom - rect.top, SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
}

static void update_fullscreen_bounds(WindowsHost *host, HMONITOR monitor) {
    host->fullscreen_transition = TRUE;
    cover_monitor(host->window, monitor);
    host->fullscreen_transition = FALSE;
}

static void toggle_fullscreen(WindowsHost *host) {
    HWND window = host->window;
    if (host->fullscreen_transition || host->suspended || host->minimized) return;
    host->fullscreen_transition = TRUE;
    if (host->fullscreen) {
        // Restore placement with the normal style in effect. Placement restores
        // maximization itself, including the window's saved normal rectangle.
        if (set_window_style(window, host->windowed_style & ~(LONG_PTR)WS_MAXIMIZE)) {
            if (SetWindowPlacement(window, &host->windowed_placement)) {
                host->fullscreen = FALSE;
                SetWindowPos(window, NULL, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE |
                             SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            } else {
                set_window_style(window, (host->windowed_style &
                    ~(LONG_PTR)(WS_OVERLAPPEDWINDOW | WS_MAXIMIZE)) | WS_POPUP);
                cover_monitor(window, MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST));
            }
        }
    } else {
        HMONITOR monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        host->windowed_placement.length = sizeof(host->windowed_placement);
        host->windowed_style = GetWindowLongPtrW(window, GWL_STYLE);
        LONG_PTR borderless = (host->windowed_style &
                              ~(LONG_PTR)(WS_OVERLAPPEDWINDOW | WS_MAXIMIZE)) | WS_POPUP;
        if (monitor && GetWindowPlacement(window, &host->windowed_placement) &&
            set_window_style(window, borderless)) {
            if (cover_monitor(window, monitor)) {
                host->fullscreen = TRUE;
            } else {
                set_window_style(window, host->windowed_style & ~(LONG_PTR)WS_MAXIMIZE);
                SetWindowPlacement(window, &host->windowed_placement);
                SetWindowPos(window, NULL, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE |
                             SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
            }
        }
    }
    host->fullscreen_transition = FALSE;
    resize(host);
}

static BOOL fullscreen_shortcut(WindowsHost *host, UINT message, WPARAM key, LPARAM data) {
    BOOL down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    BOOL repeat = (data & (1L << 30)) != 0;
    if (key == VK_F11) {
        if (down && !repeat) toggle_fullscreen(host);
        return TRUE;
    }
    if (key != VK_RETURN) return FALSE;
    // Distinguish the main Enter and keypad Enter and consume the matching
    // release even if the user releases Alt first.
    uint8_t enter = (data & (1L << 24)) ? 2 : 1;
    if (host->fullscreen_enter & enter) {
        if (!down) host->fullscreen_enter &= (uint8_t)~enter;
        return TRUE;
    }
    if (message == WM_SYSKEYDOWN && !repeat && (data & (1L << 29)) &&
        !(GetKeyState(VK_CONTROL) & 0x8000)) {
        host->fullscreen_enter |= enter;
        toggle_fullscreen(host);
        return TRUE;
    }
    return FALSE;
}

static LRESULT CALLBACK window_proc(HWND window, UINT message, WPARAM key, LPARAM data) {
    if (message == WM_NCCREATE) {
        CREATESTRUCTW *create = (CREATESTRUCTW *)data;
        WindowsHost *host = create->lpCreateParams;
        host->window = window;
        SetWindowLongPtrW(window, GWLP_USERDATA, (LONG_PTR)host);
    }
    WindowsHost *host = (WindowsHost *)GetWindowLongPtrW(window, GWLP_USERDATA);
    if (!host) return DefWindowProcW(window, message, key, data);
    switch (message) {
    case WM_CLOSE:
        host->closing = TRUE;
        return 0;
    case WM_ACTIVATE:
        host->active = LOWORD(key) != WA_INACTIVE;
        suspend(host);
        return 0;
    case WM_SIZE:
        host->minimized = key == SIZE_MINIMIZED;
        resize(host);
        suspend(host);
        return 0;
    case WM_MOVE:
        if (host->looking) mouse_look(host, TRUE);
        break;
    case WM_DISPLAYCHANGE:
        if (host->fullscreen && !host->fullscreen_transition && !host->minimized)
            update_fullscreen_bounds(host, MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST));
        break;
    case WM_DPICHANGED: {
        if (host->fullscreen_transition) return 0;
        const RECT *rect = (const RECT *)data;
        if (host->fullscreen) {
            if (!host->minimized)
                update_fullscreen_bounds(host, MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST));
            return 0;
        }
        SetWindowPos(window, NULL, rect->left, rect->top, rect->right - rect->left,
                     rect->bottom - rect->top, SWP_NOACTIVATE | SWP_NOZORDER);
        return 0;
    }
    case WM_POWERBROADCAST:
        if (key == PBT_APMSUSPEND || key == PBT_APMRESUMEAUTOMATIC) {
            host->sleeping = key == PBT_APMSUSPEND;
            suspend(host);
            return TRUE;
        }
        break;
    case WM_KEYDOWN:
    case WM_KEYUP:
    case WM_SYSKEYDOWN:
    case WM_SYSKEYUP:
        if (host->background) return 0;
        if (fullscreen_shortcut(host, message, key, data) || keyboard(host, message, key, data))
            return 0;
        break;
    case WM_SYSCHAR:
        // TranslateMessage generates this for Alt+Enter ahead of key dispatch.
        if (key == VK_RETURN && (data & (1L << 29)) && !(GetKeyState(VK_CONTROL) & 0x8000))
            return 0;
        break;
    case WM_MOUSEWHEEL:
    case WM_MOUSEHWHEEL:
        if (host->background) return 0;
        wheel(host, message, key, data);
        return 0;
    case WM_POINTERDOWN:
    case WM_POINTERUPDATE:
    case WM_POINTERUP:
    case WM_POINTERCAPTURECHANGED:
        if (!host->background) touch(host, message, key, data);
        break;
    case WM_RBUTTONDOWN:
    case WM_RBUTTONUP:
    case WM_MBUTTONDOWN:
    case WM_MBUTTONUP:
    case WM_LBUTTONDOWN:
    case WM_LBUTTONUP:
    case WM_MOUSEMOVE:
        if (host->background) return 0;
        if (message != WM_MOUSEMOVE && !emulated_mouse() && !host->suspended &&
            (host->options->keypad & ENGINE_KEYPAD_PHYSICAL)) {
            /* The click's own position precedes its button. */
            track_pointer(host, (POINT){GET_X_LPARAM(data), GET_Y_LPARAM(data)}, TRUE);
            uint32_t button = message == WM_LBUTTONDOWN || message == WM_LBUTTONUP ? 0u :
                              message == WM_RBUTTONDOWN || message == WM_RBUTTONUP ? 1u : 2u;
            BOOL down = message == WM_LBUTTONDOWN || message == WM_RBUTTONDOWN || message == WM_MBUTTONDOWN;
            if (down != host->mouse_buttons[button] &&
                queue(host, ENGINE_PHYSICAL_MOUSE | button, down, message_time())) {
                host->mouse_buttons[button] = (uint8_t)down;
                if (down) SetCapture(window);
                else if (!host->mouse_buttons[0] && !host->mouse_buttons[1] &&
                         !host->mouse_buttons[2] && GetCapture() == window && !host->mouse_down)
                    ReleaseCapture();
            }
        }
        if (message != WM_LBUTTONDOWN && message != WM_LBUTTONUP && message != WM_MOUSEMOVE) break;
        if (host->options->ui && !host->looking && !host->suspended) {
            EngineRenderViewport viewport = engine_host_render_viewport(
                host->width, host->height, host->render_width, host->render_height);
            int px = GET_X_LPARAM(data) - (int)viewport.x;
            int py = GET_Y_LPARAM(data) - (int)viewport.y;
            BOOL inside = px >= 0 && py >= 0 &&
                (uint32_t)px < viewport.width && (uint32_t)py < viewport.height;
            if (host->render_width && !inside && !host->mouse_down) {
                // The bars are outside the game's UI. Preserve pointer capture
                // during a drag so the matching release can cancel the gesture.
                if (host->mouse_inside)
                    queue(host, ENGINE_UI_CANCEL, 0, message_time());
                host->mouse_inside = FALSE;
                return 0;
            }
            if (!host->mouse_inside) {
                TRACKMOUSEEVENT tracking = {sizeof(tracking), TME_LEAVE, window, 0};
                host->mouse_inside = TrackMouseEvent(&tracking);
            }
            uint32_t action = ENGINE_UI_MOVE;
            if (message == WM_LBUTTONDOWN) {
                action = ENGINE_UI_DOWN;
                host->mouse_down = TRUE;
                SetCapture(window);
            } else if (message == WM_LBUTTONUP) {
                action = ENGINE_UI_UP;
                host->mouse_down = FALSE;
                if (GetCapture() == window && !host->mouse_buttons[1] && !host->mouse_buttons[2])
                    ReleaseCapture();
            }
            if (action == ENGINE_UI_UP && !inside) action = ENGINE_UI_CANCEL;
            uint32_t x = normalized_axis(px, viewport.width);
            uint32_t y = normalized_axis(py, viewport.height);
            queue(host, action, x | (y << 16), message_time());
            return 0;
        }
        break;
    case WM_MOUSELEAVE:
        if (!host->mouse_down) cancel_mouse(host);
        else host->mouse_inside = FALSE;
        return 0;
    case WM_CAPTURECHANGED:
        for (uint32_t button = 0; button < 3; ++button) {
            if (host->mouse_buttons[button]) {
                queue(host, ENGINE_PHYSICAL_MOUSE | button, 0, windows_now_ns());
                host->mouse_buttons[button] = 0;
            }
        }
        if (host->mouse_down) cancel_mouse(host);
        return 0;
    case WM_SETCURSOR:
        if (host->background) return TRUE;
        if (!host->suspended && LOWORD(data) == HTCLIENT) {
            apply_cursor(host);
            return TRUE;
        }
        break;
    case WM_INPUT:
        if (host->looking) {
            RAWINPUT input;
            UINT size = sizeof(input);
            if (GetRawInputData((HRAWINPUT)data, RID_INPUT, &input, &size, sizeof(RAWINPUTHEADER)) != (UINT)-1 &&
                input.header.dwType == RIM_TYPEMOUSE && !(input.data.mouse.usFlags & MOUSE_MOVE_ABSOLUTE)) {
                LONG x = input.data.mouse.lLastX, y = input.data.mouse.lLastY;
                if (x || y)
                    queue(host, ENGINE_UI_LOOK, signed_axis(x) | ((uint32_t)signed_axis(y) << 16), message_time());
            }
        }
        break;
    case WM_PAINT:
        ValidateRect(window, NULL);
        return 0;
    }
    return DefWindowProcW(window, message, key, data);
}

static int32_t offscreen(WindowsHost *host, const EngineApp *app, void *renderer) {
    const EngineOptions *options = host->options;
    EngineStats *stats = host->stats;
    float pcm[TICK_AUDIO * 2] = {0};
    uint32_t block = options->audio_frames ? options->audio_frames : DEFAULT_AUDIO_BLOCK;
    host->width = options->width;
    host->height = options->height;
    while (!options->max_frames || stats->frames < options->max_frames) {
        const uint64_t start_sample = stats->frames * TICK_AUDIO;
        EngineSample *sample = sample_at(host);
        EngineFrame frame = {0};
        EngineEvent initial = {0, ENGINE_UI_RESIZE, packed_extent(host->width, host->height)};
        uint32_t initial_count = options->ui && stats->frames == 0;
        uint64_t start = windows_now_ns();
        int32_t result = app->update(app->game, samples_to_ns(start_sample),
                                     initial_count ? &initial : NULL, initial_count, 1, &frame);
        if (result <= 0) return result;
        uint64_t update = windows_now_ns();
        if (engine_windows_renderer_draw_frame(renderer, &frame, host->width, host->height, stats->frames) < 0)
            return HOST_RENDER;
        record_frame(host, sample, start, update, windows_now_ns());
        if (options->capture_path && options->capture_frame_plus_one == stats->frames &&
            engine_windows_renderer_capture(renderer, options->capture_path) < 0)
            return HOST_CAPTURE;
        uint32_t frames = TICK_AUDIO;
        if (frame.end_sample_plus_one) {
            uint64_t end = frame.end_sample_plus_one - 1;
            if (end <= start_sample) frames = 0;
            else if (end - start_sample < frames) frames = (uint32_t)(end - start_sample);
        }
        for (uint32_t i = 0; app->mix && i < frames;) {
            uint64_t pos = start_sample + i;
            if (i && frame.next_event_sample == pos) {
                result = app->update(app->game, samples_to_ns(pos), NULL, 0, 0, &frame);
                if (result <= 0) return result;
            }
            uint32_t count = frames - i < block ? frames - i : block;
            if (frame.next_event_sample > pos && frame.next_event_sample - pos < count)
                count = (uint32_t)(frame.next_event_sample - pos);
            uint64_t mix_start = sample ? windows_now_ns() : 0;
            app->mix(app->audio, pcm, count, samples_to_ns(pos));
            if (sample) {
                uint64_t elapsed = windows_now_ns() - mix_start;
                sample->audio_ns += elapsed;
                ++sample->audio_calls;
                if (elapsed > sample->audio_max_ns) sample->audio_max_ns = elapsed;
                sample->audio_frames += count;
            }
            stats->audio_frames += count;
            i += count;
        }
    }
    return 0;
}

static void wait_for_frame(HANDLE timer, uint64_t remaining_ns) {
    if (timer) {
        LARGE_INTEGER due = {.QuadPart = -(LONGLONG)((remaining_ns + 99) / 100)};
        if (SetWaitableTimer(timer, &due, 0, NULL, NULL, FALSE) &&
            MsgWaitForMultipleObjectsEx(1, &timer, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) != WAIT_FAILED)
            return;
    }
    DWORD wait_ms = (DWORD)((remaining_ns + 999999) / 1000000);
    MsgWaitForMultipleObjectsEx(0, NULL, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
}

static int32_t interactive(WindowsHost *host, const EngineApp *app, void *renderer) {
    const EngineOptions *options = host->options;
    EngineStats *stats = host->stats;
    WindowsAudio *audio = NULL;
    HANDLE frame_timer = CreateWaitableTimerExW(NULL, NULL, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                                                 TIMER_MODIFY_STATE | SYNCHRONIZE);
    const uint64_t frame_ns = 1000000000ull / TICK_HZ;
    uint64_t deadline = 0;
    int32_t status = 0;
    while (!options->max_frames || stats->frames < options->max_frames) {
        MSG message;
        while (PeekMessageW(&message, NULL, 0, 0, PM_REMOVE)) {
            if (message.message == WM_QUIT) host->closing = TRUE;
            else {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        uint64_t now = windows_now_ns();
        if (host->closing) {
            EngineFrame frame = {0};
            queue(host, ENGINE_QUIT, 1, now);
            status = update_interactive(host, app, now, FALSE, &frame);
            if (status > 0) status = 0;
            break;
        }
        if (host->suspended || windows_audio_failed(audio)) {
            if (audio) {
                BOOL failed = windows_audio_stop(audio, stats);
                audio = NULL;
                if (failed && !host->suspended) {
                    status = HOST_AUDIO;
                    break;
                }
            }
        }
        BOOL present = !host->suspended && host->width && host->height;
        if (now < deadline && present) {
            wait_for_frame(frame_timer, deadline - now);
            continue;
        }
        if (present && !host->background) {
            poll_controller(host);
            poll_pointer(host);
        }
        if (present || host->event_count) {
            if (present)
                engine_windows_renderer_timing(renderer, options->samples, stats->profile_count, NULL);
            EngineSample *sample = present ? sample_at(host) : NULL;
            EngineFrame frame = {0};
            uint64_t start = windows_now_ns();
            int32_t result = update_interactive(host, app, start, present, &frame);
            if (result <= 0) {
                status = result;
                break;
            }
            uint64_t update = windows_now_ns();
            if (present) {
                if (app->mix && !audio) {
                    audio = windows_audio_start(app, options->audio_frames, host->background);
                    if (!audio) {
                        status = HOST_AUDIO;
                        break;
                    }
                }
                if (engine_windows_renderer_draw_at_resolution(renderer, &frame, host->width, host->height,
                        host->render_width, host->render_height, stats->frames) < 0) {
                    status = HOST_RENDER;
                    break;
                }
                record_frame(host, sample, start, update, windows_now_ns());
                if (options->capture_path && options->capture_frame_plus_one == stats->frames &&
                    engine_windows_renderer_capture(renderer, options->capture_path) < 0) {
                    status = HOST_CAPTURE;
                    break;
                }
            }
        }
        if (present) {
            // Keep the QPC cadence through short wakeup delays. After a missed
            // frame's worth of time, resume from now instead of catching up.
            deadline = (deadline && now - deadline < frame_ns ? deadline : now) + frame_ns;
        } else {
            deadline = 0;
            MsgWaitForMultipleObjectsEx(0, NULL, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    if (frame_timer) CloseHandle(frame_timer);
    if (windows_audio_stop(audio, stats) && status == 0 && !host->suspended)
        status = HOST_AUDIO;
    if (host->background && status == 0 && !stats->audio_frames) status = HOST_AUDIO;
    return status;
}

/* False over SSH or from a service, where a window has no surface to present. */
static BOOL desktop_visible(void) {
    USEROBJECTFLAGS flags = {0};
    HWINSTA station = GetProcessWindowStation();
    return station && GetUserObjectInformationW(station, UOI_FLAGS, &flags, sizeof(flags), NULL) &&
           (flags.dwFlags & WSF_VISIBLE);
}

int32_t engine_host_run(const EngineApp *app, const EngineOptions *options, EngineStats *stats) {
    if (!app || !options || !stats || app->abi != ENGINE_ABI || app->size != sizeof(*app) ||
        !app->update || !options->width || !options->height || options->width > 16384 ||
        options->height > 16384 || options->offscreen > 2 || options->hdr == ENGINE_HDR_ON ||
        options->hdr_capture_path || options->metal_trace_path) {
        fprintf(stderr, "Windows host requires valid dimensions and SDR output. HDR and Metal tracing are unavailable.\n");
        return HOST_INVALID;
    }
    WindowsHost host = {0};
    host.options = options;
    host.stats = stats;
    host.background = options->offscreen == 2;
    if (host.background && !app->mix) return HOST_AUDIO;
    host.suspended = TRUE;
    *stats = (EngineStats){0};
    stats->headroom = stats->potential_headroom = 1;
    HINSTANCE instance = GetModuleHandleW(NULL);
    WNDCLASSW window_class = {0};
    window_class.lpfnWndProc = window_proc;
    window_class.hInstance = instance;
    window_class.hCursor = LoadCursorW(NULL, IDC_ARROW);
    window_class.lpszClassName = L"RelayEngineWindow";
    BOOL registered = FALSE;
    DPI_AWARENESS_CONTEXT previous_dpi = NULL;
    void *renderer = NULL;
    int32_t result = HOST_WINDOW;
    if (options->offscreen != 1) {
        previous_dpi = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        registered = RegisterClassW(&window_class) != 0;
        if (!registered) goto cleanup;
        WCHAR title[256];
        LPCWSTR name = L"Engine";
        if (options->title && MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, options->title,
                                                  -1, title, sizeof(title) / sizeof(title[0])))
            name = title;
        DWORD window_ex_style = host.background ? WS_EX_NOACTIVATE : 0;
        RECT rect = {0, 0, (LONG)options->width, (LONG)options->height};
        AdjustWindowRectExForDpi(&rect, WS_OVERLAPPEDWINDOW, FALSE, window_ex_style, GetDpiForSystem());
        HWND window = CreateWindowExW(window_ex_style, window_class.lpszClassName, name, WS_OVERLAPPEDWINDOW,
                                     CW_USEDEFAULT, CW_USEDEFAULT, rect.right - rect.left,
                                     rect.bottom - rect.top, NULL, NULL, instance, &host);
        if (!window) {
            host.window = NULL;
            goto cleanup;
        }
        if (options->keypad & ENGINE_KEYPAD_PHYSICAL) {
            /* The game reads contacts itself. Gestures would also scroll and
               right-click for it. */
            GESTURECONFIG gestures = {0, 0, GC_ALLGESTURES};
            SetGestureConfig(window, 0, 1, &gestures, sizeof(gestures));
        }
        if (!host.background && options->ui && (options->keypad & ENGINE_KEYPAD_LOOK)) {
            RAWINPUTDEVICE mouse = {1, 2, 0, window};
            host.raw_mouse = RegisterRawInputDevices(&mouse, 1, sizeof(mouse));
            if (!host.raw_mouse) goto cleanup;
        }
        resize(&host);
    }
    result = HOST_RENDER;
    // A device test without a desktop still draws on the adapter, into memory.
    BOOL surfaceless = host.background && !desktop_visible();
    if (surfaceless) fprintf(stderr, "Windows host has no desktop. Rendering without a window surface.\n");
    renderer = engine_windows_renderer_new(surfaceless ? NULL : host.window, options);
    if (!renderer) goto cleanup;
    if (host.window) {
        // A device test uses a real GPU surface without taking focus or live input.
        if (!host.background) ShowWindow(host.window, SW_SHOW);
        host.active = GetActiveWindow() == host.window;
        suspend(&host);
    }
    result = host.window ? interactive(&host, app, renderer) : offscreen(&host, app, renderer);
    if (!result && options->capture_path) {
        if (options->capture_frame_plus_one > stats->frames ||
            (!options->capture_frame_plus_one &&
             engine_windows_renderer_capture(renderer, options->capture_path) < 0))
            result = HOST_CAPTURE;
    }
    size_t count = stats->frames < TIMING_WINDOW ? (size_t)stats->frames : TIMING_WINDOW;
    if (count) {
        qsort(host.times, count, sizeof(host.times[0]), compare_ns);
        stats->cpu_p95_ns = host.times[(count * 95 + 99) / 100 - 1];
        stats->cpu_p99_ns = host.times[(count * 99 + 99) / 100 - 1];
    }
    engine_windows_renderer_timing(renderer, options->samples, stats->profile_count, stats);

cleanup:
    if (renderer) engine_windows_renderer_drop(renderer);
    host.suspended = TRUE;
    if (host.window) mouse_look(&host, FALSE);
    if (host.raw_mouse) {
        RAWINPUTDEVICE mouse = {1, 2, RIDEV_REMOVE, NULL};
        RegisterRawInputDevices(&mouse, 1, sizeof(mouse));
    }
    if (host.window) DestroyWindow(host.window);
    if (registered) UnregisterClassW(window_class.lpszClassName, instance);
    if (previous_dpi) SetThreadDpiAwarenessContext(previous_dpi);
    if (result == HOST_WINDOW)
        fprintf(stderr, "Windows host could not open the game window or initialize input.\n");
    return result;
}
