//! Host-agnostic 2D raster and frame allocation primitives. No global state.
const std = @import("std");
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

fn tint(pixel: u32, color: u32) u32 {
    if (color == 0xffffffff) return pixel;
    var out: u32 = 0;
    inline for (.{ 0, 8, 16, 24 }) |s| {
        out |= ((channel(pixel, s) * channel(color, s) + 127) / 255) << s;
    }
    return out;
}

// Both surfaces use straight alpha. Keep coverage at 16-bit precision until rounding.
fn over(fg: u32, bg: u32) u32 {
    const a = fg >> 24;
    if (a == 255 or bg >> 24 == 0) return fg;
    if (a == 0) return bg;
    const wa = a * 255;
    const wb = (bg >> 24) * (255 - a);
    const total = wa + wb;
    var out = ((total + 127) / 255) << 24;
    inline for (.{ 0, 8, 16 }) |s| {
        out |= ((wa * channel(fg, s) + wb * channel(bg, s) + total / 2) / total) << s;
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
fn tintMany(pixels: Pixels, color: u32) Pixels {
    var out = splat(0);
    inline for (.{ 0, 8, 16, 24 }) |s| {
        // Exact division by 255 for every product of two channels.
        const scaled = (channels(pixels, s) * splat(channel(color, s)) + splat(127)) * splat(0x8081);
        out |= (scaled >> @splat(23)) << @splat(s);
    }
    return out;
}

fn overMany(fg: Pixels, bg: Pixels) Pixels {
    const a = fg >> @splat(24);
    const b = bg >> @splat(24);
    if (@reduce(.Or, a) == 0) return @select(u32, b == splat(0), fg, bg);
    if (@reduce(.And, a) == 255 or @reduce(.Or, b) == 0) return fg;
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

// Blend the tapped texels with alpha premultiplied, so a transparent texel's
// colour never bleeds into a scaled edge. Returns straight alpha again.
fn sampleTaps(src: [*]align(1) const u32, pitch: u32, sx: i32, sy: i32, tx: []const Tap, ty: []const Tap) u32 {
    var cr: f32 = 0;
    var cg: f32 = 0;
    var cb: f32 = 0;
    var ca: f32 = 0;
    for (ty) |yt| {
        const base = @as(usize, @intCast(@as(i64, sy) + yt.index)) * pitch;
        for (tx) |xt| {
            const p = src[base + @as(usize, @intCast(@as(i64, sx) + xt.index))];
            const w = xt.weight * yt.weight;
            const aw = @as(f32, @floatFromInt((p >> 24) & 255)) * w;
            ca += aw;
            cr += @as(f32, @floatFromInt(p & 255)) * aw;
            cg += @as(f32, @floatFromInt((p >> 8) & 255)) * aw;
            cb += @as(f32, @floatFromInt((p >> 16) & 255)) * aw;
        }
    }
    if (ca <= 0.0) return 0;
    const inv = 1.0 / ca;
    const r: u32 = @intFromFloat(@round(@min(cr * inv, 255.0)));
    const g: u32 = @intFromFloat(@round(@min(cg * inv, 255.0)));
    const b: u32 = @intFromFloat(@round(@min(cb * inv, 255.0)));
    const a: u32 = @intFromFloat(@round(@min(ca, 255.0)));
    return r | (g << 8) | (b << 16) | (a << 24);
}

// Rust checks image lengths, bounds and lifetimes once when adding draw calls.
// The ABI object remains immutable until this synchronous batch finishes.
export fn engine_draw(dst: [*]u32, width: u32, height: u32, commands: [*]const Command, count: usize) void {
    for (commands[0..count]) |cmd| {
        const d = cmd.dest;
        const c = cmd.clip;
        const x0: i64 = @max(0, d.x, c.x);
        const y0: i64 = @max(0, d.y, c.y);
        const x1: i64 = @min(@as(i64, width), @as(i64, d.x) + d.w, @as(i64, c.x) + c.w);
        const y1: i64 = @min(@as(i64, height), @as(i64, d.y) + d.h, @as(i64, c.y) + c.h);
        if (x1 <= x0 or y1 <= y0 or cmd.tint >> 24 == 0) continue;
        const s = cmd.source;
        const flip_x = cmd.flags & 1 != 0;
        const flip_y = cmd.flags & 2 != 0;
        const mode_x = if (cmd.pixels != null) pickMode(s.w, d.w) else Mode.nearest;
        const mode_y = if (cmd.pixels != null) pickMode(s.h, d.h) else Mode.nearest;
        const filtered = cmd.pixels != null and (mode_x != .nearest or mode_y != .nearest);
        var y = y0;
        while (y < y1) : (y += 1) {
            const begin = @as(usize, @intCast(y)) * width + @as(usize, @intCast(x0));
            const row = dst[begin..][0..@intCast(x1 - x0)];
            if (filtered) {
                const src = cmd.pixels.?;
                var ty: [MAX_TAPS]Tap = undefined;
                const ny = axisTaps(mode_y, y - @as(i64, d.y), s.h, d.h, flip_y, &ty);
                var x = x0;
                var ri: usize = 0;
                while (x < x1) : (x += 1) {
                    var tx: [MAX_TAPS]Tap = undefined;
                    const nx = axisTaps(mode_x, x - @as(i64, d.x), s.w, d.w, flip_x, &tx);
                    const sampled = sampleTaps(src, cmd.pitch, s.x, s.y, tx[0..nx], ty[0..ny]);
                    row[ri] = over(tint(sampled, cmd.tint), row[ri]);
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
                        row[i..][0..lanes].* = overMany(fg, row[i..][0..lanes].*);
                    }
                    for (row[i..], line[i..]) |*p, pixel| p.* = over(tint(pixel, cmd.tint), p.*);
                } else {
                    var columns = Columns.init(x0, d, s, flip_x);
                    var i: usize = 0;
                    while (i + lanes <= row.len) : (i += lanes) {
                        var pixels: [lanes]u32 = undefined;
                        for (&pixels) |*pixel| pixel.* = src[base + columns.next()];
                        var fg: Pixels = pixels;
                        if (cmd.tint != 0xffffffff) fg = tintMany(fg, cmd.tint);
                        row[i..][0..lanes].* = overMany(fg, row[i..][0..lanes].*);
                    }
                    for (row[i..]) |*p| p.* = over(tint(src[base + columns.next()], cmd.tint), p.*);
                }
            } else if (cmd.tint >> 24 == 255) {
                @memset(row, cmd.tint);
            } else {
                var i: usize = 0;
                while (i + lanes <= row.len) : (i += lanes) {
                    row[i..][0..lanes].* = overMany(splat(cmd.tint), row[i..][0..lanes].*);
                }
                for (row[i..]) |*p| p.* = over(cmd.tint, p.*);
            }
        }
    }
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
        const tinted: [lanes]u32 = tintMany(fg, color);
        for (fg, bg, blended, tinted) |f, b, mixed, colored| {
            try std.testing.expectEqual(over(f, b), mixed);
            try std.testing.expectEqual(tint(f, color), colored);
        }
    }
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

test "integer scaling and 1:1 stay pixel exact" {
    const src = [_]u32{ 0xff0000ff, 0xff00ff00 }; // opaque red, opaque green
    const base = Command{
        .pixels = undefined, .key = 0, .revision = 0, .pitch = 2, .height = 1,
        .tint = 0xffffffff, .source = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 2, .h = 1 }, .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0, .order = 0,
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
        .pixels = undefined, .key = 0, .revision = 0, .pitch = 2, .height = 1,
        .tint = 0xffffffff, .source = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 3, .h = 1 }, .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0, .order = 0,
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
        .pixels = undefined, .key = 0, .revision = 0, .pitch = 4, .height = 1,
        .tint = 0xffffffff, .source = .{ .x = 0, .y = 0, .w = 4, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 1, .h = 1 }, .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0, .order = 0,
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
        .pixels = undefined, .key = 0, .revision = 0, .pitch = 2, .height = 1,
        .tint = 0xffffffff, .source = .{ .x = 0, .y = 0, .w = 2, .h = 1 },
        .dest = .{ .x = 0, .y = 0, .w = 1, .h = 1 }, .clip = .{ .x = 0, .y = 0, .w = 16, .h = 4 },
        .flags = 0, .order = 0,
    };
    blitOne(&dst, 1, 1, &src, cmd);
    try std.testing.expectEqual(@as(u32, 255), dst[0] & 255); // red channel preserved
    try std.testing.expectEqual(@as(u32, 128), dst[0] >> 24); // half coverage
}
