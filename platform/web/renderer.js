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

class Renderer {
    constructor(canvas) {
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
        const o = frame.overlay;
        if (o) {
            const key = `${o.width}x${o.height}`;
            gl.activeTexture(gl.TEXTURE0);
            if (this.overlayKey !== key) {
                if (this.overlay) gl.deleteTexture(this.overlay);
                this.overlay = this.texture(gl.NEAREST, gl.CLAMP_TO_EDGE);
                gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, o.width, o.height);
                this.overlayKey = key;
            }
            gl.bindTexture(gl.TEXTURE_2D, this.overlay);
            gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, o.width, o.height, gl.RGBA, gl.UNSIGNED_BYTE, o.pixels);
            gl.enable(gl.BLEND);
            gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
            this.fullscreen('overlay', OVERLAY, this.overlay, output.fbo, [0, 0, width, height], -1);
            gl.disable(gl.BLEND);
        }
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        gl.clearColor(0, 0, 0, 1);
        gl.clear(gl.COLOR_BUFFER_BIT);
        this.fullscreen('present', PRESENT, output.texture, null, viewport, 1);
    }

    dispose() {
        const gl = this.gl;
        [...this.targets.keys()].forEach(name => this.drop(name));
        [this.colors, this.normals, this.aux, this.atlas, this.overlay].forEach(t => t && gl.deleteTexture(t));
        this.programs.forEach(p => gl.deleteProgram(p.id));
        gl.deleteBuffer(this.vertices);
        gl.deleteVertexArray(this.mesh);
        gl.deleteVertexArray(this.empty);
    }
}
