#version 460

layout(location = 0) in vec4 positionRoughness;
layout(location = 4) in vec4 inFlags;
layout(location = 5) in vec4 inUvRect;
layout(location = 6) in vec4 inEmission;

layout(location = 0) out vec3 uvMapped;
layout(location = 1) out vec4 uvRect;
layout(location = 2) out float cutoff;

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

void main() {
    uvMapped = inFlags.xyz;
    uvRect = inUvRect;
    cutoff = inEmission.w;
    gl_Position = lightViewProjection * vec4(positionRoughness.xyz, 1.0);
}
