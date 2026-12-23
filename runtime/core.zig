//! Host-agnostic 2D raster and frame allocation primitives. No global state.
const std = @import("std");
const Rect = extern struct { x: i32, y: i32, w: i32, h: i32 };
const Command = extern struct {
    pixels: ?[*]align(1) const u32,
    pitch: u32,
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
                if (cmd.flags == 0 and d.w == s.w and cmd.tint == 0xffffffff) {
                    const sx: usize = @intCast(x0 - d.x + s.x);
                    for (row, 0..) |*p, i| p.* = over(src[base + sx + i], p.*);
                } else {
                    for (row, 0..) |*p, i| {
                        const sx = texel(x0 + @as(i64, @intCast(i)), d.x, d.w, s.x, s.w, cmd.flags & 1 != 0);
                        p.* = over(tint(src[base + sx], cmd.tint), p.*);
                    }
                }
            } else if (cmd.tint >> 24 == 255) {
                @memset(row, cmd.tint);
            } else {
                for (row) |*p| p.* = over(cmd.tint, p.*);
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
test "misaligned arena respects limit without wrap" {
    var cursor: usize = 0;
    try std.testing.expectEqual(@as(usize, 3), engine_reserve(1, 8, &cursor, 4, 4));
    try std.testing.expectEqual(std.math.maxInt(usize), engine_reserve(1, 8, &cursor, std.math.maxInt(usize), 4));
    try std.testing.expectEqual(@as(usize, 7), cursor);
}
