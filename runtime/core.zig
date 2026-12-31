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
        var y = y0;
        while (y < y1) : (y += 1) {
            const begin = @as(usize, @intCast(y)) * width + @as(usize, @intCast(x0));
            const row = dst[begin..][0..@intCast(x1 - x0)];
            if (cmd.pixels) |src| {
                const sy = texel(y, d.y, d.h, s.y, s.h, cmd.flags & 2 != 0);
                const base = sy * cmd.pitch;
                if (cmd.flags & 1 == 0 and d.w == s.w) {
                    const line = src[base + @as(usize, @intCast(x0 - d.x + s.x)) ..][0..row.len];
                    var i: usize = 0;
                    while (i + lanes <= row.len) : (i += lanes) {
                        var fg: Pixels = line[i..][0..lanes].*;
                        if (cmd.tint != 0xffffffff) fg = tintMany(fg, cmd.tint);
                        row[i..][0..lanes].* = overMany(fg, row[i..][0..lanes].*);
                    }
                    for (row[i..], line[i..]) |*p, pixel| p.* = over(tint(pixel, cmd.tint), p.*);
                } else {
                    var columns = Columns.init(x0, d, s, cmd.flags & 1 != 0);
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
