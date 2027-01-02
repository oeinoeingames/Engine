// WebGL2 renderer for EngineFrame packets. Shading follows platform/macos/shaders.inc.
const VERTEX_BYTES = 112;
const FULLSCREEN = `#version 300 es
uniform float flip;
out vec2 uv;
void main() {
    vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0);
    uv = p * vec2(0.5, 0.5 * flip) + 0.5;
    gl_Position = vec4(p, 0.0, 1.0);
}`;
const HEADER = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
precision highp sampler2DShadow;
`;
// The world target stores linear light through its sRGB format. The canvas has no
// sRGB format, so the last pass encodes explicitly.
const PRESENT = HEADER + `
uniform sampler2D source;
in vec2 uv;
out vec4 color;
void main() {
    vec3 c = texture(source, uv).rgb;
    color = vec4(mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055,
                     vec3(greaterThan(c, vec3(0.0031308)))), 1.0);
}`;
// Uploading to an sRGB texture every frame is several times slower than RGBA8 in
// Chromium on Metal. Nearest filtering lets the shader decode with the same result.
const OVERLAY = HEADER + `
uniform sampler2D source;
in vec2 uv;
out vec4 color;
void main() {
    vec4 c = texture(source, uv);
    color = vec4(mix(c.rgb / 12.92, pow((c.rgb + 0.055) / 1.055, vec3(2.4)),
                     vec3(greaterThan(c.rgb, vec3(0.04045)))), c.a);
}`;
const FXAA = HEADER + `
uniform sampler2D source;
in vec2 uv;
out vec4 color;
vec3 take(vec2 p) { return textureLod(source, p, 0.0).rgb; }
void main() {
    vec2 pixel = 1.0 / vec2(textureSize(source, 0));
    const vec3 weights = vec3(0.299, 0.587, 0.114);
    vec3 center = take(uv);
    float mid = dot(center, weights);
    float nw = dot(take(uv - pixel), weights);
    float ne = dot(take(uv + vec2(pixel.x, -pixel.y)), weights);
    float sw = dot(take(uv + vec2(-pixel.x, pixel.y)), weights);
    float se = dot(take(uv + pixel), weights);
    float lo = min(mid, min(min(nw, ne), min(sw, se)));
    float hi = max(mid, max(max(nw, ne), max(sw, se)));
    color = vec4(center, 1.0);
    if (hi - lo < max(0.015625, hi * 0.125)) return;
    vec2 edge = vec2(sw + se - nw - ne, nw + sw - ne - se);
    float bias = max((nw + ne + sw + se) * 0.03125, 0.0078125);
    edge = clamp(edge / (min(abs(edge.x), abs(edge.y)) + bias), -8.0, 8.0) * pixel;
    vec3 inner = (take(uv - edge / 6.0) + take(uv + edge / 6.0)) * 0.5;
    vec3 wide = inner * 0.5 + (take(uv - edge * 0.5) + take(uv + edge * 0.5)) * 0.25;
    float luma = dot(wide, weights);
    color.rgb = luma < lo || luma > hi ? inner : wide;
}`;
const ATTRIBUTES = `
layout(location = 0) in vec4 positionRoughness;
layout(location = 1) in vec4 normalMetallic;
layout(location = 2) in vec4 albedoEmissive;
layout(location = 3) in vec4 tangent;
layout(location = 4) in vec4 uvFlags;
layout(location = 5) in vec4 uvRect;
layout(location = 6) in vec4 emissionCutoff;
`;
// Engine clip space has z in 0..w. gl_FragCoord.z then matches the other hosts.
const CLIP = `
vec4 clipSpace(vec4 p) { return vec4(p.xy, 2.0 * p.z - p.w, p.w); }
`;
const MATERIAL_UV = `
vec2 materialUv(vec2 uv, float mapped, vec4 rect) {
    if (mapped <= 1.5) return uv;
    bool repeatTile = mapped < 2.5 || (mapped > 3.5 && mapped < 4.5);
    return rect.xy + (repeatTile ? fract(uv) : clamp(uv, 0.0, 1.0)) * rect.zw;
}
`;
const SHADOW_VERTEX = HEADER + ATTRIBUTES + CLIP + `
uniform mat4 lightViewProjection;
out vec3 vMapped;
out vec4 vRect;
out float vCutoff;
void main() {
    gl_Position = clipSpace(lightViewProjection * vec4(positionRoughness.xyz, 1.0));
    vMapped = uvFlags.xyz;
    vRect = uvRect;
    vCutoff = emissionCutoff.w;
}`;
const SHADOW_FRAGMENT = HEADER + MATERIAL_UV + `
uniform sampler2D aux;
in vec3 vMapped;
in vec4 vRect;
in float vCutoff;
void main() {
    if (vCutoff > 0.0 && vMapped.z > 0.5 &&
        textureLod(aux, materialUv(vMapped.xy, vMapped.z, vRect), 0.0).a < vCutoff) discard;
}`;
const WORLD_VERTEX = HEADER + ATTRIBUTES + CLIP + `
uniform mat4 viewProjection;
uniform mat4 lightViewProjection;
out vec4 vPosition, vNormal, vAlbedo, vTangent, vFlags, vRect, vEmission, vLight;
void main() {
    vec4 world = vec4(positionRoughness.xyz, 1.0);
    gl_Position = clipSpace(viewProjection * world);
    vLight = lightViewProjection * world;
    vPosition = positionRoughness;
    vNormal = normalMetallic;
    vAlbedo = albedoEmissive;
    vTangent = tangent;
    vFlags = uvFlags;
    vRect = uvRect;
    vEmission = emissionCutoff;
}`;
const WORLD_FRAGMENT = HEADER + MATERIAL_UV + `
uniform vec4 eyeAmbient, directionIntensity, colorShadow, points[4], environment;
uniform vec4 options; // exposure, debug view, unused, MSAA coverage
uniform sampler2DShadow shadowMap;
uniform sampler2D colors, normals, aux, atlas;
in vec4 vPosition, vNormal, vAlbedo, vTangent, vFlags, vRect, vEmission, vLight;
out vec4 color;
const float PI = 3.14159265;

float saturate(float x) { return clamp(x, 0.0, 1.0); }
vec2 saturate(vec2 x) { return clamp(x, 0.0, 1.0); }
vec3 unitVector(vec3 v) { return v * inversesqrt(max(dot(v, v), 1e-10)); }

float visibility(float normalLight) {
    if (colorShadow.w <= 0.0 || vLight.w <= 0.0) return 1.0;
    vec3 ndc = vLight.xyz / vLight.w;
    vec2 uv = ndc.xy * 0.5 + 0.5; // Row zero is the bottom of a GL target.
    if (any(lessThan(uv, vec2(0.0))) || any(greaterThan(uv, vec2(1.0))) ||
        ndc.z < 0.0 || ndc.z > 1.0) return 1.0;
    float depth = ndc.z - mix(0.0015, 0.0003, normalLight);
    float sum = 0.0;
    for (int y = -1; y <= 1; ++y)
        for (int x = -1; x <= 1; ++x)
            sum += textureLod(shadowMap, vec3(uv + vec2(x, y) / colorShadow.w, depth), 0.0);
    return sum / 9.0;
}
float smithGgx(float c, float a2) {
    return 2.0 * c / max(c + sqrt(a2 + (1.0 - a2) * c * c), 1e-5);
}
vec3 toneMap(vec3 hdr) {
    hdr = clamp(hdr, 0.0, 65504.0);
    return clamp(hdr * (2.51 * hdr + 0.03) / (hdr * (2.43 * hdr + 0.59) + 0.14), 0.0, 1.0);
}
vec3 brdf(vec3 n, vec3 l, vec3 view, vec3 albedo, vec3 f0, float metal, float a2, float nv) {
    float nl = saturate(dot(n, l));
    vec3 h = unitVector(l + view);
    float nh = saturate(dot(n, h));
    float d = nh * nh * (a2 - 1.0) + 1.0;
    float distribution = a2 / max(PI * d * d, 1e-7);
    float geometry = smithGgx(nl, a2) * smithGgx(nv, a2);
    float f = 1.0 - saturate(dot(view, h));
    vec3 fresnel = f0 + (1.0 - f0) * (f * f * f * f * f);
    vec3 specular = distribution * geometry * fresnel / max(4.0 * nl * nv, 1e-5);
    vec3 diffuse = (1.0 - fresnel) * (1.0 - metal) * albedo / PI;
    return (diffuse + specular) * nl;
}
vec3 environmentLevel(vec2 uv, float level) {
    vec2 size = max(environment.xy * exp2(-level), 1.0);
    vec2 extent = environment.xy * vec2(1.0, 2.0);
    vec2 texel = vec2(0.0, extent.y - 2.0 * size.y) + 0.5 + uv * (size - 1.0);
    return textureLod(atlas, texel / extent, 0.0).rgb;
}
vec2 environmentUv(vec3 d) {
    float azimuth = dot(d.xz, d.xz) > 1e-10 ? atan(d.z, d.x) : 0.0;
    return vec2(fract(0.5 + (azimuth + environment.w) / (2.0 * PI)), acos(clamp(d.y, -1.0, 1.0)) / PI);
}
vec3 environmentLight(vec3 d, float level) {
    vec2 uv = environmentUv(d);
    float lower = floor(level);
    return mix(environmentLevel(uv, lower), environmentLevel(uv, min(lower + 1.0, 5.0)),
               fract(level)) * environment.z;
}
// Planar water: wave trains smaller than a pixel are filtered out.
vec3 waterRadiance(vec3 view, vec2 footprint) {
    vec2 p = vPosition.xz;
    float time = vTangent.x;
    vec2 k[6] = vec2[6](vec2(0.8, 3.1), vec2(-2.1, 6.4), vec2(3.4, 13.2),
                        vec2(-5.6, 24.1), vec2(9.3, 48.5), vec2(17.4, 80.2));
    vec2 slope = vec2(0.0);
    float swell = sin(dot(p, vec2(0.39, 0.57)) + time * 0.7);
    for (int i = 0; i < 6; ++i) {
        float n = float(i);
        float phase = dot(p, k[i]) + time * (1.2 + n * 0.93) + swell * (n + 1.0) +
                      2.7 * sin(dot(p, k[i].yx * vec2(0.17, -0.31)) + time * 0.73);
        float fade = 1.0 - smoothstep(1.0, 4.0, dot(footprint, abs(k[i])));
        slope += normalize(k[i]) * cos(phase) * fade * (0.0020 + 0.00055 * n);
    }
    vec3 waterN = normalize(vec3(slope.x, 1.0, slope.y));
    vec3 ray = reflect(-view, waterN);
    vec2 lookup = vec2(1.0 - ray.y / (-ray.z * 0.6), 0.5 + ray.x / (-ray.z * 2.4));
    vec3 reflected = textureLod(colors, vRect.xy + saturate(lookup) * vRect.zw, 0.0).rgb;
    float f = 0.02 + 0.98 * pow(1.0 - saturate(dot(waterN, view)), 5.0);
    float lightShaft = smoothstep(0.25, 0.93, ray.x + 0.55);
    vec3 scatter = mix(vec3(0.009, 0.137, 0.125), vec3(0.006, 0.086, 0.087), lightShaft);
    vec3 water = mix(scatter, reflected * vec3(0.54, 0.61, 0.67), f);
    float glint = pow(saturate(dot(ray, normalize(vec3(-0.33, 0.39, -1.0)))), 125.0);
    return water + vec3(1.0, 0.88, 0.69) * glint * max(0.0, slope.y * 16.0 + 0.045);
}
void main() {
    vec3 position = vPosition.xyz;
    float mapped = vFlags.z;
    vec2 uv = materialUv(vFlags.xy, mapped, vRect);
    vec2 dx = dFdx(uv), dy = dFdy(uv);
    vec2 footprint = abs(dFdx(position.xz)) + abs(dFdy(position.xz));
    int debugView = int(options.y);
    vec3 n = unitVector(vNormal.xyz);
    vec3 view = unitVector(eyeAmbient.xyz - position);
    if (mapped > 5.5 && debugView == 0) {
        color = vec4(toneMap(waterRadiance(view, footprint) * options.x), 1.0);
        return;
    }
    vec3 l = unitVector(directionIntensity.xyz);
    vec3 albedo = max(vAlbedo.rgb, 0.0);
    float roughness = vPosition.w, metal = vNormal.w, coverage = 1.0;
    float ao = 1.0 - saturate(vFlags.w);
    vec4 auxValue = vec4(1.0);
    if (mapped > 0.5) {
        vec4 base = textureLod(colors, uv, 0.0);
        vec4 bump = textureLod(normals, uv, 0.0);
        auxValue = textureLod(aux, uv, 0.0);
        if (vEmission.w > 0.0) {
            if (options.w > 0.5) {
                vec2 dim = vec2(textureSize(aux, 0));
                float lod = clamp(log2(max(1.0, max(length(dx * dim), length(dy * dim)))), 0.0, 4.0);
                vec2 border = exp2(ceil(lod)) / dim;
                vec2 center = vRect.xy + vRect.zw * 0.5;
                vec2 limit = max(vec2(0.0), vRect.zw * 0.5 - border);
                vec2 coord = mapped > 1.5 ? clamp(uv, center - limit, center + limit) : uv;
                auxValue = textureLod(aux, coord, lod);
                base = textureLod(colors, coord, lod);
                coverage = saturate((auxValue.a - vEmission.w) * 1.18 + 0.5);
                if (coverage < 0.01) discard;
            } else if (auxValue.a < vEmission.w) discard;
        }
        albedo *= base.rgb;
        roughness *= base.a;
        if (mapped > 3.5) ao *= bump.b;
        metal *= bump.a;
        if (abs(vTangent.w) > 0.5) {
            vec3 t = unitVector(vTangent.xyz - n * dot(n, vTangent.xyz));
            vec3 b = cross(n, t) * sign(vTangent.w);
            vec3 m = bump.rgb * 2.0 - 1.0;
            if (mapped > 3.5) m.z = sqrt(saturate(1.0 - dot(m.xy, m.xy)));
            n = unitVector(t * m.x + b * m.y + n * m.z);
        }
    }
    roughness = clamp(roughness, 0.045, 1.0);
    metal = saturate(metal);
    float nv = saturate(dot(n, view));
    float shadow = visibility(saturate(dot(n, l)));
    vec3 emission = albedo * vAlbedo.w + vEmission.rgb * auxValue.rgb;
    switch (debugView) {
        case 1: color = vec4(albedo, 1.0); return;
        case 2: color = vec4(n * 0.5 + 0.5, 1.0); return;
        case 3: color = vec4(vec3(roughness), 1.0); return;
        case 4: color = vec4(vec3(metal), 1.0); return;
        case 5: color = vec4(fract(vFlags.xy), 0.0, 1.0); return;
        case 6: color = vec4(vec3(gl_FragCoord.z), 1.0); return;
        case 7: color = vec4(vec3(shadow), 1.0); return;
        case 9: color = vec4(toneMap(emission), 1.0); return;
        case 10: color = vec4(vec3(ao), 1.0); return;
    }
    vec3 f0 = mix(vec3(0.04), albedo, metal);
    vec3 reflected = reflect(-view, n);
    vec3 env = mix(vec3(0.29, 0.23, 0.30), vec3(0.64, 0.92, 1.42), saturate(reflected.y * 0.5 + 0.5));
    vec3 sky = mix(vec3(0.23, 0.18, 0.20), vec3(0.75, 0.92, 1.22), saturate(n.y * 0.5 + 0.5));
    if (environment.x > 0.0) {
        env = environmentLight(reflected, roughness * 5.0);
        sky = environmentLevel(environmentUv(n), 5.0) * environment.z;
    }
    vec3 reflection = f0 * env * (1.0 - 0.6 * roughness);
    if (debugView == 8) { color = vec4(toneMap(reflection), 1.0); return; }

    float a2 = roughness * roughness;
    a2 *= a2;
    vec3 direct = brdf(n, l, view, albedo, f0, metal, a2, nv) *
                  colorShadow.rgb * directionIntensity.w * shadow;
    for (int i = 0; i < 2; ++i) {
        vec4 point = points[2 * i], radiance = points[2 * i + 1];
        if (point.w <= 0.0 || radiance.w <= 0.0) continue;
        vec3 delta = point.xyz - position;
        float distance2 = dot(delta, delta);
        float range = distance2 / (point.w * point.w);
        float falloff = saturate(1.0 - range * range);
        if (falloff > 0.0)
            direct += brdf(n, unitVector(delta), view, albedo, f0, metal, a2, nv) * radiance.rgb *
                      (radiance.w * falloff * falloff / (distance2 + 0.05));
    }
    vec3 ambient = albedo * sky * (1.0 - metal) + reflection;
    vec3 hdr = direct + ambient * (eyeAmbient.w * ao) + emission;
    color = vec4(toneMap(hdr * options.x), coverage);
}`;

const linear = c => {
    c = Math.min(Math.max(c, 0), 1);
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
};

// A deferred canvas sends its draw commands (EngineQuad) instead of pixels. The
// shader repeats the sampling of runtime/core.zig with whole texel fetches, so
// the picture matches the CPU rasterizer apart from the blend unit's rounding.
const QUAD_WORDS = 22, INSTANCE_WORDS = 16;
const ATLAS_SIDE = 2048, SMALL_SIDE = 512; // images up to SMALL_SIDE share the atlas
const LARGE_COUNT = 64, LARGE_BYTES = 256 * 1024 * 1024; // beyond these, unused images go
const FLIP_X = 1, FLIP_Y = 2, SOLID = 4, LARGE = 8, OPAQUE = 16, ADDITIVE = 32;
const SHAPE = 64, TRIANGLE = 128, ROTATED = 256;
const TURN = `
vec2 turn(int flags) {
    uint turned = uint(flags) >> 16u;
    float angle = float(turned) * (6.2831853 / 65536.0);
    return turned == 0u ? vec2(1.0, 0.0) : vec2(cos(angle), sin(angle));
}`;
const QUAD_VERTEX = HEADER + `
layout(location = 0) in ivec4 shown; // x0 y0 x1 y1 after clipping
layout(location = 1) in ivec4 dest;
layout(location = 2) in ivec4 source;
layout(location = 3) in ivec3 place; // atlas x y, flags
layout(location = 4) in uvec4 tint;
uniform vec2 canvas;
flat out ivec4 vDest, vSource;
flat out ivec3 vPlace;
flat out uvec4 vTint;
flat out ivec2 vMode; // 0 nearest, 1 bilinear, 2 box
flat out ivec4 vShown;
${TURN}
int pick(int s, int d) { return s > d ? 2 : d % s == 0 ? 0 : 1; }
void main() {
    vec2 at = vec2((gl_VertexID & 1) != 0 ? shown.z : shown.x, (gl_VertexID & 2) != 0 ? shown.w : shown.y);
    bool box = (place.z & ${SHAPE | TRIANGLE}) == ${SHAPE};
    if (box || (place.z & ${ROTATED}) != 0) {
        // Only the turned rectangle, a pixel wider, so that a long diagonal
        // does not shade its whole bounds. The fragment stage clips.
        vec2 center = box ? vec2(source.xy) / 16.0 : vec2(dest.xy) + vec2(dest.zw) * 0.5;
        vec2 halfSize = box ? vec2(source.zw) / 16.0 : vec2(dest.zw) * 0.5;
        vec2 local = (vec2(gl_VertexID & 1, (gl_VertexID >> 1) & 1) * 2.0 - 1.0) * (halfSize + 1.0);
        vec2 r = turn(place.z);
        at = center + vec2(local.x * r.x - local.y * r.y, local.x * r.y + local.y * r.x);
    }
    vShown = shown;
    // Row zero of the target is the top of the canvas, as in an uploaded overlay.
    gl_Position = vec4(at / canvas * 2.0 - 1.0, 0.0, 1.0);
    vDest = dest;
    vSource = source;
    vPlace = place;
    vTint = tint;
    vMode = (place.z & ${SOLID | ROTATED}) != 0 ? ivec2(0) : ivec2(pick(source.z, dest.z), pick(source.w, dest.w));
}`;
const QUAD_FRAGMENT = HEADER + `
uniform sampler2D atlas, large;
flat in ivec4 vDest, vSource;
flat in ivec3 vPlace;
flat in uvec4 vTint;
flat in ivec2 vMode;
flat in ivec4 vShown;
out vec4 color;
${TURN}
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
uvec4 covered(uvec4 c, float coverage) {
    uint part = uint(clamp(coverage, 0.0, 1.0) * 255.0 + 0.5);
    return uvec4(c.rgb, (c.a * part + 127u) / 255u);
}

uvec4 fetch(int x, int y) {
    ivec2 at = vSource.xy + vPlace.xy + ivec2(x, y);
    vec4 t = (vPlace.z & ${LARGE}) != 0 ? texelFetch(large, at, 0) : texelFetch(atlas, at, 0);
    return uvec4(t * 255.0 + 0.5);
}
int whole(int off, int s, int d, bool flip) {
    int u = int(uint(off) * uint(s) / uint(d));
    return flip ? s - 1 - u : u;
}
// The source texels one pixel reads along an axis, as axisTaps in core.zig.
// Integer positions avoid depending on how the GPU rounds a division.
int taps(int mode, int off, int s, int d, bool flip, out int index[8], out float weight[8]) {
    if (mode == 0) {
        index[0] = clamp(whole(off, s, d, flip), 0, s - 1);
        weight[0] = 1.0;
        return 1;
    }
    if (mode == 1) {
        int at = (2 * off + 1) * s;
        if (flip) at = 2 * d * s - at;
        int t = at - d;
        int base = t < 0 ? -1 : t / (2 * d);
        float part = float(t - base * 2 * d) / float(2 * d);
        index[0] = clamp(base, 0, s - 1);
        index[1] = clamp(base + 1, 0, s - 1);
        weight[0] = 1.0 - part;
        weight[1] = part;
        return 2;
    }
    int n = clamp((s + d - 1) / d, 2, 8);
    int first = flip ? 2 * n * d - 2 * n * (off + 1) : 2 * n * off;
    for (int k = 0; k < n; ++k) {
        int at = first + 2 * k + 1;
        index[k] = at < 0 ? 0 : clamp(int(uint(s) * uint(at) / uint(2 * n * d)), 0, s - 1);
        weight[k] = 1.0 / float(n);
    }
    return n;
}
// The integer path for opaque pictures, as enlarge() in core.zig.
int position(int off, int s, int d) {
    int at = (2 * off + 1) * s;
    return clamp(at / (2 * d) * 256 + at % (2 * d) * 256 / (2 * d) - 128, 0, (s - 1) * 256);
}
uvec4 mixed(uvec4 a, uvec4 b, int w) { return (a * uint(256 - w) + b * uint(w) + 128u) >> 8u; }

uvec4 sampled(ivec2 off) {
    bool flipX = (vPlace.z & ${FLIP_X}) != 0, flipY = (vPlace.z & ${FLIP_Y}) != 0;
    ivec2 s = vSource.zw, d = vDest.zw;
    if (vMode == ivec2(0)) return fetch(whole(off.x, s.x, d.x, flipX), whole(off.y, s.y, d.y, flipY));
    if ((vPlace.z & ${OPAQUE}) != 0 && vMode == ivec2(1)) {
        int x = position(off.x, s.x, d.x), y = position(off.y, s.y, d.y);
        int left = x >> 8, right = min(left + 1, s.x - 1), top = y >> 8, bottom = min(top + 1, s.y - 1);
        return mixed(mixed(fetch(left, top), fetch(left, bottom), y & 255),
                     mixed(fetch(right, top), fetch(right, bottom), y & 255), x & 255);
    }
    int xs[8], ys[8];
    float xw[8], yw[8];
    int nx = taps(vMode.x, off.x, s.x, d.x, flipX, xs, xw);
    int ny = taps(vMode.y, off.y, s.y, d.y, flipY, ys, yw);
    uvec4 first = fetch(xs[0], ys[0]);
    bool even_ = true;
    vec4 sum = vec4(0.0); // colour weighted by alpha, then alpha
    for (int j = 0; j < ny; ++j) {
        for (int i = 0; i < nx; ++i) {
            uvec4 p = fetch(xs[i], ys[j]);
            even_ = even_ && p == first;
            float aw = float(p.a) * (xw[i] * yw[j]);
            sum += vec4(vec3(p.rgb), 1.0) * aw;
        }
    }
    if (even_) return first.a == 0u ? uvec4(0u) : first;
    if (sum.a <= 0.0) return uvec4(0u);
    vec4 v = vec4(sum.rgb / sum.a, sum.a);
    return uvec4(min(v + 0.5, 255.0));
}
// A turned sprite: bilinear, edges clamped to the source, as drawRotated.
uvec4 turnedSample(vec2 off) {
    ivec2 s = vSource.zw;
    vec2 uv_ = off / vec2(vDest.zw) * vec2(s) - 0.5, last = vec2(s - 1);
    if ((vPlace.z & ${FLIP_X}) != 0) uv_.x = last.x - uv_.x;
    if ((vPlace.z & ${FLIP_Y}) != 0) uv_.y = last.y - uv_.y;
    uv_ = clamp(uv_, vec2(0.0), last);
    ivec2 low = ivec2(uv_), high = min(low + 1, s - 1);
    vec2 f = uv_ - vec2(low);
    uvec4 a = fetch(low.x, low.y), b = fetch(high.x, low.y), c = fetch(low.x, high.y), e = fetch(high.x, high.y);
    if (a == b && a == c && a == e) return a;
    float wa = float(a.a) * (1.0 - f.x) * (1.0 - f.y), wb = float(b.a) * f.x * (1.0 - f.y);
    float wc = float(c.a) * (1.0 - f.x) * f.y, we = float(e.a) * f.x * f.y;
    float alpha = wa + wb + wc + we;
    if (alpha <= 0.0) return uvec4(0u);
    vec3 rgb = (vec3(a.rgb) * wa + vec3(b.rgb) * wb + vec3(c.rgb) * wc + vec3(e.rgb) * we) / alpha;
    return uvec4(min(vec4(rgb, alpha) + 0.5, 255.0));
}
void main() {
    uvec4 c = vTint;
    vec2 pixel = gl_FragCoord.xy;
    if ((vPlace.z & ${SHAPE | ROTATED}) != 0 &&
        (any(lessThan(pixel, vec2(vShown.xy))) || any(greaterThanEqual(pixel, vec2(vShown.zw))))) discard;
    if ((vPlace.z & ${SHAPE}) != 0) {
        float coverage = 1.0;
        if ((vPlace.z & ${TRIANGLE}) != 0) {
            vec2 a = vec2(vSource.xy), b = vec2(vSource.zw), third = vec2(vDest.xy);
            vec2 p = floor(pixel) * 16.0 + 8.0;
            uint mask = uint(vPlace.z) >> 16u;
            coverage = min(min(edge(a, b, p, (mask & 1u) != 0u), edge(b, third, p, (mask & 2u) != 0u)),
                           edge(third, a, p, (mask & 4u) != 0u));
        } else {
            coverage = clamp(0.5 - boxDistance(pixel - vec2(vSource.xy) / 16.0, vec2(vSource.zw) / 16.0,
                float(vDest.x) / 16.0, float(vDest.y) / 16.0, turn(vPlace.z)), 0.0, 1.0);
        }
        if (coverage <= 0.0) discard;
        c = covered(c, coverage);
    } else if ((vPlace.z & ${ROTATED}) != 0) {
        vec2 halfSize = vec2(vDest.zw) * 0.5, p = pixel - vec2(vDest.xy) - halfSize, r = turn(vPlace.z);
        float coverage = clamp(0.5 - boxDistance(p, halfSize, 0.0, 0.0, r), 0.0, 1.0);
        if (coverage <= 0.0) discard;
        c = turnedSample(vec2(p.x * r.x + p.y * r.y, p.y * r.x - p.x * r.y) + halfSize);
        if (vTint != uvec4(255u)) c = (c * vTint + 127u) / 255u;
        if (coverage < 1.0) c = covered(c, coverage);
    } else if ((vPlace.z & ${SOLID}) == 0) {
        c = sampled(ivec2(gl_FragCoord.xy) - vDest.xy);
        if (vTint != uvec4(255u)) c = (c * vTint + 127u) / 255u;
    }
    // Premultiplied. No coverage leaves the target in place: (SrcAlpha, One).
    vec4 v = vec4(c) / 255.0;
    color = vec4(v.rgb * v.a, (vPlace.z & ${ADDITIVE}) != 0 ? 0.0 : v.a);
}`;
// The quads target holds premultiplied colour, and colour beyond its coverage is
// added light. Both are linearized, and the result stays premultiplied.
const QUAD_OVERLAY = HEADER + `
uniform sampler2D source;
in vec2 uv;
out vec4 color;
vec3 toLinear(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), vec3(greaterThan(c, vec3(0.04045))));
}
void main() {
    vec4 c = texture(source, uv);
    vec3 covered = c.a > 0.0 ? min(c.rgb / c.a, 1.0) : vec3(0.0);
    color = vec4(toLinear(covered) * c.a + toLinear(max(c.rgb - c.a, 0.0)), c.a);
}`;

class Quads {
    constructor(renderer) {
        const gl = this.gl = renderer.gl;
        this.renderer = renderer;
        renderer.program('quads', QUAD_VERTEX, QUAD_FRAGMENT, ['atlas', 'large']);
        this.limit = gl.getParameter(gl.MAX_TEXTURE_SIZE);
        this.side = Math.min(ATLAS_SIDE, this.limit);
        this.atlas = this.storage(this.side, this.side);
        this.vao = gl.createVertexArray();
        this.buffer = gl.createBuffer();
        this.fbo = gl.createFramebuffer();
        gl.bindVertexArray(this.vao);
        for (let i = 0; i < 5; ++i) {
            gl.enableVertexAttribArray(i);
            gl.vertexAttribDivisor(i, 1);
        }
        this.instances = new Int32Array(0);
        this.large = new Map();
        this.largeBytes = 0;
        this.frame = 0;
        this.forget();
    }

    storage(width, height) {
        const gl = this.gl;
        gl.activeTexture(gl.TEXTURE0);
        const id = this.renderer.texture(gl.NEAREST, gl.CLAMP_TO_EDGE);
        gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, width, height);
        return id;
    }

    forget() {
        this.entries = new Map();
        this.shelfX = this.shelfY = this.shelfHeight = 0;
    }

    upload(texture, x, y, width, height, memory, at) {
        const gl = this.gl;
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, texture);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, width, height, gl.RGBA, gl.UNSIGNED_BYTE, memory, at);
    }

    // A place in the atlas, or null when it is full.
    small(key, width, height) {
        let entry = this.entries.get(key);
        if (entry && entry.width === width && entry.height === height) return entry;
        if (this.shelfX + width > this.side) {
            this.shelfX = 0;
            this.shelfY += this.shelfHeight;
            this.shelfHeight = 0;
        }
        if (this.shelfY + height > this.side) return null;
        entry = {x: this.shelfX, y: this.shelfY, width, height, revision: null};
        this.shelfX += width;
        this.shelfHeight = Math.max(this.shelfHeight, height);
        this.entries.set(key, entry);
        return entry;
    }

    // A texture of its own, kept until the limits push it out.
    own(key, width, height) {
        let entry = this.large.get(key);
        if (entry && (entry.width !== width || entry.height !== height)) {
            this.discard(key, entry);
            entry = undefined;
        }
        if (!entry) {
            entry = {x: 0, y: 0, width, height, revision: null, texture: this.storage(width, height)};
            this.large.set(key, entry);
            this.largeBytes += width * height * 4;
        }
        entry.used = this.frame;
        return entry;
    }

    discard(key, entry) {
        this.gl.deleteTexture(entry.texture);
        this.largeBytes -= entry.width * entry.height * 4;
        this.large.delete(key);
    }

    trim() {
        if (this.large.size <= LARGE_COUNT && this.largeBytes <= LARGE_BYTES) return;
        const idle = [...this.large].filter(([, e]) => e.used !== this.frame).sort((a, b) => a[1].used - b[1].used);
        for (const [key, entry] of idle) {
            if (this.large.size <= LARGE_COUNT && this.largeBytes <= LARGE_BYTES) break;
            this.discard(key, entry);
        }
    }

    // Upload what changed and list the instances. False when the atlas filled up.
    collect({memory, words, count, width, height}, spill) {
        const out = this.instances, batches = this.batches = [];
        let n = 0, batch = null;
        for (let q = 0; q < count * QUAD_WORDS; q += QUAD_WORDS) {
            const dx = words[q + 12], dy = words[q + 13], dw = words[q + 14], dh = words[q + 15];
            const cx = words[q + 16], cy = words[q + 17];
            const x0 = Math.max(0, dx, cx), y0 = Math.max(0, dy, cy);
            const x1 = Math.min(width, dx + dw, cx + words[q + 18]), y1 = Math.min(height, dy + dh, cy + words[q + 19]);
            const tint = words[q + 7], bits = words[q + 20];
            let sx0 = x0, sy0 = y0, sx1 = x1, sy1 = y1;
            if (bits & 0x2000) {
                // The pixels a turned sprite can touch, as bounds() in graphics.rs.
                const angle = (bits >>> 16) * (6.2831853 / 65536);
                const cos = Math.abs(Math.cos(angle)), sin = Math.abs(Math.sin(angle));
                const hx = dw / 2, hy = dh / 2, ex = cos * hx + sin * hy, ey = sin * hx + cos * hy;
                sx0 = Math.max(0, cx, Math.floor(dx + hx - ex));
                sy0 = Math.max(0, cy, Math.floor(dy + hy - ey));
                sx1 = Math.min(width, cx + words[q + 18], Math.ceil(dx + hx + ex));
                sy1 = Math.min(height, cy + words[q + 19], Math.ceil(dy + hy + ey));
            }
            if (sx1 <= sx0 || sy1 <= sy0 || tint >>> 24 === 0) continue;
            const pixels = words[q] >>> 0;
            let flags = SOLID, place = null, texture = null;
            const sw = words[q + 10], sh = words[q + 11];
            if (pixels) {
                const w = words[q + 5], h = words[q + 6];
                if (w > this.limit || h > this.limit) {
                    if (!this.warned) console.warn(`Relay: a ${w}x${h} image is too large for this GPU`);
                    this.warned = true;
                    continue;
                }
                const low = words[q + 2] >>> 0, high = words[q + 3] >>> 0;
                const key = high ? `${high}:${low}` : low || `at ${pixels}`;
                // Pixels without a name are read again every frame.
                const revision = high || low ? words[q + 4] >>> 0 : -this.frame;
                const shared = w <= SMALL_SIDE && h <= SMALL_SIDE && w <= this.side && h <= this.side;
                if (shared) place = this.small(key, w, h);
                if (shared && !place && !spill) return false;
                flags = words[q + 20] & (FLIP_X | FLIP_Y);
                if (!place) {
                    place = this.own(key, w, h);
                    texture = place.texture;
                    flags |= LARGE;
                }
                if (place.revision !== revision) {
                    this.upload(texture ?? this.atlas, place.x, place.y, w, h, memory, pixels);
                    place.revision = revision;
                }
                if ((words[q + 20] & 0x2600) === 0x200 && !(flags & (FLIP_X | FLIP_Y)) && tint === -1 && sw <= 4096 && x1 - x0 <= 4096)
                    flags |= OPAQUE;
            }
            if (words[q + 20] & 0x400) flags |= ADDITIVE;
            // The angle or the edge mask keeps the upper bits.
            flags |= bits & 0xffff0000;
            if (bits & 0x2000) flags |= ROTATED;
            let ex = dx, ey = dy, ew = dw, eh = dh, u = words[q + 8], v = words[q + 9];
            if (bits & 0x800) {
                flags |= SHAPE;
                if (bits & 0x1000) flags |= TRIANGLE;
                // A shape has no image: these carry the rest of its geometry.
                ex = words[q + 5], ey = words[q + 6], ew = eh = 0;
            }
            // Only a change of own texture starts another draw call.
            if (!batch || (texture && batch.texture && batch.texture !== texture)) {
                batch = {texture, first: n, count: 0};
                batches.push(batch);
            }
            batch.texture ??= texture;
            out.set([sx0, sy0, sx1, sy1, ex, ey, ew, eh, u, v, sw, sh,
                place?.x ?? 0, place?.y ?? 0, flags, tint], n * INSTANCE_WORDS);
            ++batch.count;
            ++n;
        }
        this.used = n;
        return true;
    }

    // Draw into `target`, a width x height RGBA8 texture.
    draw(quads, target) {
        const gl = this.gl, {count, width, height} = quads;
        ++this.frame;
        if (this.instances.length < count * INSTANCE_WORDS)
            this.instances = new Int32Array(count * INSTANCE_WORDS * 2);
        // Nothing may sample the target while its own texture units hold it.
        this.renderer.bind(0, null);
        if (!this.collect(quads, false)) {
            this.forget();
            // A frame that overflows an empty atlas gives the rest their own textures.
            if (!this.collect(quads, false)) {
                this.forget();
                this.collect(quads, true);
            }
        }
        this.trim();
        gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, target, 0);
        gl.viewport(0, 0, width, height);
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT);
        const at = this.renderer.program('quads', QUAD_VERTEX, QUAD_FRAGMENT, ['atlas', 'large']);
        gl.uniform2f(at.canvas, width, height);
        gl.bindVertexArray(this.vao);
        gl.bindBuffer(gl.ARRAY_BUFFER, this.buffer);
        gl.bufferData(gl.ARRAY_BUFFER, this.instances.subarray(0, this.used * INSTANCE_WORDS), gl.STREAM_DRAW);
        gl.enable(gl.BLEND);
        gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
        this.renderer.bind(0, this.atlas);
        const stride = INSTANCE_WORDS * 4;
        for (const batch of this.batches) {
            const base = batch.first * stride;
            [4, 4, 4, 3].forEach((size, i) => gl.vertexAttribIPointer(i, size, gl.INT, stride, base + i * 16));
            gl.vertexAttribIPointer(4, 4, gl.UNSIGNED_BYTE, stride, base + 60);
            this.renderer.bind(1, batch.texture);
            gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, batch.count);
        }
        gl.disable(gl.BLEND);
        this.renderer.bind(1, null);
    }

    dispose() {
        const gl = this.gl;
        [this.atlas, ...[...this.large.values()].map(e => e.texture)].forEach(t => gl.deleteTexture(t));
        gl.deleteBuffer(this.buffer);
        gl.deleteVertexArray(this.vao);
        gl.deleteFramebuffer(this.fbo);
    }
}

// Only shows a CPU-rasterized overlay, for a browser without WebGL2.
class Canvas2DRenderer {
    constructor(canvas) {
        this.context = canvas.getContext('2d', {alpha: false});
        if (!this.context) throw new Error('this browser cannot draw on the canvas');
        this.layer = document.createElement('canvas');
    }
    draw(frame, size, [x, y, w, h]) {
        if (frame.scene.vertexCount) throw new Error('WebGL2 is unavailable, so 3D cannot be drawn');
        const {context, layer} = this, o = frame.overlay;
        const [r, g, b] = frame.scene.clear;
        context.fillStyle = '#000';
        context.fillRect(0, 0, context.canvas.width, context.canvas.height);
        context.fillStyle = `rgb(${r * 255} ${g * 255} ${b * 255})`;
        const top = context.canvas.height - y - h; // viewport rows count from the bottom
        context.fillRect(x, top, w, h);
        if (!o) return;
        if (layer.width !== o.width || layer.height !== o.height) Object.assign(layer, {width: o.width, height: o.height});
        const pixels = new Uint8ClampedArray(o.pixels.buffer, o.pixels.byteOffset, o.pixels.length);
        layer.getContext('2d').putImageData(new ImageData(pixels, o.width, o.height), 0, 0);
        context.imageSmoothingEnabled = false;
        context.drawImage(layer, x, top, w, h);
    }
    dispose() {}
}

class Renderer {
    constructor(canvas, gpuQuads = true) {
        const gl = canvas.getContext('webgl2', {
            alpha: false, antialias: false, depth: false, stencil: false,
            powerPreference: 'high-performance',
        });
        if (!gl) throw new Error('WebGL2 is unavailable in this browser');
        this.gl = gl;
        this.programs = new Map();
        this.targets = new Map();
        this.empty = gl.createVertexArray();
        this.vertices = gl.createBuffer();
        this.mesh = gl.createVertexArray();
        gl.bindVertexArray(this.mesh);
        gl.bindBuffer(gl.ARRAY_BUFFER, this.vertices);
        for (let i = 0; i < 7; ++i) {
            gl.enableVertexAttribArray(i);
            gl.vertexAttribPointer(i, 4, gl.FLOAT, false, VERTEX_BYTES, i * 16);
        }
        this.maxSamples = gl.getInternalformatParameter(gl.RENDERBUFFER, gl.SRGB8_ALPHA8, gl.SAMPLES)[0] ?? 0;
        if (gpuQuads) {
            try {
                this.quads = new Quads(this);
            } catch (error) {
                console.warn('Relay: drawing 2D on the CPU', error);
            }
        }
    }

    program(name, vertex, fragment, samplers) {
        const found = this.programs.get(name);
        if (found) {
            this.gl.useProgram(found.id);
            return found.at;
        }
        const gl = this.gl;
        const id = gl.createProgram();
        const shaders = [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]].map(([type, source]) => {
            const shader = gl.createShader(type);
            gl.shaderSource(shader, source);
            gl.compileShader(shader);
            gl.attachShader(id, shader);
            return shader;
        });
        gl.linkProgram(id);
        if (!gl.getProgramParameter(id, gl.LINK_STATUS) && !gl.isContextLost())
            throw new Error(`${name} shader: ${shaders.map(s => gl.getShaderInfoLog(s)).join('\n')}${gl.getProgramInfoLog(id)}`);
        shaders.forEach(s => gl.deleteShader(s));
        const at = {};
        for (let i = gl.getProgramParameter(id, gl.ACTIVE_UNIFORMS) - 1; i >= 0; --i) {
            const uniform = gl.getActiveUniform(id, i).name;
            at[uniform.replace('[0]', '')] = gl.getUniformLocation(id, uniform);
        }
        gl.useProgram(id);
        samplers.forEach((sampler, unit) => gl.uniform1i(at[sampler], unit));
        this.programs.set(name, {id, at});
        return at;
    }

    texture(filter, wrap) {
        const gl = this.gl;
        const id = gl.createTexture();
        gl.bindTexture(gl.TEXTURE_2D, id);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter === gl.NEAREST ? filter : gl.LINEAR);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, wrap);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, wrap);
        return id;
    }

    // A named framebuffer, recreated when its size or kind changes.
    target(name, width, height, {samples = 0, depth = false, shadow = false}) {
        const key = `${width}x${height}/${samples}/${depth}`;
        const old = this.targets.get(name);
        if (old?.key === key) return old;
        this.drop(name);
        const gl = this.gl;
        const made = {key, width, height, buffers: [], fbo: gl.createFramebuffer()};
        gl.bindFramebuffer(gl.FRAMEBUFFER, made.fbo);
        const attach = (format, point) => {
            const buffer = gl.createRenderbuffer();
            gl.bindRenderbuffer(gl.RENDERBUFFER, buffer);
            gl.renderbufferStorageMultisample(gl.RENDERBUFFER, samples, format, width, height);
            gl.framebufferRenderbuffer(gl.FRAMEBUFFER, point, gl.RENDERBUFFER, buffer);
            made.buffers.push(buffer);
        };
        if (shadow) {
            made.texture = this.texture(gl.NEAREST, gl.CLAMP_TO_EDGE);
            gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT32F, width, height);
            gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
            gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL);
            gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, made.texture, 0);
            gl.drawBuffers([gl.NONE]);
        } else if (samples) {
            attach(gl.SRGB8_ALPHA8, gl.COLOR_ATTACHMENT0);
        } else {
            made.texture = this.texture(gl.LINEAR, gl.CLAMP_TO_EDGE);
            gl.texStorage2D(gl.TEXTURE_2D, 1, gl.SRGB8_ALPHA8, width, height);
            gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, made.texture, 0);
        }
        if (depth) attach(gl.DEPTH_COMPONENT32F, gl.DEPTH_ATTACHMENT);
        const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
        if (status !== gl.FRAMEBUFFER_COMPLETE && !gl.isContextLost())
            throw new Error(`could not create the ${name} target (${status})`);
        this.targets.set(name, made);
        return made;
    }

    drop(name) {
        const gl = this.gl, old = this.targets.get(name);
        if (!old) return;
        gl.deleteFramebuffer(old.fbo);
        old.buffers.forEach(b => gl.deleteRenderbuffer(b));
        if (old.texture) gl.deleteTexture(old.texture);
        this.targets.delete(name);
    }

    bind(unit, texture) {
        this.gl.activeTexture(this.gl.TEXTURE0 + unit);
        this.gl.bindTexture(this.gl.TEXTURE_2D, texture);
    }

    material(frame) {
        const gl = this.gl, s = frame.surface, e = frame.environment;
        const upload = (old, format, type, w, h, data, filter, wrap) => {
            if (old) gl.deleteTexture(old);
            gl.activeTexture(gl.TEXTURE0);
            const id = this.texture(filter, wrap);
            gl.texImage2D(gl.TEXTURE_2D, 0, format, w, h, 0, gl.RGBA, type, data);
            if (filter === gl.LINEAR_MIPMAP_LINEAR) gl.generateMipmap(gl.TEXTURE_2D);
            return id;
        };
        const surfaceKey = s ? `${s.key}/${s.width}x${s.height}/${!!s.aux}` : '';
        if (this.surfaceKey !== surfaceKey) {
            const bytes = (old, format, data, blank, filter) => data
                ? upload(old, format, gl.UNSIGNED_BYTE, s.width, s.height, data, filter, gl.REPEAT)
                : upload(old, format, gl.UNSIGNED_BYTE, 1, 1, new Uint8Array(blank), gl.LINEAR, gl.REPEAT);
            const white = [255, 255, 255, 255];
            this.colors = bytes(this.colors, gl.SRGB8_ALPHA8, s?.color, white, gl.LINEAR_MIPMAP_LINEAR);
            this.normals = bytes(this.normals, gl.RGBA8, s?.normal, [128, 128, 255, 255], gl.LINEAR);
            this.aux = bytes(this.aux, gl.SRGB8_ALPHA8, s?.aux, white, gl.LINEAR_MIPMAP_LINEAR);
            this.surfaceKey = surfaceKey;
        }
        const environmentKey = e ? `${e.key}/${e.width}x${e.height}` : '';
        if (this.environmentKey !== environmentKey) {
            this.atlas = upload(this.atlas, gl.RGBA16F, gl.HALF_FLOAT, e?.width ?? 1, e ? e.height * 2 : 1,
                e?.pixels ?? new Uint16Array(4), gl.LINEAR, gl.CLAMP_TO_EDGE);
            this.environmentKey = environmentKey;
        }
    }

    world(frame, output, options) {
        const gl = this.gl, scene = frame.scene;
        this.material(frame);
        gl.bindVertexArray(this.mesh);
        gl.bindBuffer(gl.ARRAY_BUFFER, this.vertices);
        gl.bufferData(gl.ARRAY_BUFFER, scene.vertices, gl.STREAM_DRAW);
        gl.enable(gl.DEPTH_TEST);
        gl.depthFunc(gl.LEQUAL);
        gl.depthMask(true);
        gl.disable(gl.BLEND);
        const shadow = this.target('shadow', scene.shadowSize || 1, scene.shadowSize || 1, {shadow: true});
        if (scene.shadowSize) {
            gl.bindFramebuffer(gl.FRAMEBUFFER, shadow.fbo);
            gl.viewport(0, 0, shadow.width, shadow.height);
            gl.clear(gl.DEPTH_BUFFER_BIT);
            const at = this.program('shadow', SHADOW_VERTEX, SHADOW_FRAGMENT, ['aux']);
            gl.uniformMatrix4fv(at.lightViewProjection, false, scene.lightViewProjection);
            this.bind(0, this.aux);
            gl.drawArrays(gl.TRIANGLES, 0, scene.vertexCount);
        }
        const aa = options.debugView ? 0 : scene.antiAliasing;
        const samples = aa >= 2 ? Math.min(aa, this.maxSamples) : 0;
        const fxaa = aa === 1 || (aa >= 2 && samples < 2);
        const {width, height} = output;
        const resolved = fxaa ? this.target('fxaa', width, height, {depth: true}) : output;
        const drawn = samples >= 2 ? this.target('msaa', width, height, {samples, depth: true}) : resolved;
        if (!fxaa) this.drop('fxaa');
        if (samples < 2) this.drop('msaa');
        gl.bindFramebuffer(gl.FRAMEBUFFER, drawn.fbo);
        gl.viewport(0, 0, width, height);
        gl.clearColor(...scene.clear.map(linear), 1);
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        const at = this.program('world', WORLD_VERTEX, WORLD_FRAGMENT,
            ['shadowMap', 'colors', 'normals', 'aux', 'atlas']);
        gl.uniformMatrix4fv(at.viewProjection, false, scene.viewProjection);
        gl.uniformMatrix4fv(at.lightViewProjection, false, scene.lightViewProjection);
        gl.uniform4fv(at.eyeAmbient, scene.eyeAmbient);
        gl.uniform4fv(at.directionIntensity, scene.directionIntensity);
        gl.uniform4f(at.colorShadow, ...scene.lightColor, scene.shadowSize);
        gl.uniform4fv(at.points, scene.points);
        const e = frame.environment;
        gl.uniform4f(at.environment, e?.width ?? 0, e?.height ?? 0, e?.intensity ?? 0, e?.yaw ?? 0);
        gl.uniform4f(at.options, 2 ** options.exposure, options.debugView, 0, samples >= 2 ? 1 : 0);
        [shadow.texture, this.colors, this.normals, this.aux, this.atlas].forEach((t, i) => this.bind(i, t));
        if (samples >= 2) gl.enable(gl.SAMPLE_ALPHA_TO_COVERAGE);
        gl.drawArrays(gl.TRIANGLES, 0, scene.vertexCount);
        gl.disable(gl.SAMPLE_ALPHA_TO_COVERAGE);
        gl.disable(gl.DEPTH_TEST);
        if (drawn !== resolved) {
            gl.bindFramebuffer(gl.READ_FRAMEBUFFER, drawn.fbo);
            gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, resolved.fbo);
            gl.blitFramebuffer(0, 0, width, height, 0, 0, width, height, gl.COLOR_BUFFER_BIT, gl.NEAREST);
        }
        if (fxaa) this.fullscreen('fxaa', FXAA, resolved.texture, output.fbo, [0, 0, width, height], 1);
    }

    fullscreen(name, fragment, texture, fbo, viewport, flip) {
        const gl = this.gl;
        gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
        gl.viewport(...viewport);
        gl.uniform1f(this.program(name, FULLSCREEN, fragment, ['source']).flip, flip);
        this.bind(0, texture);
        gl.bindVertexArray(this.empty);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
    }

    // Draw at `size` and fit the result into `viewport` on the canvas.
    draw(frame, size, viewport, options) {
        const gl = this.gl;
        if (gl.isContextLost()) return;
        const [width, height] = size;
        const hasWorld = frame.scene.vertexCount > 0;
        const output = this.target('output', width, height, {depth: true});
        if (hasWorld) {
            this.world(frame, output, options);
        } else {
            ['msaa', 'fxaa', 'shadow'].forEach(name => this.drop(name));
            gl.bindFramebuffer(gl.FRAMEBUFFER, output.fbo);
            gl.clearColor(...frame.scene.clear.map(linear), 1);
            gl.clear(gl.COLOR_BUFFER_BIT);
        }
        const o = frame.quads ?? frame.overlay;
        if (o) {
            const key = `${o.width}x${o.height}`;
            gl.activeTexture(gl.TEXTURE0);
            if (this.overlayKey !== key) {
                if (this.overlay) gl.deleteTexture(this.overlay);
                this.overlay = this.texture(gl.NEAREST, gl.CLAMP_TO_EDGE);
                gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, o.width, o.height);
                this.overlayKey = key;
            }
            if (frame.quads) {
                this.quads?.draw(o, this.overlay);
            } else {
                gl.bindTexture(gl.TEXTURE_2D, this.overlay);
                gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, o.width, o.height, gl.RGBA, gl.UNSIGNED_BYTE, o.pixels);
            }
            gl.enable(gl.BLEND);
            gl.blendFuncSeparate(frame.quads ? gl.ONE : gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA,
                                 gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
            const [name, fragment] = frame.quads ? ['quads overlay', QUAD_OVERLAY] : ['overlay', OVERLAY];
            this.fullscreen(name, fragment, this.overlay, output.fbo, [0, 0, width, height], -1);
            gl.disable(gl.BLEND);
        }
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        gl.clearColor(0, 0, 0, 1);
        gl.clear(gl.COLOR_BUFFER_BIT);
        this.fullscreen('present', PRESENT, output.texture, null, viewport, 1);
    }

    dispose() {
        const gl = this.gl;
        this.quads?.dispose();
        [...this.targets.keys()].forEach(name => this.drop(name));
        [this.colors, this.normals, this.aux, this.atlas, this.overlay].forEach(t => t && gl.deleteTexture(t));
        this.programs.forEach(p => gl.deleteProgram(p.id));
        gl.deleteBuffer(this.vertices);
        gl.deleteVertexArray(this.mesh);
        gl.deleteVertexArray(this.empty);
    }
}
