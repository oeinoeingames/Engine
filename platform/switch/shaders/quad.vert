#version 460

layout(location = 0) in ivec4 shown;
layout(location = 1) in ivec4 dest;
layout(location = 2) in ivec4 source;
layout(location = 3) in uint tint;

layout(std140, binding = 0) uniform Canvas { vec2 size; } canvas;

layout(location = 0) out vec2 position;
layout(location = 1) flat out ivec4 destOut;
layout(location = 2) flat out ivec4 sourceOut;
layout(location = 3) flat out vec4 tintOut;

void main() {
    ivec2 corner = ivec2(gl_VertexID & 1, gl_VertexID >> 1);
    position = vec2(mix(shown.xy, shown.zw, bvec2(corner)));
    destOut = dest;
    sourceOut = source;
    tintOut = unpackUnorm4x8(tint);
    gl_Position = vec4(position / canvas.size * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
}
