struct Scene {
    view_projection: mat4x4f,
    light_view_projection: mat4x4f,
    eye_ambient: vec4f,
    direction_intensity: vec4f,
    light_color_shadow: vec4f,
    points: array<vec4f, 4>,
    environment: vec4f,
    material: vec4f,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(1) @binding(0) var repeat_sampler: sampler;
@group(1) @binding(1) var colors: texture_2d<f32>;
@group(1) @binding(2) var normals: texture_2d<f32>;
@group(1) @binding(3) var aux: texture_2d<f32>;
@group(1) @binding(4) var environment_atlas: texture_2d<f32>;
@group(1) @binding(5) var clamp_sampler: sampler;
@group(2) @binding(0) var shadow_depth: texture_depth_2d;

struct Vertex {
    @location(0) position_roughness: vec4f,
    @location(1) normal_metallic: vec4f,
    @location(2) albedo_emissive: vec4f,
    @location(3) tangent: vec4f,
    @location(4) uv_flags: vec4f,
    @location(5) uv_rect: vec4f,
    @location(6) emission_cutoff: vec4f,
}

struct WorldVaryings {
    @builtin(position) clip: vec4f,
    @location(0) position_roughness: vec4f,
    @location(1) normal_metallic: vec4f,
    @location(2) albedo_emissive: vec4f,
    @location(3) tangent: vec4f,
    @location(4) uv_flags: vec4f,
    @location(5) uv_rect: vec4f,
    @location(6) emission_cutoff: vec4f,
    @location(7) light_clip: vec4f,
}

struct ShadowVaryings {
    @builtin(position) clip: vec4f,
    @location(0) uv_mapped: vec3f,
    @location(1) uv_rect: vec4f,
    @location(2) cutoff: f32,
}

@vertex
fn world_vertex(in: Vertex) -> WorldVaryings {
    let position = vec4f(in.position_roughness.xyz, 1.0);
    return WorldVaryings(scene.view_projection * position, in.position_roughness,
                         in.normal_metallic, in.albedo_emissive, in.tangent, in.uv_flags,
                         in.uv_rect, in.emission_cutoff, scene.light_view_projection * position);
}

@vertex
fn shadow_vertex(in: Vertex) -> ShadowVaryings {
    return ShadowVaryings(scene.light_view_projection * vec4f(in.position_roughness.xyz, 1.0),
                          in.uv_flags.xyz, in.uv_rect, in.emission_cutoff.w);
}

fn material_uv(uv: vec2f, mapped: f32, rect: vec4f) -> vec2f {
    if mapped <= 1.5 { return uv; }
    let repeat_tile = mapped < 2.5 || (mapped > 3.5 && mapped < 4.5);
    let tile = select(clamp(uv, vec2f(0.0), vec2f(1.0)), fract(uv), repeat_tile);
    return rect.xy + tile * rect.zw;
}

@fragment
fn shadow_fragment(in: ShadowVaryings) {
    if in.cutoff > 0.0 && in.uv_mapped.z > 0.5 {
        let uv = material_uv(in.uv_mapped.xy, in.uv_mapped.z, in.uv_rect);
        if textureSampleLevel(aux, repeat_sampler, uv, 0.0).a < in.cutoff { discard; }
    }
}

const PI = 3.14159265;

fn visibility(light_clip: vec4f, normal_light: f32) -> f32 {
    let size = i32(scene.light_color_shadow.w);
    if size == 0 || light_clip.w <= 0.0 { return 1.0; }
    let ndc = light_clip.xyz / light_clip.w;
    let uv = ndc.xy * vec2f(0.5, -0.5) + 0.5;
    if any(uv < vec2f(0.0)) || any(uv > vec2f(1.0)) || ndc.z < 0.0 || ndc.z > 1.0 {
        return 1.0;
    }
    let depth = ndc.z - mix(0.0015, 0.0003, normal_light);
    let center = vec2i(uv * f32(size));
    var sum = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let pixel = clamp(center + vec2i(x, y), vec2i(0), vec2i(size - 1));
            sum += select(0.0, 1.0, depth <= textureLoad(shadow_depth, pixel, 0));
        }
    }
    return sum / 9.0;
}

fn unit_vector(value: vec3f) -> vec3f {
    return value * inverseSqrt(max(dot(value, value), 1e-10));
}

fn smith(cosine: f32, alpha_squared: f32) -> f32 {
    return 2.0 * cosine / max(cosine + sqrt(alpha_squared +
                            (1.0 - alpha_squared) * cosine * cosine), 1e-5);
}

fn tone_map(hdr: vec3f) -> vec3f {
    let color = max(hdr, vec3f(0.0));
    return saturate(color * (2.51 * color + 0.03) /
                   (color * (2.43 * color + 0.59) + 0.14));
}

fn brdf(n: vec3f, l: vec3f, view: vec3f, albedo: vec3f, f0: vec3f,
        metal: f32, alpha2: f32, nv: f32) -> vec3f {
    let nl = saturate(dot(n, l));
    let h = unit_vector(l + view);
    let nh = saturate(dot(n, h));
    let d = nh * nh * (alpha2 - 1.0) + 1.0;
    let distribution = alpha2 / max(PI * d * d, 1e-7);
    let geometry = smith(nl, alpha2) * smith(nv, alpha2);
    let f = 1.0 - saturate(dot(view, h));
    let fresnel = f0 + (1.0 - f0) * (f * f * f * f * f);
    let specular = distribution * geometry * fresnel / max(4.0 * nl * nv, 1e-5);
    let diffuse = (1.0 - fresnel) * (1.0 - metal) * albedo / PI;
    return (diffuse + specular) * nl;
}

fn environment_level(uv: vec2f, level: f32) -> vec3f {
    let size = scene.environment.xy * exp2(-level);
    let atlas = scene.environment.xy * vec2f(1.0, 2.0);
    let offset = vec2f(0.0, atlas.y - 2.0 * size.y);
    let coordinate = (offset + 0.5 + uv * (size - 1.0)) / atlas;
    return textureSampleLevel(environment_atlas, clamp_sampler, coordinate, 0.0).rgb;
}

fn environment_uv(direction: vec3f) -> vec2f {
    var azimuth = 0.0;
    if dot(direction.xz, direction.xz) > 1e-10 { azimuth = atan2(direction.z, direction.x); }
    return vec2f(fract(0.5 + (azimuth + scene.environment.w) / (2.0 * PI)),
                 acos(clamp(direction.y, -1.0, 1.0)) / PI);
}

fn environment_light(direction: vec3f, level: f32) -> vec3f {
    let uv = environment_uv(direction);
    let lower = floor(level);
    return mix(environment_level(uv, lower), environment_level(uv, min(lower + 1.0, 5.0)),
               fract(level)) * scene.environment.z;
}

// Only materials with an aux map can be cut out. Everything else uses the entry
// point without discard, so the GPU can reject hidden pixels before shading.
@fragment
fn world_fragment(in: WorldVaryings) -> @location(0) vec4f {
    if in.emission_cutoff.w > 0.0 && in.uv_flags.z > 0.5 {
        let uv = material_uv(in.uv_flags.xy, in.uv_flags.z, in.uv_rect);
        if textureSampleLevel(aux, repeat_sampler, uv, 0.0).a < in.emission_cutoff.w { discard; }
    }
    return shade(in);
}

@fragment
fn opaque_fragment(in: WorldVaryings) -> @location(0) vec4f {
    return shade(in);
}

fn shade(in: WorldVaryings) -> vec4f {
    let position = in.position_roughness.xyz;
    var n = unit_vector(in.normal_metallic.xyz);
    let view = unit_vector(scene.eye_ambient.xyz - position);
    let l = unit_vector(scene.direction_intensity.xyz);
    var albedo = max(in.albedo_emissive.rgb, vec3f(0.0));
    var roughness = in.position_roughness.w;
    var metal = in.normal_metallic.w;
    var material_aux = vec4f(1.0);
    var ao = 1.0 - saturate(in.uv_flags.w);
    let mapped = in.uv_flags.z;
    if mapped > 0.5 {
        let uv = material_uv(in.uv_flags.xy, mapped, in.uv_rect);
        if scene.material.z > 0.5 { material_aux = textureSampleLevel(aux, repeat_sampler, uv, 0.0); }
        let base = textureSampleLevel(colors, repeat_sampler, uv, 0.0);
        let bump = textureSampleLevel(normals, repeat_sampler, uv, 0.0);
        albedo *= base.rgb;
        roughness *= base.a;
        if mapped > 3.5 { ao *= bump.b; }
        metal *= bump.a;
        if abs(in.tangent.w) > 0.5 {
            let t = unit_vector(in.tangent.xyz - n * dot(n, in.tangent.xyz));
            let b = cross(n, t) * sign(in.tangent.w);
            var direction = bump.rgb * 2.0 - 1.0;
            if mapped > 3.5 { direction.z = sqrt(saturate(1.0 - dot(direction.xy, direction.xy))); }
            n = unit_vector(t * direction.x + b * direction.y + n * direction.z);
        }
    }
    roughness = clamp(roughness, 0.045, 1.0);
    metal = saturate(metal);
    let emission = albedo * in.albedo_emissive.w + in.emission_cutoff.rgb * material_aux.rgb;
    let nl = saturate(dot(n, l));
    let debug_view = u32(scene.material.y);
    // Sunlight is zero on surfaces facing away, so their shadow is never seen.
    var shadow = 1.0;
    if nl > 0.0 || debug_view != 0u { shadow = visibility(in.light_clip, nl); }
    switch debug_view {
        case 1u: { return vec4f(albedo, 1.0); }
        case 2u: { return vec4f(n * 0.5 + 0.5, 1.0); }
        case 3u: { return vec4f(vec3f(roughness), 1.0); }
        case 4u: { return vec4f(vec3f(metal), 1.0); }
        case 5u: { return vec4f(fract(in.uv_flags.xy), 0.0, 1.0); }
        case 6u: { return vec4f(vec3f(in.clip.z), 1.0); }
        case 7u: { return vec4f(vec3f(shadow), 1.0); }
        case 9u: { return vec4f(tone_map(emission), 1.0); }
        case 10u: { return vec4f(vec3f(ao), 1.0); }
        default: {}
    }

    let nv = saturate(dot(n, view));
    let f0 = mix(vec3f(0.04), albedo, metal);
    let reflected = reflect(-view, n);
    var env = mix(vec3f(0.29, 0.23, 0.30), vec3f(0.64, 0.92, 1.42),
                  saturate(reflected.y * 0.5 + 0.5));
    if scene.environment.x > 0.0 { env = environment_light(reflected, roughness * 5.0); }
    let reflection = f0 * env * (1.0 - 0.6 * roughness);
    if debug_view == 8u { return vec4f(tone_map(reflection), 1.0); }

    let roughness2 = roughness * roughness;
    let alpha2 = roughness2 * roughness2;
    let sun = scene.light_color_shadow.rgb * scene.direction_intensity.w;
    var direct = brdf(n, l, view, albedo, f0, metal, alpha2, nv) * sun * shadow;
    for (var i = 0u; i < 2u; i++) {
        let point = scene.points[2u * i];
        let radiance = scene.points[2u * i + 1u];
        if point.w > 0.0 && radiance.w > 0.0 {
            let delta = point.xyz - position;
            let distance2 = dot(delta, delta);
            let range_factor = distance2 / (point.w * point.w);
            let falloff = saturate(1.0 - range_factor * range_factor);
            if falloff > 0.0 {
                direct += brdf(n, unit_vector(delta), view, albedo, f0, metal, alpha2, nv) *
                          radiance.rgb * (radiance.w * falloff * falloff / (distance2 + 0.05));
            }
        }
    }
    var sky = mix(vec3f(0.23, 0.18, 0.20), vec3f(0.75, 0.92, 1.22), saturate(n.y * 0.5 + 0.5));
    if scene.environment.x > 0.0 { sky = environment_level(environment_uv(n), 5.0) * scene.environment.z; }
    let ambient = albedo * sky * (1.0 - metal) + reflection;
    let hdr = direct + ambient * (scene.eye_ambient.w * ao) + emission;
    return vec4f(tone_map(hdr * scene.material.x), 1.0);
}
