#version 460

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

layout(binding = 1) uniform sampler2D shadowDepth;
layout(binding = 2) uniform sampler2D colors;
layout(binding = 3) uniform sampler2D normals;
layout(binding = 4) uniform sampler2D aux;
layout(binding = 5) uniform sampler2D environmentAtlas;
layout(location = 4) in vec4 tangent;
layout(location = 5) in vec4 uvFlags;
layout(location = 6) in vec4 uvRect;
layout(location = 7) in vec4 emissionCutoff;

layout(location = 0) in vec4 positionOut;
layout(location = 1) in vec4 normalOut;
layout(location = 2) in vec4 albedoOut;
layout(location = 3) in vec4 lightClip;
layout(location = 0) out vec4 colorOut;

const float pi = 3.14159265;

float visibility(float normalLight) {
    float texel = lightColorShadow.w;
    if (texel == 0.0 || lightClip.w <= 0.0) {
        return 1.0;
    }
    vec3 ndc = lightClip.xyz / lightClip.w;
    vec2 uv = ndc.xy * vec2(0.5, -0.5) + 0.5;
    if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0))) ||
        ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    float depth = ndc.z - mix(0.0015, 0.0003, normalLight);
    // The 3x3 comparison filter in four fetches: each gather covers a 2x2
    // block, and the weights count every one of the nine texels once.
    vec2 corner = floor(uv / texel);
    float sum = 0.0;
    sum += dot(vec4(lessThanEqual(vec4(depth), textureGather(shadowDepth, corner * texel))),
               vec4(0.5, 0.25, 0.5, 1.0));
    sum += dot(vec4(lessThanEqual(vec4(depth), textureGather(shadowDepth, (corner + vec2(1, 0)) * texel))),
               vec4(0.25, 0.5, 1.0, 0.5));
    sum += dot(vec4(lessThanEqual(vec4(depth), textureGather(shadowDepth, (corner + vec2(0, 1)) * texel))),
               vec4(1.0, 0.5, 0.25, 0.5));
    sum += dot(vec4(lessThanEqual(vec4(depth), textureGather(shadowDepth, (corner + vec2(1, 1)) * texel))),
               vec4(0.5, 1.0, 0.5, 0.25));
    return sum / 9.0;
}

vec3 unitVector(vec3 value) {
    return value * inversesqrt(max(dot(value, value), 1e-10));
}

float smith(float cosine, float alphaSquared) {
    return 2.0 * cosine / max(cosine + sqrt(alphaSquared +
                                           (1.0 - alphaSquared) * cosine * cosine), 1e-5);
}

vec3 toneMap(vec3 hdr) {
    hdr = max(hdr, vec3(0.0));
    return clamp(hdr * (2.51 * hdr + 0.03) /
                 (hdr * (2.43 * hdr + 0.59) + 0.14), 0.0, 1.0);
}

float saturate(float x) {return clamp(x,0.0,1.0);}

vec3 brdf(vec3 n, vec3 l, vec3 view, vec3 albedo, vec3 f0,
            float metal, float alpha2, float nv) {
    float nl = saturate(dot(n,l));
    vec3 h = unitVector(l+view);
    float nh = saturate(dot(n,h));
    float d = nh*nh*(alpha2-1.0f)+1.0f;
    float distribution = alpha2 / max(pi*d*d, 1e-7f);
    float geometry = smith(nl,alpha2)*smith(nv,alpha2);
    float f = 1.0f-saturate(dot(view,h));
    vec3 fresnel = f0+(1.0f-f0)*(f*f*f*f*f);
    vec3 specular = distribution*geometry*fresnel/max(4.0f*nl*nv,1e-5f);
    vec3 diffuse = (1.0f-fresnel)*(1.0f-metal)*albedo/pi;
    return (diffuse+specular)*nl;
}

vec2 materialUv(vec2 uv, float mapped) {
    if (mapped <= 1.5) return uv;
    // Boolean mix keeps repeat/clamp exact and produces stable DKSH with uam 1.1.
    bool repeatTile = mapped < 2.5 || (mapped > 3.5 && mapped < 4.5);
    vec2 tile = mix(clamp(uv, 0.0, 1.0), fract(uv), bvec2(repeatTile));
    return uvRect.xy + tile * uvRect.zw;
}

vec3 sampleEnvironmentLevel(vec2 uv, float level) {
    vec2 size = environment.xy * exp2(-level);
    vec2 atlas = vec2(environment.x, 2.0 * environment.y);
    vec2 offset = vec2(0.0, atlas.y - 2.0 * size.y);
    vec2 coordinate = (offset + 0.5 + uv * (size - 1.0)) / atlas;
    return textureLod(environmentAtlas, coordinate, 0.0).rgb;
}

vec2 environmentUv(vec3 direction) {
    float azimuth = dot(direction.xz, direction.xz) > 1e-10
                  ? atan(direction.z, direction.x) : 0.0;
    return vec2(fract(0.5 + (azimuth + environment.w) / (2.0 * pi)),
                acos(clamp(direction.y, -1.0, 1.0)) / pi);
}

vec3 sampleEnvironment(vec3 direction, float level) {
    vec2 uv = environmentUv(direction);
    float lower = floor(level);
    return mix(sampleEnvironmentLevel(uv, lower),
               sampleEnvironmentLevel(uv, min(lower + 1.0, 5.0)), fract(level)) * environment.z;
}

void main() {
    vec3 position = positionOut.xyz;
    vec3 n = unitVector(normalOut.xyz);
    vec3 view = unitVector(eyeAmbient.xyz - position);
    vec3 l = unitVector(directionIntensity.xyz);
    vec3 albedo = max(albedoOut.rgb, vec3(0.0));
    float roughness = positionOut.w, metal = normalOut.w;
    float emissive = albedoOut.w;
    vec3 sunColor = lightColorShadow.rgb*directionIntensity.w;
    float ambientLevel = eyeAmbient.w;
    vec4 materialAux = vec4(1.0);
    float ambientVisibility = 1.0 - saturate(uvFlags.w);
    if (uvFlags.z > 0.5f) {
        vec2 uv = materialUv(uvFlags.xy, uvFlags.z);
        if (materialOptions.z > 0.5) materialAux = textureLod(aux, uv, 0.0);
        vec4 base = textureLod(colors, uv, 0.0);
        vec4 bump = textureLod(normals, uv, 0.0);
        albedo *= base.rgb;
        roughness *= base.a;
        if (uvFlags.z > 3.5) ambientVisibility *= bump.b;
        metal *= bump.a;
        if (abs(tangent.w) > 0.5f) {
            vec3 t = unitVector(tangent.xyz - n*dot(n,tangent.xyz));
            vec3 b = cross(n,t)*sign(tangent.w);
            vec3 mapped = bump.rgb*2.0f-1.0f;
            if (uvFlags.z > 3.5) mapped.z = sqrt(saturate(1.0-dot(mapped.xy,mapped.xy)));
            n = unitVector(t*mapped.x+b*mapped.y+n*mapped.z);
        }
    }
    float coverage = 1.0;
    if (emissionCutoff.w > 0.0) {
        if (materialOptions.w > 0.5)
            coverage = saturate((materialAux.a-emissionCutoff.w)*1.18+0.5);
        else if (materialAux.a < emissionCutoff.w) discard;
    }
    roughness = clamp(roughness,0.045f,1.0f);
    metal = saturate(metal);
    vec3 emission = albedo * emissive + emissionCutoff.rgb * materialAux.rgb;
    int debugView = int(materialOptions.y);
    switch (debugView) {
        case 1: colorOut = vec4(albedo, 1.0); return;
        case 2: colorOut = vec4(n * 0.5 + 0.5, 1.0); return;
        case 3: colorOut = vec4(vec3(roughness), 1.0); return;
        case 4: colorOut = vec4(vec3(metal), 1.0); return;
        case 5: colorOut = vec4(fract(uvFlags.xy), 0.0, 1.0); return;
        case 6: colorOut = vec4(vec3(gl_FragCoord.z), 1.0); return;
        case 7: colorOut = vec4(vec3(visibility(saturate(dot(n,l)))), 1.0); return;
        case 10: colorOut = vec4(vec3(ambientVisibility), 1.0); return;
        case 9: colorOut = vec4(toneMap(emission), 1.0); return;
    }

    float nv = saturate(dot(n,view));
    vec3 f0 = mix(vec3(0.04f),albedo,metal);
    vec3 reflected = n*(2.0f*nv)-view;
    vec3 env = mix(vec3(0.29f,0.23f,0.30f),vec3(0.64f,0.92f,1.42f),
                   saturate(reflected.y*0.5f+0.5f));
    if (environment.x > 0.0) {
        env = sampleEnvironment(reflect(-view, n), roughness * 5.0);
    }
    vec3 reflection = f0 * env * (1.0 - 0.6 * roughness);
    if (debugView == 8) {
        colorOut = vec4(toneMap(reflection), 1.0);
        return;
    }

    // Surfaces facing away from a light get nothing from it, so skip the work.
    float sunFacing = dot(n,l);
    float shadowFactor = sunFacing > 0.0 ? visibility(saturate(sunFacing)) : 0.0;
    float a2 = roughness*roughness;
    a2 *= a2;
    vec3 direct = vec3(0.0);
    if (shadowFactor > 0.0)
        direct = brdf(n,l,view,albedo,f0,metal,a2,nv)*sunColor*shadowFactor;
    for (int i=0; i<2; ++i) {
        vec4 pr = points[2*i];
        vec4 radiance = points[2*i+1];
        if (pr.w <= 0.0f || radiance.w <= 0.0f) continue;
        vec3 delta = pr.xyz-position;
        float dist2 = dot(delta,delta);
        float rangeFactor = dist2/(pr.w*pr.w);
        float falloff = saturate(1.0f-rangeFactor*rangeFactor);
        if (falloff > 0.0f && dot(n,delta) > 0.0f) {
            direct += brdf(n,unitVector(delta),view,albedo,f0,metal,a2,nv)*radiance.rgb*
                      (radiance.w*falloff*falloff/(dist2+0.05f));
        }
    }
    vec3 sky = mix(vec3(0.23f,0.18f,0.20f),vec3(0.75f,0.92f,1.22f),
                     saturate(n.y*0.5f+0.5f));
    if (environment.x > 0.0) {
        sky = sampleEnvironmentLevel(environmentUv(n), 5.0) * environment.z;
    }
    vec3 ambient = albedo * sky * (1.0 - metal) + reflection;
    vec3 hdr = direct + ambient * (ambientLevel * ambientVisibility) + emission;
    colorOut = vec4(toneMap(hdr * materialOptions.x), coverage);
}
