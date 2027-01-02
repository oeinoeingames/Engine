#version 460

layout(binding = 0) uniform sampler2D image;

layout(location = 0) in vec2 position;
layout(location = 1) flat in ivec4 dest;
layout(location = 2) flat in ivec4 source;
layout(location = 3) flat in vec4 tint;
layout(location = 4) flat in uint flags;
layout(location = 5) flat in ivec4 shown;
layout(location = 0) out vec4 colorOut;

const uint ADDITIVE = 1u, SHAPE = 2u, TRIANGLE = 4u, ROTATED = 8u;

vec2 turn(uint flags) {
    float angle = float(flags >> 16) * (6.2831853 / 65536.0);
    return flags >> 16 == 0u ? vec2(1.0, 0.0) : vec2(cos(angle), sin(angle));
}

float boxDistance(vec2 p, vec2 halfSize, float radius, float stroke, vec2 r) {
    vec2 local = vec2(p.x * r.x + p.y * r.y, p.y * r.x - p.x * r.y);
    vec2 q = abs(local) - halfSize + radius;
    float sd = min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - radius;
    return stroke > 0.0 ? max(sd, -sd - stroke) : sd;
}

// Coverage of the side from a to b, as Edge in core.zig.
float edge(vec2 a, vec2 b, vec2 p, bool smoothSide) {
    bool swapped = a.y > b.y || (a.y == b.y && a.x > b.x);
    vec2 start = swapped ? b : a, d = (swapped ? a : b) - start;
    float e = (swapped ? -1.0 : 1.0) * (d.x * (p.y - start.y) - d.y * (p.x - start.x));
    if (smoothSide) {
        float len = length(d);
        return clamp(0.5 + e * (len > 0.0 ? 1.0 / (len * 16.0) : 0.0), 0.0, 1.0);
    }
    bool owns = b.y < a.y || (b.y == a.y && b.x > a.x);
    return e > 0.0 || (e == 0.0 && owns) ? 1.0 : 0.0;
}

// A turned sprite: bilinear, edges clamped to the source, as drawRotated.
vec4 turnedSample(vec2 local) {
    ivec2 size = abs(source.zw);
    // source.xy is the far edge on a mirrored axis.
    ivec2 origin = source.xy + min(source.zw, ivec2(0));
    vec2 uv = local / vec2(dest.zw) * vec2(size) - 0.5, last = vec2(size - 1);
    uv = mix(uv, last - uv, lessThan(source.zw, ivec2(0)));
    uv = clamp(uv, vec2(0.0), last);
    ivec2 low = ivec2(uv), high = min(low + 1, size - 1);
    vec2 f = uv - vec2(low);
    vec4 a = texelFetch(image, origin + low, 0), b = texelFetch(image, origin + ivec2(high.x, low.y), 0);
    vec4 c = texelFetch(image, origin + ivec2(low.x, high.y), 0), e = texelFetch(image, origin + high, 0);
    float wa = a.a * (1.0 - f.x) * (1.0 - f.y), wb = b.a * f.x * (1.0 - f.y);
    float wc = c.a * (1.0 - f.x) * f.y, we = e.a * f.x * f.y;
    float alpha = wa + wb + wc + we;
    if (alpha <= 0.0) return vec4(0.0);
    return vec4((a.rgb * wa + b.rgb * wb + c.rgb * wc + e.rgb * we) / alpha, alpha);
}

void main() {
    if ((flags & (SHAPE | ROTATED)) != 0u &&
        (any(lessThan(position, vec2(shown.xy))) || any(greaterThanEqual(position, vec2(shown.zw))))) discard;
    vec4 color = tint;
    if ((flags & SHAPE) != 0u) {
        float coverage = 1.0;
        if ((flags & TRIANGLE) != 0u) {
            vec2 a = vec2(source.xy), b = vec2(source.zw), third = vec2(dest.xy);
            vec2 p = floor(position) * 16.0 + 8.0;
            uint mask = flags >> 16;
            coverage = min(min(edge(a, b, p, (mask & 1u) != 0u), edge(b, third, p, (mask & 2u) != 0u)),
                           edge(third, a, p, (mask & 4u) != 0u));
        } else {
            coverage = clamp(0.5 - boxDistance(position - vec2(source.xy) / 16.0, vec2(source.zw) / 16.0,
                float(dest.x) / 16.0, float(dest.y) / 16.0, turn(flags)), 0.0, 1.0);
        }
        if (coverage <= 0.0) discard;
        color.a *= coverage;
    } else if ((flags & ROTATED) != 0u) {
        vec2 halfSize = vec2(dest.zw) * 0.5, p = position - vec2(dest.xy) - halfSize, r = turn(flags);
        float coverage = clamp(0.5 - boxDistance(p, halfSize, 0.0, 0.0, r), 0.0, 1.0);
        if (coverage <= 0.0) discard;
        color *= turnedSample(vec2(p.x * r.x + p.y * r.y, p.y * r.x - p.x * r.y) + halfSize);
        color.a *= coverage;
    } else {
        // The same integer texel choice as the CPU rasterizer. A negative source
        // size walks backwards from the last texel. Solid colors sample a white texel.
        ivec2 step = (ivec2(floor(position)) - dest.xy) * abs(source.zw) / dest.zw;
        color *= texelFetch(image, source.xy + step * sign(source.zw), 0);
    }
    // Premultiplied. No coverage leaves the target in place: (SrcAlpha, One).
    colorOut = vec4(color.rgb * color.a, (flags & ADDITIVE) != 0u ? 0.0 : color.a);
}
