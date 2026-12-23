#version 460

layout(binding = 4) uniform sampler2D aux;
layout(location = 0) in vec3 uvMapped;
layout(location = 1) in vec4 uvRect;
layout(location = 2) in float cutoff;

void main() {
    if (cutoff <= 0.0 || uvMapped.z <= 0.5) return;
    vec2 uv = uvMapped.xy;
    if (uvMapped.z > 1.5) {
        // Boolean mix keeps repeat/clamp exact and produces stable DKSH with uam 1.1.
        bool repeatTile = uvMapped.z < 2.5 || (uvMapped.z > 3.5 && uvMapped.z < 4.5);
        vec2 tile = mix(clamp(uv, 0.0, 1.0), fract(uv), bvec2(repeatTile));
        uv = uvRect.xy + tile * uvRect.zw;
    }
    if (textureLod(aux, uv, 0.0).a < cutoff) discard;
}
