// Matches the effect functions in platform/macos/shaders.inc.
struct View {
    view_projection: mat4x4f,
    screen: vec4f, // width, height, projected height of one unit at w = 1
    depth: vec4f, // numerator, offset, scale, perspective
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var scene_depth: texture_depth_2d;

struct Effect {
    @location(0) start_radius: vec4f,
    @location(1) end_intensity: vec4f,
    @location(2) color_opacity: vec4f,
    @location(3) shape: vec4f, // softness, minimum and maximum screen radius, reserved
}

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) ends: vec4f, // start and end in pixels
    @location(1) @interpolate(flat) radii: vec2f,
    @location(2) @interpolate(flat) color: vec3f,
    @location(3) @interpolate(flat) look: vec3f, // intensity, opacity, softness
}

fn effect_distance(depth: f32) -> f32 {
    if view.depth.w > 0.0 { return view.depth.x / min(depth - view.depth.y, -1e-7); }
    return depth * view.depth.z;
}

fn effect_radius(world: f32, w: f32, shape: vec4f) -> f32 {
    var size = max(world * view.screen.z / w * 0.5, shape.y);
    if shape.z > 0.0 { size = min(size, shape.z); }
    return max(size * view.screen.y, 0.5);
}

@vertex
fn effect_vertex(@builtin(vertex_index) corner: u32, in: Effect) -> Surface {
    let start = in.start_radius.xyz;
    let end = in.end_intensity.xyz;
    let disc = all(start == end);
    var a = view.view_projection * vec4f(start, 1.0);
    var b = view.view_projection * vec4f(end, 1.0);
    var out: Surface;
    out.clip = vec4f(2.0, 2.0, 2.0, 1.0);
    out.radii = vec2f(1.0);
    // A line crossing the near plane keeps its visible part.
    if !(max(a.z, b.z) > 0.0) || !(in.start_radius.w > 0.0) || !(in.end_intensity.w > 0.0) {
        return out;
    }
    if a.z <= 0.0 {
        a = mix(a, b, (1e-4 - a.z) / (b.z - a.z));
    } else if b.z <= 0.0 {
        b = mix(b, a, (1e-4 - b.z) / (a.z - b.z));
    }
    let half_size = view.screen.xy * 0.5;
    let pa = (a.xy / a.w * vec2f(1.0, -1.0) + 1.0) * half_size;
    let pb = (b.xy / b.w * vec2f(1.0, -1.0) + 1.0) * half_size;
    let radii = vec2f(effect_radius(in.start_radius.w, a.w, in.shape),
                      effect_radius(in.start_radius.w, b.w, in.shape));
    let along = pb - pa;
    let span = length(along);
    if !disc && span < 1e-3 { return out; }
    var direction = vec2f(1.0, 0.0);
    if !disc { direction = along / span; }
    let side = vec2f(-direction.y, direction.x);
    let wide = max(radii.x, radii.y);
    let last = (corner & 1u) != 0u;
    var p = select(pa, pb, last);
    if disc { p += direction * select(-wide, wide, last); }
    p += side * select(-wide, wide, (corner & 2u) != 0u);
    let depth = select(a.z / a.w, b.z / b.w, last);
    out.clip = vec4f((p / half_size - 1.0) * vec2f(1.0, -1.0), depth, 1.0);
    out.ends = vec4f(pa, pb);
    out.radii = radii;
    let c = saturate(in.color_opacity.rgb);
    out.color = select(c / 12.92, pow((c + 0.055) / 1.055, vec3f(2.4)), c > vec3f(0.04045));
    out.look = vec3f(in.end_intensity.w, saturate(in.color_opacity.w), max(in.shape.x, 1e-4));
    return out;
}

@fragment
fn effect_fragment(in: Surface) -> @location(0) vec4f {
    let along = in.ends.zw - in.ends.xy;
    let p = in.clip.xy - in.ends.xy;
    let t = saturate(dot(p, along) / max(dot(along, along), 1e-6));
    let edge = 1.0 - length(p - along * t) / mix(in.radii.x, in.radii.y, t);
    if !(edge > 0.0) { return vec4f(0.0); }
    let surface = effect_distance(textureLoad(scene_depth, vec2i(in.clip.xy), 0));
    let center = effect_distance(in.clip.z);
    let visible = saturate((surface - center) / in.look.z + 1.0);
    let light = saturate(in.look.x * edge * edge * visible);
    return vec4f(in.color * light, light * in.look.y);
}
