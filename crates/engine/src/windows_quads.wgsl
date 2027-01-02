// Draws EngineQuad instances with the sampling rules of runtime/core.zig.
const FLIP_X = 1;
const FLIP_Y = 2;
const SOLID = 4;
const LARGE = 8;
const ENLARGE = 16;
const ADDITIVE = 32;
const SHAPE = 64;
const TRIANGLE = 128;
const ROTATED = 256;

struct Canvas { size: vec4<f32> }

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var large: texture_2d<f32>;
@group(0) @binding(2) var<uniform> canvas: Canvas;

struct Instance {
    @location(0) shown: vec4<i32>, // x0 y0 x1 y1 after clipping
    @location(1) dest: vec4<i32>,
    @location(2) source: vec4<i32>,
    @location(3) place: vec3<i32>, // atlas x y, flags
    @location(4) tint: u32,
}

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec2<f32>, // canvas pixels
    @location(1) @interpolate(flat) dest: vec4<i32>,
    @location(2) @interpolate(flat) source: vec4<i32>,
    @location(3) @interpolate(flat) place: vec3<i32>,
    @location(4) @interpolate(flat) tint: u32,
    @location(5) @interpolate(flat) shown: vec4<i32>,
}

fn turn(flags: i32) -> vec2<f32> {
    let turned = u32(flags) >> 16u;
    if (turned == 0u) { return vec2<f32>(1.0, 0.0); }
    let angle = f32(turned) * (6.2831853 / 65536.0);
    return vec2<f32>(cos(angle), sin(angle));
}

@vertex
fn vertex(q: Instance, @builtin(vertex_index) index: u32) -> Varying {
    let x = select(q.shown.x, q.shown.z, (index & 1u) != 0u);
    let y = select(q.shown.y, q.shown.w, (index & 2u) != 0u);
    var at = vec2<f32>(f32(x), f32(y));
    let flags = q.place.z;
    let box = (flags & (SHAPE | TRIANGLE)) == SHAPE;
    if (box || (flags & ROTATED) != 0) {
        // Only the turned rectangle, a pixel wider, so that a long diagonal
        // does not shade its whole bounds. The fragment stage clips.
        var center = vec2<f32>(q.dest.xy) + vec2<f32>(q.dest.zw) * 0.5;
        var half_size = vec2<f32>(q.dest.zw) * 0.5;
        if (box) {
            center = vec2<f32>(q.source.xy) / 16.0;
            half_size = vec2<f32>(q.source.zw) / 16.0;
        }
        let corner = vec2<f32>(f32(index & 1u), f32((index >> 1u) & 1u));
        let local = (corner * 2.0 - 1.0) * (half_size + 1.0);
        let r = turn(flags);
        at = center + vec2<f32>(local.x * r.x - local.y * r.y, local.x * r.y + local.y * r.x);
    }
    var out: Varying;
    out.shown = q.shown;
    out.clip = vec4<f32>(at / canvas.size.xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.position = at;
    out.dest = q.dest;
    out.source = q.source;
    out.place = q.place;
    out.tint = q.tint;
    return out;
}

var<private> base_at: vec2<i32>;
var<private> own: bool;

fn fetch(x: i32, y: i32) -> vec4<u32> {
    let at = base_at + vec2<i32>(x, y);
    var t: vec4<f32>;
    if (own) {
        t = textureLoad(large, at, 0);
    } else {
        t = textureLoad(atlas, at, 0);
    }
    return vec4<u32>(t * 255.0 + 0.5);
}

// 0 nearest, 1 bilinear, 2 box
fn pick(s: i32, d: i32) -> i32 {
    if (s > d) { return 2; }
    if (d % s == 0) { return 0; }
    return 1;
}

fn whole(off: i32, s: i32, d: i32, flip: bool) -> i32 {
    let u = i32(u32(off) * u32(s) / u32(d));
    if (flip) { return s - 1 - u; }
    return u;
}

struct Taps {
    count: i32,
    index: array<i32, 8>,
    weight: array<f32, 8>,
}

// The source texels one pixel reads along an axis, as axisTaps in core.zig.
fn taps(mode: i32, off: i32, s: i32, d: i32, flip: bool) -> Taps {
    var out: Taps;
    if (mode == 0) {
        out.count = 1;
        out.index[0] = clamp(whole(off, s, d, flip), 0, s - 1);
        out.weight[0] = 1.0;
    } else if (mode == 1) {
        var at = (2 * off + 1) * s;
        if (flip) { at = 2 * d * s - at; }
        let t = at - d;
        var base = -1;
        if (t >= 0) { base = t / (2 * d); }
        let part = f32(t - base * 2 * d) / f32(2 * d);
        out.count = 2;
        out.index[0] = clamp(base, 0, s - 1);
        out.index[1] = clamp(base + 1, 0, s - 1);
        out.weight[0] = 1.0 - part;
        out.weight[1] = part;
    } else {
        let n = clamp((s + d - 1) / d, 2, 8);
        var first = 2 * n * off;
        if (flip) { first = 2 * n * d - 2 * n * (off + 1); }
        out.count = n;
        for (var k = 0; k < n; k++) {
            let at = first + 2 * k + 1;
            var index = 0;
            if (at >= 0) { index = clamp(i32(u32(s) * u32(at) / u32(2 * n * d)), 0, s - 1); }
            out.index[k] = index;
            out.weight[k] = 1.0 / f32(n);
        }
    }
    return out;
}

// The integer path for opaque pictures, as enlarge() in core.zig.
fn position(off: i32, s: i32, d: i32) -> i32 {
    let at = (2 * off + 1) * s;
    return clamp(at / (2 * d) * 256 + at % (2 * d) * 256 / (2 * d) - 128, 0, (s - 1) * 256);
}

fn mixed(a: vec4<u32>, b: vec4<u32>, w: i32) -> vec4<u32> {
    return (a * u32(256 - w) + b * u32(w) + vec4<u32>(128u)) >> vec4<u32>(8u);
}

fn sampled(off: vec2<i32>, s: vec2<i32>, d: vec2<i32>, flags: i32) -> vec4<u32> {
    let flip_x = (flags & FLIP_X) != 0;
    let flip_y = (flags & FLIP_Y) != 0;
    let mode = vec2<i32>(pick(s.x, d.x), pick(s.y, d.y));
    if (all(mode == vec2<i32>(0))) {
        return fetch(whole(off.x, s.x, d.x, flip_x), whole(off.y, s.y, d.y, flip_y));
    }
    if ((flags & ENLARGE) != 0 && all(mode == vec2<i32>(1))) {
        let x = position(off.x, s.x, d.x);
        let y = position(off.y, s.y, d.y);
        let left = x >> 8u;
        let right = min(left + 1, s.x - 1);
        let top = y >> 8u;
        let bottom = min(top + 1, s.y - 1);
        return mixed(mixed(fetch(left, top), fetch(left, bottom), y & 255),
                     mixed(fetch(right, top), fetch(right, bottom), y & 255), x & 255);
    }
    var xs = taps(mode.x, off.x, s.x, d.x, flip_x);
    var ys = taps(mode.y, off.y, s.y, d.y, flip_y);
    let first = fetch(xs.index[0], ys.index[0]);
    var even = true;
    var sum = vec4<f32>(0.0); // colour weighted by alpha, then alpha
    for (var j = 0; j < ys.count; j++) {
        for (var i = 0; i < xs.count; i++) {
            let p = fetch(xs.index[i], ys.index[j]);
            even = even && all(p == first);
            let aw = f32(p.a) * (xs.weight[i] * ys.weight[j]);
            sum += vec4<f32>(vec3<f32>(p.rgb), 1.0) * aw;
        }
    }
    if (even) {
        if (first.a == 0u) { return vec4<u32>(0u); }
        return first;
    }
    if (sum.a <= 0.0) { return vec4<u32>(0u); }
    let v = vec4<f32>(sum.rgb / sum.a, sum.a);
    return vec4<u32>(min(v + 0.5, vec4<f32>(255.0)));
}

fn box_distance(p: vec2<f32>, half_size: vec2<f32>, radius: f32, stroke: f32, r: vec2<f32>) -> f32 {
    let local = vec2<f32>(p.x * r.x + p.y * r.y, p.y * r.x - p.x * r.y);
    let q = abs(local) - half_size + radius;
    let sd = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
    if (stroke > 0.0) { return max(sd, -sd - stroke); }
    return sd;
}

// Coverage of the side from a to b, as Edge in core.zig.
fn edge(a: vec2<f32>, b: vec2<f32>, p: vec2<f32>, smooth_side: bool) -> f32 {
    let swapped = a.y > b.y || (a.y == b.y && a.x > b.x);
    let start = select(a, b, swapped);
    let d = select(b, a, swapped) - start;
    let e = select(1.0, -1.0, swapped) * (d.x * (p.y - start.y) - d.y * (p.x - start.x));
    if (smooth_side) {
        let len = length(d);
        var scale = 0.0;
        if (len > 0.0) { scale = 1.0 / (len * 16.0); }
        return clamp(0.5 + e * scale, 0.0, 1.0);
    }
    let owns = b.y < a.y || (b.y == a.y && b.x > a.x);
    if (e > 0.0 || (e == 0.0 && owns)) { return 1.0; }
    return 0.0;
}

fn covered(color: vec4<u32>, coverage: f32) -> vec4<u32> {
    let part = u32(clamp(coverage, 0.0, 1.0) * 255.0 + 0.5);
    return vec4<u32>(color.rgb, (color.a * part + 127u) / 255u);
}

// A turned sprite: bilinear, edges clamped to the source, as drawRotated.
fn turned_sample(off: vec2<f32>, s: vec2<i32>, d: vec2<i32>, flags: i32) -> vec4<u32> {
    var uv = off / vec2<f32>(d) * vec2<f32>(s) - 0.5;
    let last = vec2<f32>(s - vec2<i32>(1));
    if ((flags & FLIP_X) != 0) { uv.x = last.x - uv.x; }
    if ((flags & FLIP_Y) != 0) { uv.y = last.y - uv.y; }
    uv = clamp(uv, vec2<f32>(0.0), last);
    let low = vec2<i32>(uv);
    let high = min(low + vec2<i32>(1), s - vec2<i32>(1));
    let f = uv - vec2<f32>(low);
    let a = fetch(low.x, low.y);
    let b = fetch(high.x, low.y);
    let c = fetch(low.x, high.y);
    let e = fetch(high.x, high.y);
    if (all(a == b) && all(a == c) && all(a == e)) { return a; }
    let wa = f32(a.a) * (1.0 - f.x) * (1.0 - f.y);
    let wb = f32(b.a) * f.x * (1.0 - f.y);
    let wc = f32(c.a) * (1.0 - f.x) * f.y;
    let we = f32(e.a) * f.x * f.y;
    let alpha = wa + wb + wc + we;
    if (alpha <= 0.0) { return vec4<u32>(0u); }
    let rgb = (vec3<f32>(a.rgb) * wa + vec3<f32>(b.rgb) * wb + vec3<f32>(c.rgb) * wc +
               vec3<f32>(e.rgb) * we) / alpha;
    return vec4<u32>(vec4<f32>(min(vec4<f32>(rgb, alpha) + 0.5, vec4<f32>(255.0))));
}

@fragment
fn fragment(in: Varying) -> @location(0) vec4<f32> {
    let flags = in.place.z;
    let tint = (vec4<u32>(in.tint) >> vec4<u32>(0u, 8u, 16u, 24u)) & vec4<u32>(255u);
    var c = tint;
    let pixel = in.clip.xy;
    if ((flags & (SHAPE | ROTATED)) != 0) {
        if (any(pixel < vec2<f32>(in.shown.xy)) || any(pixel >= vec2<f32>(in.shown.zw))) { discard; }
    }
    if ((flags & SHAPE) != 0) {
        var coverage = 1.0;
        if ((flags & TRIANGLE) != 0) {
            let a = vec2<f32>(in.source.xy);
            let b = vec2<f32>(in.source.zw);
            let third = vec2<f32>(in.dest.xy);
            let p = floor(pixel) * 16.0 + 8.0;
            let mask = u32(flags) >> 16u;
            coverage = min(min(edge(a, b, p, (mask & 1u) != 0u), edge(b, third, p, (mask & 2u) != 0u)),
                           edge(third, a, p, (mask & 4u) != 0u));
        } else {
            coverage = clamp(0.5 - box_distance(pixel - vec2<f32>(in.source.xy) / 16.0,
                vec2<f32>(in.source.zw) / 16.0, f32(in.dest.x) / 16.0, f32(in.dest.y) / 16.0,
                turn(flags)), 0.0, 1.0);
        }
        if (coverage <= 0.0) { discard; }
        c = covered(c, coverage);
    } else if ((flags & ROTATED) != 0) {
        base_at = in.source.xy + in.place.xy;
        own = (flags & LARGE) != 0;
        let half_size = vec2<f32>(in.dest.zw) * 0.5;
        let p = pixel - vec2<f32>(in.dest.xy) - half_size;
        let r = turn(flags);
        let coverage = clamp(0.5 - box_distance(p, half_size, 0.0, 0.0, r), 0.0, 1.0);
        if (coverage <= 0.0) { discard; }
        let local = vec2<f32>(p.x * r.x + p.y * r.y, p.y * r.x - p.x * r.y);
        c = turned_sample(local + half_size, in.source.zw, in.dest.zw, flags);
        if (in.tint != 0xffffffffu) { c = (c * tint + vec4<u32>(127u)) / vec4<u32>(255u); }
        if (coverage < 1.0) { c = covered(c, coverage); }
    } else if ((flags & SOLID) == 0) {
        base_at = in.source.xy + in.place.xy;
        own = (flags & LARGE) != 0;
        let off = vec2<i32>(floor(in.position)) - in.dest.xy;
        c = sampled(off, in.source.zw, in.dest.zw, flags);
        if (in.tint != 0xffffffffu) { c = (c * tint + vec4<u32>(127u)) / vec4<u32>(255u); }
    }
    // Premultiplied. No coverage leaves the target in place: (SrcAlpha, One).
    let v = vec4<f32>(c) / 255.0;
    return vec4<f32>(v.rgb * v.a, select(v.a, 0.0, (flags & ADDITIVE) != 0));
}
