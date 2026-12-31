#version 460

layout(binding = 0) uniform sampler2D image;

layout(location = 0) in vec2 position;
layout(location = 1) flat in ivec4 dest;
layout(location = 2) flat in ivec4 source;
layout(location = 3) flat in vec4 tint;
layout(location = 0) out vec4 colorOut;

void main() {
    // The same integer texel choice as the CPU rasterizer. A negative source
    // size walks backwards from the last texel. One path for every quad: solid
    // colors sample a white texel.
    ivec2 step = (ivec2(floor(position)) - dest.xy) * abs(source.zw) / dest.zw;
    colorOut = texelFetch(image, source.xy + step * sign(source.zw), 0) * tint;
}
