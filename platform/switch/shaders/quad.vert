#version 460

layout(location = 0) in ivec4 shown;
layout(location = 1) in ivec4 dest;
layout(location = 2) in ivec4 source;
layout(location = 3) in uint tint;
layout(location = 4) in uint flags;

layout(std140, binding = 0) uniform Canvas { vec2 size; } canvas;

layout(location = 0) out vec2 position;
layout(location = 1) flat out ivec4 destOut;
layout(location = 2) flat out ivec4 sourceOut;
layout(location = 3) flat out vec4 tintOut;
layout(location = 4) flat out uint flagsOut;
layout(location = 5) flat out ivec4 shownOut;

const uint SHAPE = 2u, TRIANGLE = 4u, ROTATED = 8u;

vec2 turn(uint flags) {
    float angle = float(flags >> 16) * (6.2831853 / 65536.0);
    return flags >> 16 == 0u ? vec2(1.0, 0.0) : vec2(cos(angle), sin(angle));
}

void main() {
    ivec2 corner = ivec2(gl_VertexID & 1, gl_VertexID >> 1);
    position = vec2(mix(shown.xy, shown.zw, bvec2(corner)));
    destOut = dest;
    sourceOut = source;
    tintOut = unpackUnorm4x8(tint);
    flagsOut = flags;
    shownOut = shown;
    bool box = (flags & (SHAPE | TRIANGLE)) == SHAPE;
    if (box || (flags & ROTATED) != 0u) {
        // Only the turned rectangle, a pixel wider, so that a long diagonal
        // does not shade its whole bounds. The fragment stage clips.
        vec2 center = box ? vec2(source.xy) / 16.0 : vec2(dest.xy) + vec2(dest.zw) * 0.5;
        vec2 halfSize = box ? vec2(source.zw) / 16.0 : vec2(dest.zw) * 0.5;
        vec2 local = (vec2(corner) * 2.0 - 1.0) * (halfSize + 1.0);
        vec2 r = turn(flags);
        position = center + vec2(local.x * r.x - local.y * r.y, local.x * r.y + local.y * r.x);
    }
    gl_Position = vec4(position / canvas.size * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
}
