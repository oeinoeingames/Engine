#version 460

// Depth prepass for cut-out materials: cover exactly what world.frag covers.
layout(std140, binding = 0) uniform Scene {
    mat4 viewProjection;
    mat4 lightViewProjection;
    vec4 eyeAmbient;
    vec4 directionIntensity;
    vec4 lightColorShadow;
    vec4 points[4];
    vec4 environment;
    vec4 materialOptions;
};

layout(binding = 4) uniform sampler2D aux;
layout(location = 5) in vec4 uvFlags;
layout(location = 6) in vec4 uvRect;
layout(location = 7) in vec4 emissionCutoff;
layout(location = 0) out vec4 colorOut;

void main() {
    float coverage = 1.0;
    if (emissionCutoff.w > 0.0) {
        float alpha = 1.0;
        if (uvFlags.z > 0.5 && materialOptions.z > 0.5) {
            vec2 uv = uvFlags.xy;
            if (uvFlags.z > 1.5) {
                // Boolean mix keeps repeat/clamp exact and produces stable DKSH with uam 1.1.
                bool repeatTile = uvFlags.z < 2.5 || (uvFlags.z > 3.5 && uvFlags.z < 4.5);
                vec2 tile = mix(clamp(uv, 0.0, 1.0), fract(uv), bvec2(repeatTile));
                uv = uvRect.xy + tile * uvRect.zw;
            }
            alpha = textureLod(aux, uv, 0.0).a;
        }
        if (materialOptions.w > 0.5)
            coverage = clamp((alpha - emissionCutoff.w) * 1.18 + 0.5, 0.0, 1.0);
        else if (alpha < emissionCutoff.w) discard;
    }
    colorOut = vec4(0.0, 0.0, 0.0, coverage);
}
