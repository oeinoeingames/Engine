#version 460

layout(binding = 0) uniform sampler2D ui;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colorOut;

layout(location = 1) flat in int fxaa;
#define READ(p) textureLod(ui, p, 0.0).rgb
vec3 filterEdges() {
    vec2 pixel = 1.0 / vec2(textureSize(ui,0));
    const vec3 weights = vec3(0.299,0.587,0.114);
    vec3 center = READ(uv);
    float mid = dot(center, weights);
    float nw = dot(READ(uv - pixel), weights);
    float ne = dot(READ(uv + vec2(pixel.x, -pixel.y)), weights);
    float sw = dot(READ(uv + vec2(-pixel.x, pixel.y)), weights);
    float se = dot(READ(uv + pixel), weights);
    float lo = min(mid, min(min(nw,ne), min(sw,se)));
    float hi = max(mid, max(max(nw,ne), max(sw,se)));
    if (hi-lo < max(0.015625, hi*0.125)) return center;
    vec2 edge = vec2(sw+se-nw-ne, nw+sw-ne-se);
    float bias = max((nw+ne+sw+se)*0.03125, 0.0078125);
    edge = clamp(edge / (min(abs(edge.x),abs(edge.y))+bias), -8.0, 8.0)*pixel;
    vec3 inner = (READ(uv-edge/6.0)+READ(uv+edge/6.0))*0.5;
    vec3 wide = inner*0.5 + (READ(uv-edge*0.5)+READ(uv+edge*0.5))*0.25;
    float luma = dot(wide, weights);
    return luma < lo || luma > hi ? inner : wide;
}

void main() {
    if (fxaa != 0) colorOut = vec4(filterEdges(),1.0);
    else colorOut = texture(ui, uv);
}
