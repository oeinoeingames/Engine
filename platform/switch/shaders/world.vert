#version 460

layout(location = 0) in vec4 positionRoughness;
layout(location = 1) in vec4 normalMetallic;
layout(location = 2) in vec4 albedoEmissive;

layout(location = 3) in vec4 inTangent;
layout(location = 4) in vec4 inFlags;
layout(location = 5) in vec4 inUvRect;
layout(location = 6) in vec4 inEmission;
layout(location = 4) out vec4 outTangent;
layout(location = 5) out vec4 outFlags;
layout(location = 6) out vec4 outUvRect;
layout(location = 7) out vec4 outEmission;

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

layout(location = 0) out vec4 positionOut;
layout(location = 1) out vec4 normalOut;
layout(location = 2) out vec4 albedoOut;
layout(location = 3) out vec4 lightClip;

void main() {
    vec4 position = vec4(positionRoughness.xyz, 1.0);
    gl_Position = viewProjection * position;
    lightClip = lightViewProjection * position;
    positionOut = positionRoughness;
    normalOut = normalMetallic;
    outTangent = inTangent;
    outFlags = inFlags;
    outUvRect = inUvRect;
    outEmission = inEmission;
    albedoOut = albedoEmissive;
}
