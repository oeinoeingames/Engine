//! Host-agnostic 2D raster and frame allocation primitives. No global state.
const std = @import("std");
const builtin = @import("builtin");
const Rect = extern struct { x: i32, y: i32, w: i32, h: i32 };
const Command = extern struct {
    pixels: ?[*]align(1) const u32,
    key: u64,
    revision: u32,
    pitch: u32,
    height: u32,
    tint: u32,
    source: Rect,
    dest: Rect,
    clip: Rect,
    flags: u32,
    order: u32,
};

fn channel(color: u32, comptime shift: u5) u32 {
    return (color >> shift) & 255;
}

inline fn tint(pixel: u32, color: u32) u32 {
    if (color == 0xffffffff) return pixel;
    var out: u32 = 0;
    inline for (.{ 0, 8, 16, 24 }) |s| {
        out |= ((channel(pixel, s) * channel(color, s) + 127) / 255) << s;
    }
    return out;
}

// Both surfaces use straight alpha. Keep coverage at 16-bit precision until rounding.
inline fn over(fg: u32, bg: u32) u32 {
    const a = fg >> 24;
    if (a == 255 or bg >> 24 == 0) return fg;
    if (a == 0) return bg;
    if (bg >> 24 == 255) {
        // Opaque background: the same results as below without a division.
        var blended: u32 = 0xff000000;
        inline for (.{ 0, 8, 16 }) |s| {
            blended |= (((a * channel(fg, s) + (255 - a) * channel(bg, s) + 127) * 0x8081) >> 23) << s;
        }
        return blended;
    }
    const wa = a * 255;
    const wb = (bg >> 24) * (255 - a);
    const total = wa + wb;
    var out = ((total + 127) / 255) << 24;
    inline for (.{ 0, 8, 16 }) |s| {
        out |= ((wa * channel(fg, s) + wb * channel(bg, s) + total / 2) / total) << s;
    }
    return out;
}

// (SrcAlpha, One) on straight-alpha surfaces. Over an opaque pixel this is
// exact. A translucent one cannot hold pure light, so its coverage rises to the
// brightest premultiplied channel.
fn add(fg: u32, bg: u32) u32 {
    const a = fg >> 24;
    if (a == 0) return bg;
    const b = bg >> 24;
    var light: [3]u32 = undefined;
    var cover = b;
    inline for (.{ 0, 8, 16 }, &light) |s, *v| {
        v.* = @min(255, (b * channel(bg, s) + a * channel(fg, s) + 127) / 255);
        cover = @max(cover, v.*);
    }
    if (cover == 0) return bg;
    var out = cover << 24;
    inline for (.{ 0, 8, 16 }, light) |s, v| {
        out |= ((v * 255 + cover / 2) / cover) << s;
    }
    return out;
}

const lanes = 8;
const Pixels = @Vector(lanes, u32);

fn splat(value: u32) Pixels {
    return @splat(value);
}

fn channels(pixels: Pixels, comptime shift: u5) Pixels {
    return (pixels >> @splat(shift)) & splat(255);
}

// Same results as tint() and over(), several pixels at a time.
inline fn tintMany(pixels: Pixels, color: u32) Pixels {
    var out = splat(0);
    inline for (.{ 0, 8, 16, 24 }) |s| {
        // Exact division by 255 for every product of two channels.
        const scaled = (channels(pixels, s) * splat(channel(color, s)) + splat(127)) * splat(0x8081);
        out |= (scaled >> @splat(23)) << @splat(s);
    }
    return out;
}

inline fn overMany(fg: Pixels, bg: Pixels) Pixels {
    const a = fg >> @splat(24);
    const b = bg >> @splat(24);
    if (@reduce(.Or, a) == 0) return @select(u32, b == splat(0), fg, bg);
    if (@reduce(.And, a) == 255 or @reduce(.Or, b) == 0) return fg;
    if (@reduce(.And, b) == 255) {
        // Opaque background, the common case: the same results without a division.
        const keep = splat(255) - a;
        var blended = splat(0xff000000);
        inline for (.{ 0, 8, 16 }) |s| {
            const scaled = (a * channels(fg, s) + keep * channels(bg, s) + splat(127)) * splat(0x8081);
            blended |= (scaled >> @splat(23)) << @splat(s);
        }
        return blended;
    }
    const wa = a * splat(255);
    const wb = b * (splat(255) - a);
    const total = @max(wa + wb, splat(1));
    var out = ((total + splat(127)) / splat(255)) << @splat(24);
    // Sums stay below 2^24 and quotients below 256, so f32 division truncates exactly.
    const divisor: @Vector(lanes, f32) = @floatFromInt(total);
    inline for (.{ 0, 8, 16 }) |s| {
        const sum = wa * channels(fg, s) + wb * channels(bg, s) + (total >> @splat(1));
        const quotient = @as(@Vector(lanes, f32), @floatFromInt(sum)) / divisor;
        out |= @as(Pixels, @intFromFloat(quotient)) << @splat(s);
    }
    out = @select(u32, a == splat(0), bg, out);
    return @select(u32, (a == splat(255)) | (b == splat(0)), fg, out);
}

// Same results as add(), several pixels at a time.
fn addMany(fg: Pixels, bg: Pixels) Pixels {
    const a = fg >> @splat(24);
    if (@reduce(.And, bg >> @splat(24)) == 255) {
        var out = splat(0xff000000);
        inline for (.{ 0, 8, 16 }) |s| {
            const scaled = (a * channels(fg, s) + splat(127)) * splat(0x8081);
            out |= @min(splat(255), channels(bg, s) + (scaled >> @splat(23))) << @splat(s);
        }
        return out;
    }
    var out: [lanes]u32 = undefined;
    const front: [lanes]u32 = fg;
    const back: [lanes]u32 = bg;
    for (&out, front, back) |*o, f, b| o.* = add(f, b);
    return out;
}

inline fn blend(comptime additive: bool, fg: u32, bg: u32) u32 {
    return if (additive) add(fg, bg) else over(fg, bg);
}

inline fn blendMany(comptime additive: bool, fg: Pixels, bg: Pixels) Pixels {
    return if (additive) addMany(fg, bg) else overMany(fg, bg);
}

// Steps through texel() for consecutive columns without dividing each time.
const Columns = struct {
    whole: i64,
    part: i64,
    size: i64,
    step: i64,
    step_part: i64,
    start: i64,
    sign: i64,

    fn init(first: i64, d: Rect, s: Rect, flip: bool) Columns {
        const at = (first - d.x) * s.w;
        return .{
            .whole = @divTrunc(at, d.w),
            .part = @rem(at, d.w),
            .size = d.w,
            .step = @divTrunc(s.w, d.w),
            .step_part = @rem(s.w, d.w),
            .start = if (flip) @as(i64, s.x) + s.w - 1 else s.x,
            .sign = if (flip) -1 else 1,
        };
    }

    fn next(self: *Columns) usize {
        const column: usize = @intCast(self.start + self.sign * self.whole);
        self.whole += self.step;
        self.part += self.step_part;
        if (self.part >= self.size) {
            self.part -= self.size;
            self.whole += 1;
        }
        return column;
    }
};

fn texel(i: i64, offset: i32, size: i32, src: i32, len: i32, flip: bool) usize {
    const u = @divTrunc((i - offset) * len, size);
    return @intCast(@as(i64, src) + (if (flip) len - 1 - u else u));
}

const MAX_TAPS = 8;
const Mode = enum { nearest, bilinear, box };
const Tap = struct { index: i64, weight: f32 };
const CACHED_COLUMNS = 512; // wider filtered blits compute taps per pixel
const ColumnTaps = struct { count: usize, taps: [MAX_TAPS]Tap };

fn clampI(v: i64, lo: i64, hi: i64) i64 {
    return @max(lo, @min(v, hi));
}

// A general 2D blit samples with nearest filtering only when it is lossless:
// an exact 1:1 copy or an integer magnification, where every destination pixel
// maps to one whole source texel. Non-integer magnification blends its two
// neighbours (bilinear), and any minification averages the footprint it covers
// (box), so scaled sprites stay smooth instead of turning blocky or dropping
// texels the way nearest filtering does. The GPU does this for free; a CPU
// overlay has to do it here or the whole UI reads as pixelated.
fn pickMode(ssize: i32, dsize: i32) Mode {
    if (ssize > dsize) return .box;
    if (@rem(dsize, ssize) == 0) return .nearest;
    return .bilinear;
}

// Source taps and weights (summing to one) that one output pixel reads along an
// axis. `out_off` is the pixel's offset from the destination's origin.
fn axisTaps(mode: Mode, out_off: i64, ssize: i32, dsize: i32, flip: bool, taps: *[MAX_TAPS]Tap) usize {
    const hi: i64 = @as(i64, ssize) - 1;
    if (mode == .nearest) {
        const u = @divTrunc(out_off * @as(i64, ssize), @as(i64, dsize));
        const idx = if (flip) @as(i64, ssize) - 1 - u else u;
        taps[0] = .{ .index = clampI(idx, 0, hi), .weight = 1.0 };
        return 1;
    }
    const size_f: f32 = @floatFromInt(ssize);
    const footprint: f32 = size_f / @as(f32, @floatFromInt(dsize));
    var pos: f32 = (@as(f32, @floatFromInt(out_off)) + 0.5) * footprint;
    if (flip) pos = size_f - pos;
    if (mode == .bilinear) {
        const t = pos - 0.5;
        const base = @floor(t);
        const frac: f32 = t - base;
        const idx0: i64 = @intFromFloat(base);
        taps[0] = .{ .index = clampI(idx0, 0, hi), .weight = 1.0 - frac };
        taps[1] = .{ .index = clampI(idx0 + 1, 0, hi), .weight = frac };
        return 2;
    }
    var n: usize = @intFromFloat(@ceil(footprint));
    if (n < 2) n = 2;
    if (n > MAX_TAPS) n = MAX_TAPS;
    const n_f: f32 = @floatFromInt(n);
    const stride = footprint / n_f;
    const weight: f32 = 1.0 / n_f;
    const start = pos - footprint * 0.5 + stride * 0.5;
    var k: usize = 0;
    while (k < n) : (k += 1) {
        const p = start + stride * @as(f32, @floatFromInt(k));
        taps[k] = .{ .index = clampI(@intFromFloat(@floor(p)), 0, hi), .weight = weight };
    }
    return n;
}

// Round a non-negative channel to a byte. Wasm and baseline x86 have no
// round-half-away instruction, and the library calls dominated filtered blits.
inline fn toByte(v: f32) u32 {
    if (comptime builtin.cpu.arch.isWasm() or builtin.cpu.arch.isX86()) return @intFromFloat(if (v < 254.5) v + 0.5 else 255.0);
    return @intFromFloat(@round(@min(v, 255.0)));
}

// Blend the tapped texels with alpha premultiplied, so a transparent texel's
// colour never bleeds into a scaled edge. Returns straight alpha again.
fn sampleTaps(src: [*]align(1) const u32, pitch: u32, sx: i32, sy: i32, tx: []const Tap, ty: []const Tap) u32 {
    // Flat areas are common in stretched UI art: identical taps average to themselves.
    const first = src[@as(usize, @intCast(@as(i64, sy) + ty[0].index)) * pitch + @as(usize, @intCast(@as(i64, sx) + tx[0].index))];
    const flat = scan: for (ty) |yt| {
        const base = @as(usize, @intCast(@as(i64, sy) + yt.index)) * pitch;
        for (tx) |xt| {
            if (src[base + @as(usize, @intCast(@as(i64, sx) + xt.index))] != first) break :scan false;
        }
    } else true;
    if (flat) return if (first >> 24 == 0) 0 else first;
    // Lanes: r, g, b, a. One vector operation per tap where SIMD is available.
    var sum: @Vector(4, f32) = @splat(0);
    for (ty) |yt| {
        const base = @as(usize, @intCast(@as(i64, sy) + yt.index)) * pitch;
        for (tx) |xt| {
            const p = src[base + @as(usize, @intCast(@as(i64, sx) + xt.index))];
            const w = xt.weight * yt.weight;
            // Widen the four bytes at once, then weight (r, g, b, 1) by a * w.
            const bytes: @Vector(4, u8) = @bitCast(p);
            const wide: @Vector(4, u32) = bytes;
            var rgb1: @Vector(4, f32) = @floatFromInt(wide);
            const aw = rgb1[3] * w;
            rgb1[3] = 1;
            sum += rgb1 * @as(@Vector(4, f32), @splat(aw));
        }
    }
    const ca = sum[3];
    if (ca <= 0.0) return 0;
    const inv = 1.0 / ca;
    const r = toByte(sum[0] * inv);
    const g = toByte(sum[1] * inv);
    const b = toByte(sum[2] * inv);
    const a = toByte(ca);
    return r | (g << 8) | (b << 16) | (a << 24);
}

fn fill(comptime additive: bool, row: []u32, color: u32) void {
    if (!additive and color >> 24 == 255) return @memset(row, color);
    // Blending a fully transparent colour only matters over transparent pixels.
    var i: usize = 0;
    while (i + lanes <= row.len) : (i += lanes) {
        row[i..][0..lanes].* = blendMany(additive, splat(color), row[i..][0..lanes].*);
    }
    for (row[i..]) |*p| p.* = blend(additive, color, p.*);
}

const UNIFORM_LIMIT = 4096; // texels worth scanning before a filtered blit

// Whether every channel of two texels is at most one step apart.
fn close(a: u32, b: u32) bool {
    inline for (.{ 0, 8, 16, 24 }) |shift| {
        if (@max(channel(a, shift), channel(b, shift)) - @min(channel(a, shift), channel(b, shift)) > 1) return false;
    }
    return true;
}

// The single texel value of a small source rectangle, or null. Texels one step
// from the first count as the same: art exported with a stray alpha of 254 is
// then filled, at most one step from what filtering it would give.
fn uniform(src: [*]align(1) const u32, pitch: u32, r: Rect) ?u32 {
    if (@as(i64, r.w) * r.h > UNIFORM_LIMIT or r.w <= 0 or r.h <= 0) return null;
    var y: usize = @intCast(r.y);
    const first = src[y * pitch + @as(usize, @intCast(r.x))];
    while (y < r.y + r.h) : (y += 1) {
        for (src[y * pitch + @as(usize, @intCast(r.x)) ..][0..@intCast(r.w)]) |pixel| {
            if (pixel != first and !close(pixel, first)) return null;
        }
    }
    return first;
}

const OPAQUE: u32 = 0x200; // Quad flag: every source texel has alpha 255
const ADDITIVE: u32 = 0x400; // Quad flag: add light instead of drawing over
const LINE = 4096; // widest source row and destination span of the opaque path

// Mix two packed colours, two channels per multiply. `w` is 0...256.
inline fn lerp(a: u32, b: u32, w: u32) u32 {
    const rb = ((a & 0x00ff00ff) * (256 - w) + (b & 0x00ff00ff) * w + 0x00800080) >> 8;
    const ga = ((a >> 8) & 0x00ff00ff) * (256 - w) + ((b >> 8) & 0x00ff00ff) * w + 0x00800080;
    return (rb & 0x00ff00ff) | (ga & 0xff00ff00);
}

// The bilinear sample position of one output pixel in 24.8 source coordinates.
fn position(out_off: i64, ssize: i32, dsize: i32) u32 {
    const at = @divTrunc((2 * out_off + 1) * ssize * 256, 2 * @as(i64, dsize)) - 128;
    return @intCast(clampI(at, 0, (@as(i64, ssize) - 1) * 256));
}

// An untinted opaque picture enlarged, such as a video frame over the screen.
// Nothing to blend, so integer arithmetic replaces the general filter: rows are
// mixed once in source space, then stretched.
fn enlarge(dst: [*]u32, width: u32, cmd: Command, x0: i64, y0: i64, x1: i64, y1: i64) void {
    const src = cmd.pixels.?;
    const s = cmd.source;
    const d = cmd.dest;
    const source_width: usize = @intCast(s.w);
    const count: usize = @intCast(x1 - x0);
    var columns: [LINE]u32 = undefined;
    var line: [LINE + 1]u32 = undefined;
    for (columns[0..count], 0..) |*column, i| {
        column.* = position(x0 + @as(i64, @intCast(i)) - d.x, s.w, d.w);
    }
    var y = y0;
    while (y < y1) : (y += 1) {
        const at = position(y - @as(i64, d.y), s.h, d.h);
        const top: usize = at >> 8;
        const bottom = @min(top + 1, @as(usize, @intCast(s.h)) - 1);
        const base = @as(usize, @intCast(s.y)) * cmd.pitch + @as(usize, @intCast(s.x));
        const a = src[base + top * cmd.pitch ..][0..source_width];
        const b = src[base + bottom * cmd.pitch ..][0..source_width];
        for (line[0..source_width], a, b) |*out, p, q| out.* = lerp(p, q, at & 255);
        line[source_width] = line[source_width - 1];
        const begin = @as(usize, @intCast(y)) * width + @as(usize, @intCast(x0));
        for (dst[begin..][0..count], columns[0..count]) |*out, column| {
            out.* = lerp(line[column >> 8], line[(column >> 8) + 1], column & 255);
        }
    }
}

// Rust checks image lengths, bounds and lifetimes once when adding draw calls.
// The ABI object remains immutable until this synchronous batch finishes.
fn draw(comptime additive: bool, dst: [*]u32, width: u32, height: u32, cmd: Command) void {
    const d = cmd.dest;
    const c = cmd.clip;
    const x0: i64 = @max(0, d.x, c.x);
    const y0: i64 = @max(0, d.y, c.y);
    const x1: i64 = @min(@as(i64, width), @as(i64, d.x) + d.w, @as(i64, c.x) + c.w);
    const y1: i64 = @min(@as(i64, height), @as(i64, d.y) + d.h, @as(i64, c.y) + c.h);
    if (x1 <= x0 or y1 <= y0 or cmd.tint >> 24 == 0) return;
    const s = cmd.source;
    const flip_x = cmd.flags & 1 != 0;
    const flip_y = cmd.flags & 2 != 0;
    const mode_x = if (cmd.pixels != null) pickMode(s.w, d.w) else Mode.nearest;
    const mode_y = if (cmd.pixels != null) pickMode(s.h, d.h) else Mode.nearest;
    var filtered = cmd.pixels != null and (mode_x != .nearest or mode_y != .nearest);
    if (!additive and cmd.flags & (OPAQUE | 3) == OPAQUE and cmd.tint == 0xffffffff and mode_x == .bilinear and
        mode_y == .bilinear and s.w <= LINE and x1 - x0 <= LINE)
    {
        enlarge(dst, width, cmd, x0, y0, x1, y1);
        return;
    }
    // A small single-colour source stretched over a large area is just a fill.
    var solid: ?u32 = null;
    if (filtered) {
        if (uniform(cmd.pixels.?, cmd.pitch, s)) |pixel| {
            solid = if (pixel >> 24 == 0) 0 else tint(pixel, cmd.tint);
            filtered = false;
        }
    }
    // Column taps are the same for every row, so compute them once per command.
    var cached: [CACHED_COLUMNS]ColumnTaps = undefined;
    const columns_cached = filtered and x1 - x0 <= CACHED_COLUMNS;
    if (columns_cached) {
        for (cached[0..@intCast(x1 - x0)], 0..) |*column, i| {
            column.count = axisTaps(mode_x, x0 + @as(i64, @intCast(i)) - d.x, s.w, d.w, flip_x, &column.taps);
        }
    }
    var y = y0;
    while (y < y1) : (y += 1) {
        const begin = @as(usize, @intCast(y)) * width + @as(usize, @intCast(x0));
        const row = dst[begin..][0..@intCast(x1 - x0)];
        if (solid) |color| {
            fill(additive, row, color);
        } else if (filtered) {
            const src = cmd.pixels.?;
            var ty: [MAX_TAPS]Tap = undefined;
            const ny = axisTaps(mode_y, y - @as(i64, d.y), s.h, d.h, flip_y, &ty);
            var x = x0;
            var ri: usize = 0;
            while (x < x1) : (x += 1) {
                var fresh: ColumnTaps = undefined;
                const column = if (columns_cached) &cached[ri] else blk: {
                    fresh.count = axisTaps(mode_x, x - @as(i64, d.x), s.w, d.w, flip_x, &fresh.taps);
                    break :blk &fresh;
                };
                const sampled = sampleTaps(src, cmd.pitch, s.x, s.y, column.taps[0..column.count], ty[0..ny]);
                row[ri] = blend(additive, tint(sampled, cmd.tint), row[ri]);
                ri += 1;
            }
        } else if (cmd.pixels) |src| {
            const sy = texel(y, d.y, d.h, s.y, s.h, flip_y);
            const base = sy * cmd.pitch;
            if (!flip_x and d.w == s.w) {
                const line = src[base + @as(usize, @intCast(x0 - d.x + s.x)) ..][0..row.len];
                var i: usize = 0;
                while (i + lanes <= row.len) : (i += lanes) {
                    var fg: Pixels = line[i..][0..lanes].*;
                    if (cmd.tint != 0xffffffff) fg = tintMany(fg, cmd.tint);
                    row[i..][0..lanes].* = blendMany(additive, fg, row[i..][0..lanes].*);
                }
                for (row[i..], line[i..]) |*p, pixel| p.* = blend(additive, tint(pixel, cmd.tint), p.*);
            } else {
                var columns = Columns.init(x0, d, s, flip_x);
                var i: usize = 0;
                while (i + lanes <= row.len) : (i += lanes) {
                    var pixels: [lanes]u32 = undefined;
                    for (&pixels) |*pixel| pixel.* = src[base + columns.next()];
                    var fg: Pixels = pixels;
                    if (cmd.tint != 0xffffffff) fg = tintMany(fg, cmd.tint);
                    row[i..][0..lanes].* = blendMany(additive, fg, row[i..][0..lanes].*);
                }
                for (row[i..]) |*p| p.* = blend(additive, tint(src[base + columns.next()], cmd.tint), p.*);
            }
        } else {
            fill(additive, row, cmd.tint);
        }
    }
}

// Anti-aliased shapes and turned sprites. Every renderer evaluates the same
// expressions at pixel centres; see SHAPE and ROTATED in graphics.rs.
const SHAPE = 0x800;
const TRIANGLE = 0x1000;
const ROTATED = 0x2000;

fn angleOf(flags: u32) f32 {
    return @as(f32, @floatFromInt(flags >> 16)) * (std.math.tau / 65536.0);
}

// Columns x0..x1 still inside after keeping those with |at0 + step * x| <= limit.
const Span = struct {
    lo: f32,
    hi: f32,

    const none: Span = .{ .lo = 1, .hi = 0 };

    fn within(self: *Span, at0: f32, step: f32, limit: f32) void {
        if (@abs(step) < 1e-6) {
            if (@abs(at0) > limit) self.* = none;
            return;
        }
        const a = (-limit - at0) / step;
        const b = (limit - at0) / step;
        self.lo = @max(self.lo, @min(a, b));
        self.hi = @min(self.hi, @max(a, b));
    }

    // Keep at0 + step * x >= least.
    fn atLeast(self: *Span, at0: f32, step: f32, least: f32) void {
        if (@abs(step) < 1e-6) {
            if (at0 < least) self.* = none;
            return;
        }
        const at = (least - at0) / step;
        if (step > 0) self.lo = @max(self.lo, at) else self.hi = @min(self.hi, at);
    }

    // The integer columns inside, clamped to [from, to).
    fn columns(self: Span, from: i64, to: i64) [2]i64 {
        if (!(self.lo <= self.hi)) return .{ from, from };
        const low: f32 = @floatFromInt(from);
        const high: f32 = @floatFromInt(to);
        // Truncate and adjust: baseline x86 and wasm would call a library to round.
        const lo = std.math.clamp(self.lo, low, high);
        const hi = std.math.clamp(self.hi, low - 1, high - 1);
        var a: i64 = @intFromFloat(lo);
        if (@as(f32, @floatFromInt(a)) < lo) a += 1;
        var b: i64 = @intFromFloat(hi);
        if (@as(f32, @floatFromInt(b)) > hi) b -= 1;
        return .{ a, @max(a, b + 1) };
    }
};

fn covered(color: u32, coverage: f32) u32 {
    const part = toByte(std.math.clamp(coverage, 0, 1) * 255.0);
    return (color & 0xffffff) | ((((color >> 24) * part + 127) / 255) << 24);
}

// The same expressions eight columns at a time. Runs shorter than a group go
// through a copy, so nothing past the span is read or written.
const Floats = @Vector(lanes, f32);

inline fn many(v: f32) Floats {
    return @splat(v);
}

inline fn columnsFrom(x: i64) Floats {
    const steps: Floats = .{ 0, 1, 2, 3, 4, 5, 6, 7 };
    return many(@floatFromInt(x)) + steps;
}

// toByte for a group; `v` is never negative.
inline fn toBytes(v: Floats) Pixels {
    return @intFromFloat(@min(v + many(0.5), many(255.0)));
}

inline fn coveredMany(color: Pixels, coverage: Floats) Pixels {
    const part = toBytes(@min(@max(coverage, many(0)), many(1)) * many(255.0));
    const alpha = ((color >> @splat(24)) * part + splat(127)) / splat(255);
    return (color & splat(0xffffff)) | (alpha << @splat(24));
}

// Blend the first `n` of a group where `keep` is set.
inline fn put(comptime additive: bool, row: [*]u32, n: usize, fg: Pixels, keep: @Vector(lanes, bool)) void {
    if (n == lanes) {
        const bg: Pixels = row[0..lanes].*;
        row[0..lanes].* = @select(u32, keep, blendMany(additive, fg, bg), bg);
        return;
    }
    var part: [lanes]u32 = @splat(0);
    for (part[0..n], row[0..n]) |*to, from| to.* = from;
    const bg: Pixels = part;
    part = @select(u32, keep, blendMany(additive, fg, bg), bg);
    for (row[0..n], part[0..n]) |*to, from| to.* = from;
}

const Box = struct {
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    radius: f32,
    stroke: f32,
    cos: f32,
    sin: f32,

    // Signed distance to the filled box or to its outline.
    fn distance(self: Box, lx: f32, ly: f32) f32 {
        const qx = @abs(lx) - self.hx + self.radius;
        const qy = @abs(ly) - self.hy + self.radius;
        const ox = @max(qx, 0);
        const oy = @max(qy, 0);
        var sd = @min(@max(qx, qy), 0) - self.radius;
        if (ox > 0 or oy > 0) sd += @sqrt(ox * ox + oy * oy);
        return if (self.stroke > 0) @max(sd, -sd - self.stroke) else sd;
    }

    inline fn distances(self: Box, lx: Floats, ly: Floats) Floats {
        const qx = @abs(lx) - many(self.hx) + many(self.radius);
        const qy = @abs(ly) - many(self.hy) + many(self.radius);
        const ox = @max(qx, many(0));
        const oy = @max(qy, many(0));
        const sd = @min(@max(qx, qy), many(0)) - many(self.radius) + @sqrt(ox * ox + oy * oy);
        return if (self.stroke > 0) @max(sd, -sd - many(self.stroke)) else sd;
    }

    // Columns of this row at least `depth` inside the outer edge. Exact for an
    // upright box or a circle, a smaller rectangle otherwise.
    fn inside(self: Box, lx0: f32, ly0: f32, depth: f32) Span {
        var span: Span = .{ .lo = -1e9, .hi = 1e9 };
        var wide = self.hx - depth;
        var tall = self.hy - depth;
        if (self.sin == 0) {
            const dy = @abs(ly0) - (self.hy - self.radius);
            if (@abs(ly0) > tall) return Span.none;
            if (dy > 0 and self.radius > depth) {
                const r = self.radius - depth;
                wide = self.hx - self.radius + @sqrt(@max(r * r - dy * dy, 0));
            }
        } else {
            const spare = @max(self.radius - depth, 0) * 0.2929;
            wide -= spare;
            tall -= spare;
        }
        if (wide < 0 or tall < 0) return Span.none;
        span.within(lx0, self.cos, wide);
        span.within(ly0, -self.sin, tall);
        return span;
    }
};

const Area = struct { x0: i64, y0: i64, x1: i64, y1: i64 };

fn clipped(width: u32, height: u32, cmd: Command, x0: i64, y0: i64, x1: i64, y1: i64) Area {
    const c = cmd.clip;
    return .{
        .x0 = @max(0, x0, c.x),
        .y0 = @max(0, y0, c.y),
        .x1 = @min(@as(i64, width), x1, @as(i64, c.x) + c.w),
        .y1 = @min(@as(i64, height), y1, @as(i64, c.y) + c.h),
    };
}

fn fixedPoint(v: i32) f32 {
    return @as(f32, @floatFromInt(v)) * (1.0 / 16.0);
}

fn drawBox(comptime additive: bool, dst: [*]u32, width: u32, height: u32, cmd: Command) void {
    const d = cmd.dest;
    const area = clipped(width, height, cmd, d.x, d.y, @as(i64, d.x) + d.w, @as(i64, d.y) + d.h);
    if (area.x1 <= area.x0 or area.y1 <= area.y0 or cmd.tint >> 24 == 0) return;
    const angle = angleOf(cmd.flags);
    const box: Box = .{
        .cx = fixedPoint(cmd.source.x),
        .cy = fixedPoint(cmd.source.y),
        .hx = fixedPoint(cmd.source.w),
        .hy = fixedPoint(cmd.source.h),
        .radius = fixedPoint(@bitCast(cmd.pitch)),
        .stroke = fixedPoint(@bitCast(cmd.height)),
        .cos = if (angle == 0) 1 else @cos(angle),
        .sin = if (angle == 0) 0 else @sin(angle),
    };
    var y = area.y0;
    while (y < area.y1) : (y += 1) {
        const dy = @as(f32, @floatFromInt(y)) + 0.5 - box.cy;
        // Local position of the centre of column 0.
        const dx = 0.5 - box.cx;
        const lx0 = dx * box.cos + dy * box.sin;
        const ly0 = dy * box.cos - dx * box.sin;
        var outer: Span = .{ .lo = -1e9, .hi = 1e9 };
        // Coverage reaches half a pixel past the edge.
        outer.within(lx0, box.cos, box.hx + 0.51);
        outer.within(ly0, -box.sin, box.hy + 0.51);
        const all = outer.columns(area.x0, area.x1);
        if (all[0] >= all[1]) continue;
        // Solid pixels of a fill, or the empty middle of an outline.
        const depth: f32 = if (box.stroke > 0) box.stroke + 0.51 else 0.51;
        // A thin shape has no middle worth finding.
        const middle = if (@min(box.hx, box.hy) > depth + 1) box.inside(lx0, ly0, depth).columns(all[0], all[1]) else [2]i64{ all[0], all[0] };
        const row = dst[@as(usize, @intCast(y)) * width ..];
        var x = all[0];
        while (x < all[1]) {
            if (x == middle[0] and middle[1] > middle[0]) {
                if (box.stroke == 0)
                    fill(additive, row[@intCast(middle[0])..@intCast(middle[1])], cmd.tint);
                x = middle[1];
                continue;
            }
            // Up to the solid or empty middle, or to the end of the row.
            const end = if (x < middle[0] and middle[1] > middle[0]) middle[0] else all[1];
            const n: usize = @intCast(@min(end - x, lanes));
            const i: usize = @intCast(x);
            if (n < lanes) {
                const at: f32 = @floatFromInt(x);
                const coverage = 0.5 - box.distance(lx0 + at * box.cos, ly0 - at * box.sin);
                if (coverage > 0) row[i] = blend(additive, covered(cmd.tint, coverage), row[i]);
                x += 1;
                continue;
            }
            const at = columnsFrom(x);
            const coverage = many(0.5) - box.distances(many(lx0) + at * many(box.cos), many(ly0) - at * many(box.sin));
            put(additive, row[i..], n, coveredMany(splat(cmd.tint), coverage), coverage > many(0));
            x += @intCast(n);
        }
    }
}

// One side of a triangle. Ends are taken in a fixed order, so the two
// triangles that share a side compute exactly opposite values.
const Edge = struct {
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    sign: f32,
    scale: f32, // edge function to pixels
    smooth: bool,
    owns: bool, // a hard edge keeps the centres that lie on it

    fn init(a: [2]f32, b: [2]f32, smooth: bool) Edge {
        const swap = a[1] > b[1] or (a[1] == b[1] and a[0] > b[0]);
        const p = if (swap) b else a;
        const q = if (swap) a else b;
        const dx = q[0] - p[0];
        const dy = q[1] - p[1];
        const length = @sqrt(dx * dx + dy * dy);
        return .{
            .x = p[0],
            .y = p[1],
            .dx = dx,
            .dy = dy,
            .sign = if (swap) -1 else 1,
            .scale = if (length > 0) 1.0 / (length * 16.0) else 0,
            .smooth = smooth,
            .owns = b[1] < a[1] or (b[1] == a[1] and b[0] > a[0]),
        };
    }

    // Positive inside. The position is in sixteenths of a pixel.
    fn value(self: Edge, px: f32, py: f32) f32 {
        return self.sign * (self.dx * (py - self.y) - self.dy * (px - self.x));
    }

    fn coverage(self: Edge, px: f32, py: f32) f32 {
        const e = self.value(px, py);
        if (self.smooth) return std.math.clamp(0.5 + e * self.scale, 0, 1);
        return if (e > 0 or (e == 0 and self.owns)) 1 else 0;
    }

    inline fn coverages(self: Edge, px: Floats, py: f32) Floats {
        const e = many(self.sign) * (many(self.dx * (py - self.y)) - many(self.dy) * (px - many(self.x)));
        if (self.smooth) return @min(@max(many(0.5) + e * many(self.scale), many(0)), many(1));
        const inside = if (self.owns) e >= many(0) else e > many(0);
        return @select(f32, inside, many(1), many(0));
    }
};

fn drawTriangle(comptime additive: bool, dst: [*]u32, width: u32, height: u32, cmd: Command) void {
    const d = cmd.dest;
    const area = clipped(width, height, cmd, d.x, d.y, @as(i64, d.x) + d.w, @as(i64, d.y) + d.h);
    if (area.x1 <= area.x0 or area.y1 <= area.y0 or cmd.tint >> 24 == 0) return;
    const third = [2]i32{ @bitCast(cmd.pitch), @bitCast(cmd.height) };
    const corners = [3][2]f32{
        .{ @floatFromInt(cmd.source.x), @floatFromInt(cmd.source.y) },
        .{ @floatFromInt(cmd.source.w), @floatFromInt(cmd.source.h) },
        .{ @floatFromInt(third[0]), @floatFromInt(third[1]) },
    };
    var edges: [3]Edge = undefined;
    for (&edges, 0..) |*edge, i| {
        const smooth = cmd.flags >> @intCast(16 + i) & 1 != 0;
        edge.* = Edge.init(corners[i], corners[(i + 1) % 3], smooth);
    }
    var y = area.y0;
    while (y < area.y1) : (y += 1) {
        const py = @as(f32, @floatFromInt(y)) * 16 + 8;
        var outer: Span = .{ .lo = -1e9, .hi = 1e9 };
        var solid: Span = .{ .lo = -1e9, .hi = 1e9 };
        for (edges) |edge| {
            const at0 = edge.value(8, py);
            const step = -edge.sign * edge.dy * 16;
            // Half a pixel either way, plus a pixel of slack for rounding.
            const half: f32 = if (edge.scale > 0) 0.5 / edge.scale else 0;
            const slack = @abs(step) + 1;
            outer.atLeast(at0, step, -(if (edge.smooth) half else 0) - slack);
            solid.atLeast(at0, step, (if (edge.smooth) half else 0) + slack);
        }
        const all = outer.columns(area.x0, area.x1);
        if (all[0] >= all[1]) continue;
        const middle = solid.columns(all[0], all[1]);
        const row = dst[@as(usize, @intCast(y)) * width ..];
        var x = all[0];
        while (x < all[1]) {
            if (x == middle[0] and middle[1] > middle[0]) {
                fill(additive, row[@intCast(middle[0])..@intCast(middle[1])], cmd.tint);
                x = middle[1];
                continue;
            }
            const end = if (x < middle[0] and middle[1] > middle[0]) middle[0] else all[1];
            const n: usize = @intCast(@min(end - x, lanes));
            const i: usize = @intCast(x);
            if (n < lanes) {
                const px = @as(f32, @floatFromInt(x)) * 16 + 8;
                var coverage: f32 = 1;
                for (edges) |edge| coverage = @min(coverage, edge.coverage(px, py));
                if (coverage > 0) row[i] = blend(additive, covered(cmd.tint, coverage), row[i]);
                x += 1;
                continue;
            }
            const px = columnsFrom(x) * many(16) + many(8);
            var coverage = many(1);
            for (edges) |edge| coverage = @min(coverage, edge.coverages(px, py));
            put(additive, row[i..], n, coveredMany(splat(cmd.tint), coverage), coverage > many(0));
            x += @intCast(n);
        }
    }
}

// Bilinear, edges clamped to the source rectangle.
fn drawRotated(comptime additive: bool, dst: [*]u32, width: u32, height: u32, cmd: Command) void {
    const d = cmd.dest;
    const s = cmd.source;
    if (d.w <= 0 or d.h <= 0 or s.w <= 0 or s.h <= 0 or cmd.tint >> 24 == 0) return;
    const src = cmd.pixels orelse return;
    const angle = angleOf(cmd.flags);
    const cos = @cos(angle);
    const sin = @sin(angle);
    const hx = @as(f32, @floatFromInt(d.w)) * 0.5;
    const hy = @as(f32, @floatFromInt(d.h)) * 0.5;
    const cx = @as(f32, @floatFromInt(d.x)) + hx;
    const cy = @as(f32, @floatFromInt(d.y)) + hy;
    const ex = @abs(cos) * hx + @abs(sin) * hy;
    const ey = @abs(sin) * hx + @abs(cos) * hy;
    const area = clipped(width, height, cmd, @intFromFloat(@floor(cx - ex)), @intFromFloat(@floor(cy - ey)), @intFromFloat(@ceil(cx + ex)), @intFromFloat(@ceil(cy + ey)));
    if (area.x1 <= area.x0 or area.y1 <= area.y0) return;
    const box: Box = .{ .cx = cx, .cy = cy, .hx = hx, .hy = hy, .radius = 0, .stroke = 0, .cos = cos, .sin = sin };
    const scale_u = @as(f32, @floatFromInt(s.w)) / @as(f32, @floatFromInt(d.w));
    const scale_v = @as(f32, @floatFromInt(s.h)) / @as(f32, @floatFromInt(d.h));
    const last_u: f32 = @floatFromInt(s.w - 1);
    const last_v: f32 = @floatFromInt(s.h - 1);
    const flip_x = cmd.flags & 1 != 0;
    const flip_y = cmd.flags & 2 != 0;
    const opaque_source = cmd.flags & OPAQUE != 0;
    var y = area.y0;
    while (y < area.y1) : (y += 1) {
        const dy = @as(f32, @floatFromInt(y)) + 0.5 - cy;
        const dx = 0.5 - cx;
        const lx0 = dx * cos + dy * sin;
        const ly0 = dy * cos - dx * sin;
        var outer: Span = .{ .lo = -1e9, .hi = 1e9 };
        outer.within(lx0, cos, hx + 1);
        outer.within(ly0, -sin, hy + 1);
        const all = outer.columns(area.x0, area.x1);
        if (all[0] >= all[1]) continue;
        const row = dst[@as(usize, @intCast(y)) * width ..];
        var x = all[0];
        while (x < all[1]) : (x += lanes) {
            const n: usize = @intCast(@min(all[1] - x, lanes));
            const at = columnsFrom(x);
            const lx = many(lx0) + at * many(cos);
            const ly = many(ly0) - at * many(sin);
            const coverage = many(0.5) - box.distances(lx, ly);
            const keep = coverage > many(0);
            if (!@reduce(.Or, keep)) continue;
            var u = (lx + many(hx)) * many(scale_u) - many(0.5);
            var v = (ly + many(hy)) * many(scale_v) - many(0.5);
            if (flip_x) u = many(last_u) - u;
            if (flip_y) v = many(last_v) - v;
            u = @min(@max(u, many(0)), many(last_u));
            v = @min(@max(v, many(0)), many(last_v));
            // Both are non-negative, so truncation is the floor.
            const left: Pixels = @intFromFloat(u);
            const top: Pixels = @intFromFloat(v);
            const right = @min(left + splat(1), splat(@intCast(s.w - 1)));
            const bottom = @min(top + splat(1), splat(@intCast(s.h - 1)));
            const fu = u - @as(Floats, @floatFromInt(left));
            const fv = v - @as(Floats, @floatFromInt(top));
            const upper = (splat(@intCast(s.y)) + top) * splat(cmd.pitch) + splat(@intCast(s.x));
            const lower = (splat(@intCast(s.y)) + bottom) * splat(cmd.pitch) + splat(@intCast(s.x));
            const a = gather(src, upper + left);
            const b = gather(src, upper + right);
            const c = gather(src, lower + left);
            const e = gather(src, lower + right);
            var pixel = a;
            // Flat areas are common, and average to themselves.
            const even = (a == b) & (a == c) & (a == e);
            if (!@reduce(.And, even)) {
                if (opaque_source) {
                    const wu = toBytes(fu * many(256));
                    const wv = toBytes(fv * many(256));
                    pixel = lerpMany(lerpMany(a, c, wv), lerpMany(b, e, wv), wu);
                } else {
                    const one = many(1);
                    const mixed = weigh(.{ a, b, c, e }, .{ (one - fu) * (one - fv), fu * (one - fv), (one - fu) * fv, fu * fv });
                    pixel = @select(u32, even, a, mixed);
                }
            }
            var color = if (cmd.tint == 0xffffffff) pixel else tintMany(pixel, cmd.tint);
            color = coveredMany(color, coverage);
            put(additive, row[@intCast(x)..], n, color, keep);
        }
    }
}

inline fn gather(src: [*]align(1) const u32, at: Pixels) Pixels {
    var out: [lanes]u32 = undefined;
    const index: [lanes]u32 = at;
    for (&out, index) |*pixel, i| pixel.* = src[i];
    return out;
}

// (a * (256 - w) + b * w + 128) >> 8 per channel, as lerp().
inline fn lerpMany(a: Pixels, b: Pixels, w: Pixels) Pixels {
    const keep = splat(256) - w;
    const low = splat(0x00ff00ff);
    const round = splat(0x00800080);
    const even = ((a & low) * keep + (b & low) * w + round) >> @splat(8);
    const odd = ((a >> @splat(8)) & low) * keep + ((b >> @splat(8)) & low) * w + round;
    return (even & low) | (odd & ~low);
}

// Four texels per column blended with alpha premultiplied, as sampleTaps().
inline fn weigh(texels: [4]Pixels, weights: [4]Floats) Pixels {
    var r = many(0);
    var g = many(0);
    var b = many(0);
    var alpha = many(0);
    for (texels, weights) |p, w| {
        const aw = @as(Floats, @floatFromInt(p >> @splat(24))) * w;
        r += @as(Floats, @floatFromInt(channels(p, 0))) * aw;
        g += @as(Floats, @floatFromInt(channels(p, 8))) * aw;
        b += @as(Floats, @floatFromInt(channels(p, 16))) * aw;
        alpha += aw;
    }
    const inv = many(1) / @max(alpha, many(1e-6));
    const color = toBytes(r * inv) | (toBytes(g * inv) << @splat(8)) | (toBytes(b * inv) << @splat(16)) | (toBytes(alpha) << @splat(24));
    return @select(u32, alpha > many(0), color, splat(0));
}

fn command(comptime additive: bool, dst: [*]u32, width: u32, height: u32, cmd: Command) void {
    if (cmd.flags & (SHAPE | ROTATED) == 0) return draw(additive, dst, width, height, cmd);
    if (cmd.flags & ROTATED != 0) return drawRotated(additive, dst, width, height, cmd);
    if (cmd.flags & TRIANGLE != 0) return drawTriangle(additive, dst, width, height, cmd);
    drawBox(additive, dst, width, height, cmd);
}

export fn engine_draw(dst: [*]u32, width: u32, height: u32, commands: [*]const Command, count: usize) void {
    for (commands[0..count]) |cmd| {
        if (cmd.flags & ADDITIVE != 0) command(true, dst, width, height, cmd) else command(false, dst, width, height, cmd);
    }
}

// Whether two buffers hold the same bytes. A deferred canvas asks this about
// every unnamed image each frame, so it compares 64 bytes per step.
export fn engine_same(a: [*]const u8, b: [*]const u8, length: usize) bool {
    const Block = @Vector(16, u8);
    var i: usize = 0;
    while (i + 64 <= length) : (i += 64) {
        var differ: Block = @splat(0);
        inline for (0..4) |n| {
            differ |= @as(Block, a[i + 16 * n ..][0..16].*) ^ @as(Block, b[i + 16 * n ..][0..16].*);
        }
        if (@reduce(.Or, differ) != 0) return false;
    }
    while (i < length) : (i += 1) {
        if (a[i] != b[i]) return false;
    }
    return true;
}

// Reserve a chunk of a caller-owned buffer; failure leaves cursor unchanged.
export fn engine_reserve(base: usize, capacity: usize, used: *usize, size: usize, alignment: usize) usize {
    const fail = std.math.maxInt(usize);
    if (alignment == 0 or alignment & (alignment - 1) != 0 or used.* > capacity) return fail;
    const pad = (0 -% (base +% used.*)) & (alignment - 1);
    if (pad > capacity - used.* or size > capacity - used.* - pad) return fail;
    const start = used.* + pad;
    used.* = start + size;
    return start;
}

test "straight alpha" {
    try std.testing.expectEqual(@as(u32, 0xc05500aa), over(0x800000ff, 0x80ff0000));
    try std.testing.expectEqual(@as(u32, 0xff000080), over(0x800000ff, 0xff000000));
}
test "nearly flat sources count as uniform" {
    const whole: Rect = .{ .x = 0, .y = 0, .w = 3, .h = 1 };
    const flat = [_]u32{ 0xff000000, 0xfe000000, 0xff010101 };
    try std.testing.expectEqual(@as(?u32, 0xff000000), uniform(&flat, 3, whole));
    const not_flat = [_]u32{ 0xff000000, 0xfd000000, 0xff000000 };
    try std.testing.expectEqual(@as(?u32, null), uniform(&not_flat, 3, whole));
}
test "byte comparison covers every position" {
    var a: [200]u8 = @splat(7);
    var b = a;
    for ([_]usize{ 0, 63, 64, 191, 192, 199 }) |at| {
        try std.testing.expect(engine_same(&a, &b, a.len));
        b[at] = 8;
        try std.testing.expect(!engine_same(&a, &b, a.len));
        b[at] = 7;
    }
    try std.testing.expect(engine_same(&a, &b, 0));
}
test "pixel groups match single pixels" {
    var random = std.Random.DefaultPrng.init(7);
    const values = random.random();
    const edges = [_]u32{ 0, 1, 127, 128, 254, 255 };
    for (0..200_000) |round| {
        var fg: [lanes]u32 = undefined;
        var bg: [lanes]u32 = undefined;
        for (&fg, &bg) |*f, *b| {
            f.* = values.int(u32);
            b.* = values.int(u32);
            if (round % 2 == 0) {
                f.* = f.* & 0xffffff | edges[values.uintLessThan(usize, edges.len)] << 24;
                b.* = b.* & 0xffffff | edges[values.uintLessThan(usize, edges.len)] << 24;
            }
        }
        const color = values.int(u32);
        const blended: [lanes]u32 = overMany(fg, bg);
        const added: [lanes]u32 = addMany(fg, bg);
        for (fg, bg, added) |f, b, sum| try std.testing.expectEqual(add(f, b), sum);
        const tinted: [lanes]u32 = tintMany(fg, color);
        for (fg, bg, blended, tinted) |f, b, mixed, colored| {
            try std.testing.expectEqual(over(f, b), mixed);
            try std.testing.expectEqual(tint(f, color), colored);
        }
    }
}
test "additive light on opaque, clear and translucent pixels" {
    try std.testing.expectEqual(@as(u32, 0xff1020b0), add(0x80000000 | 0x0000ff, 0xff102030));
    try std.testing.expectEqual(@as(u32, 0xffffffff), add(0xffffffff, 0xff102030));
    try std.testing.expectEqual(@as(u32, 0xff102030), add(0x00ffffff, 0xff102030));
    // Light on nothing keeps its premultiplied colour.
    try std.testing.expectEqual(@as(u32, 0x800000ff), add(0x800000ff, 0));
}
test "column steps match direct lookup" {
    for ([_]i32{ 1, 3, 7, 32, 100 }) |source| {
        for ([_]i32{ 1, 2, 7, 33, 250 }) |size| {
            for ([_]bool{ false, true }) |flip| {
                const s: Rect = .{ .x = 5, .y = 0, .w = source, .h = 1 };
                const d: Rect = .{ .x = -9, .y = 0, .w = size, .h = 1 };
                const first = @divTrunc(size, 3);
                var columns = Columns.init(first - 9, d, s, flip);
                var i: i64 = first;
                while (i < size) : (i += 1) {
                    try std.testing.expectEqual(texel(i - 9, d.x, d.w, s.x, s.w, flip), columns.next());
                }
            }
        }
    }
}
test "misaligned arena respects limit without wrap" {
    var cursor: usize = 0;
    try std.testing.expectEqual(@as(usize, 3), engine_reserve(1, 8, &cursor, 4, 4));
    try std.testing.expectEqual(std.math.maxInt(usize), engine_reserve(1, 8, &cursor, std.math.maxInt(usize), 4));
    try std.testing.expectEqual(@as(usize, 7), cursor);
}

fn blitOne(dst: []u32, w: u32, h: u32, src: []const u32, cmd: Command) void {
    var c = cmd;
    c.pixels = src.ptr;
    engine_draw(dst.ptr, w, h, @as([*]const Command, @ptrCast(&c)), 1);
}

test "the opaque enlargement matches the general filter" {
    var src: [12]u32 = undefined;
    for (&src, 0..) |*p, i| p.* = 0xff000000 | @as(u32, @intCast(i * 0x152b0d));
    var cmd = Command{
        .pixels = undefined,
        .key = 0,
        .revision = 0,
        .pitch = 4,
        .height = 3,
        .tint = 0xffffffff,
        .source = .{ .x = 0, .y = 0, .w = 4, .h = 3 },
        .dest = .{ .x = 0, .y = 0, .w = 7, .h = 5 },
        .clip = .{ .x = 0, .y = 0, .w = 16, .h = 16 },
        .flags = 0,
        .order = 0,
    };
    var general: [35]u32 = @splat(0);
    blitOne(&general, 7, 5, &src, cmd);
    var fast: [35]u32 = @splat(0);
    cmd.flags = OPAQUE;
    blitOne(&fast, 7, 5, &src, cmd);
    for (general, fast) |a, b| {
        for ([_]u5{ 0, 8, 16, 24 }) |shift| {
            const x: i32 = @intCast((a >> shift) & 255);
            const y: i32 = @intCast((b >> shift) & 255);
            try std.testing.expect(@abs(x - y) <= 2);
        }
    }
}

test "integer scaling and 1:1 stay pixel exact" {
    const src = [_]u32{ 0xff0000ff, 0xff00ff00 }; // opaque red, opaque green
    const base = Command{
        .pixels = undefined,
        .key = 0,
        .revision = 0,
        .pitch = 2,
        .height = 1,
        .tint = 0xffffffff,
        .source = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0,
        .order = 0,
    };
    // 1:1 keeps the two source texels untouched.
    var one = [2]u32{ 0, 0 };
    blitOne(&one, 2, 1, &src, base);
    try std.testing.expectEqual(src[0], one[0]);
    try std.testing.expectEqual(src[1], one[1]);
    // Integer 2x magnification doubles each texel with no blend.
    var two = [4]u32{ 0, 0, 0, 0 };
    var wide = base;
    wide.dest = .{ .x = 0, .y = 0, .w = 4, .h = 1 };
    blitOne(&two, 4, 1, &src, wide);
    try std.testing.expectEqual([_]u32{ src[0], src[0], src[1], src[1] }, two);
}

test "non-integer magnification blends neighbours" {
    const src = [_]u32{ 0xff000000, 0xffffffff }; // opaque black, opaque white
    var dst = [3]u32{ 0, 0, 0 };
    const cmd = Command{
        .pixels = undefined,
        .key = 0,
        .revision = 0,
        .pitch = 2,
        .height = 1,
        .tint = 0xffffffff,
        .source = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 3, .h = 1 },
        .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0,
        .order = 0,
    };
    blitOne(&dst, 3, 1, &src, cmd);
    const mid = dst[1] & 255;
    try std.testing.expect(mid > 40 and mid < 215); // a real grey, not pure black or white
    try std.testing.expectEqual(@as(u32, 255), dst[1] >> 24); // opaque throughout
}

test "minification averages the footprint" {
    // Four texels, alternating black and white, shrunk to one pixel: the box
    // filter averages them to grey. Nearest filtering would keep one extreme.
    const src = [_]u32{ 0xff000000, 0xffffffff, 0xff000000, 0xffffffff };
    var dst = [1]u32{0};
    const cmd = Command{
        .pixels = undefined,
        .key = 0,
        .revision = 0,
        .pitch = 4,
        .height = 1,
        .tint = 0xffffffff,
        .source = .{ .x = 0, .y = 0, .w = 4, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 1, .h = 1 },
        .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0,
        .order = 0,
    };
    blitOne(&dst, 1, 1, &src, cmd);
    const v = dst[0] & 255;
    try std.testing.expect(v > 96 and v < 160);
}

test "premultiplied edges do not bleed through transparency" {
    // A red opaque texel next to a fully transparent one, averaged to a single
    // pixel. Straight-alpha averaging would darken the red; premultiplied keeps
    // the colour and only drops the coverage.
    const src = [_]u32{ 0xff0000ff, 0x00ffffff };
    var dst = [1]u32{0};
    const cmd = Command{
        .pixels = undefined,
        .key = 0,
        .revision = 0,
        .pitch = 2,
        .height = 1,
        .tint = 0xffffffff,
        .source = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 1, .h = 1 },
        .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0,
        .order = 0,
    };
    blitOne(&dst, 1, 1, &src, cmd);
    try std.testing.expectEqual(@as(u32, 255), dst[0] & 255); // red channel preserved
    try std.testing.expectEqual(@as(u32, 128), dst[0] >> 24); // half coverage
}
