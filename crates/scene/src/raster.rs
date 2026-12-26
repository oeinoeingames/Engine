use alloc::vec::Vec;

use crate::{
    mesh::clip_distances,
    surface::{fract, linear, mapped_uv},
    EngineScene, EngineVertex, Environment, Mat4, PointLight, SurfaceMaps, Vec2, Vec3,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RasterError {
    InvalidDimensions,
    InvalidVertexCount,
    InvalidShadowSize,
    Allocation,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugView {
    #[default]
    Lit = 0,
    Albedo = 1,
    Normal = 2,
    Roughness = 3,
    Metallic = 4,
    Uv = 5,
    Depth = 6,
    Shadow = 7,
    Reflection = 8,
    Emission = 9,
    Occlusion = 10,
    Wireframe = 11,
    Overdraw = 12,
    TriangleId = 13,
}

#[derive(Clone, Copy, Default)]
pub struct DebugSettings<'a> {
    pub maps: Option<&'a SurfaceMaps>,
    pub environment: Option<&'a Environment>,
    pub view: DebugView,
    pub exposure_ev: f32,
}

/// The frontmost surface at a pixel, after interpolation and texture sampling.
/// Vectors are world-space, UVs are unwrapped, and RGB values are linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceSample {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub albedo: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub ambient_visibility: f32,
    pub light_visibility: f32,
    pub reflection: [f32; 3],
    pub emission: [f32; 3],
}

/// One lit pixel before and after tone mapping. Background has no surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelProbe {
    pub rgba: [u8; 4],
    pub linear: [f32; 3],
    pub depth: f32,
    pub overdraw: u32,
    pub triangle: u32,
    pub surface: Option<SurfaceSample>,
}

enum Capture<'a> {
    None,
    Frame,
    Layers,
    Probe(usize, &'a mut Option<SurfaceSample>),
}

/// Deterministic software reference with homogeneous clipping, a depth buffer,
/// a directional shadow pass and perspective-correct material interpolation.
#[derive(Default)]
pub struct ReferenceRenderer {
    rgba: Vec<u8>,
    depth: Vec<f32>,
    shadow: Vec<f32>,
    triangle_ids: Vec<u32>,
    overdraw: Vec<u32>,
    linear_radiance: Vec<[f32; 3]>,
    layers: Option<[Vec<u8>; DebugView::TriangleId as usize]>,
}

#[derive(Clone, Copy, Default)]
struct RasterVertex {
    clip: [f32; 4],
    data: [f32; 28],
}

// Varyings for the alpha test, which only needs the UV and cutoff fields.
const UV_VARYING: usize = 16;
const RECT_VARYING: usize = 20;
const CUTOFF_VARYING: usize = 27;

impl RasterVertex {
    fn transformed(vertex: &EngineVertex, matrix: Mat4) -> Self {
        let p = vertex.position;
        let n = vertex.normal;
        let a = vertex.albedo;
        Self {
            clip: matrix.transform_homogeneous([p[0], p[1], p[2], 1.0]),
            data: [
                p[0],
                p[1],
                p[2],
                n[0],
                n[1],
                n[2],
                a[0],
                a[1],
                a[2],
                vertex.roughness,
                vertex.metallic,
                vertex.emissive,
                vertex.tangent[0],
                vertex.tangent[1],
                vertex.tangent[2],
                vertex.handedness,
                vertex.uv[0],
                vertex.uv[1],
                vertex.mapped,
                vertex.occlusion,
                vertex.uv_rect[0],
                vertex.uv_rect[1],
                vertex.uv_rect[2],
                vertex.uv_rect[3],
                vertex.emission[0],
                vertex.emission[1],
                vertex.emission[2],
                vertex.alpha_cutoff,
            ],
        }
    }

    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            clip: core::array::from_fn(|i| self.clip[i] + (other.clip[i] - self.clip[i]) * t),
            data: core::array::from_fn(|i| self.data[i] + (other.data[i] - self.data[i]) * t),
        }
    }
}

impl ReferenceRenderer {
    /// Writes top-left RGBA8 sRGB. The vertex slice must match the frame count.
    /// The raw ABI pointer is ignored.
    pub fn render(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        width: u32,
        height: u32,
    ) -> Result<&[u8], RasterError> {
        self.render_with_maps(frame, vertices, width, height, None)
    }

    pub fn render_with_maps(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        width: u32,
        height: u32,
        maps: Option<&SurfaceMaps>,
    ) -> Result<&[u8], RasterError> {
        self.render_view(
            frame,
            vertices,
            width,
            height,
            DebugSettings {
                maps,
                ..DebugSettings::default()
            },
        )
    }

    /// Renders an SDR view while retaining only the buffers needed for that view.
    pub fn render_view(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        width: u32,
        height: u32,
        settings: DebugSettings<'_>,
    ) -> Result<&[u8], RasterError> {
        let capture = if settings.view == DebugView::Overdraw {
            Capture::Frame
        } else {
            Capture::None
        };
        self.render_inner(
            frame,
            vertices,
            [width as usize, height as usize],
            settings,
            capture,
        )
    }

    /// Renders the requested view and records per-pixel diagnostics for the 3D pass.
    pub fn render_debug(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        width: u32,
        height: u32,
        settings: DebugSettings<'_>,
    ) -> Result<&[u8], RasterError> {
        self.render_inner(
            frame,
            vertices,
            [width as usize, height as usize],
            settings,
            Capture::Frame,
        )
    }
    /// Capture all diagnostic views in one depth and lighting pass. This keeps
    /// shading, cutouts and interpolated attributes identical across inspection.
    pub fn inspect(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        width: u32,
        height: u32,
        mut settings: DebugSettings<'_>,
    ) -> Result<(), RasterError> {
        if u64::from(width) * u64::from(height) > 2_097_152 {
            return Err(RasterError::InvalidDimensions);
        }
        settings.view = DebugView::Lit;
        self.render_inner(
            frame,
            vertices,
            [width as usize, height as usize],
            settings,
            Capture::Layers,
        )?;
        Ok(())
    }
    /// Render a lit frame and inspect one pixel without quantizing material
    /// data or building a full-frame buffer for every material property.
    /// The [x, y] coordinate is relative to the top left of the viewport.
    pub fn probe(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        [width, height]: [u32; 2],
        [x, y]: [u32; 2],
        mut settings: DebugSettings<'_>,
    ) -> Result<PixelProbe, RasterError> {
        if x >= width || y >= height {
            return Err(RasterError::InvalidDimensions);
        }
        let index = usize::try_from(u64::from(y) * u64::from(width) + u64::from(x))
            .map_err(|_| RasterError::InvalidDimensions)?;
        let mut surface = None;
        settings.view = DebugView::Lit;
        self.render_inner(
            frame,
            vertices,
            [width as usize, height as usize],
            settings,
            Capture::Probe(index, &mut surface),
        )?;
        Ok(PixelProbe {
            rgba: self.rgba.as_chunks::<4>().0[index],
            linear: self.linear_radiance[index],
            depth: self.depth[index],
            overdraw: self.overdraw[index],
            triangle: self.triangle_ids[index],
            surface,
        })
    }

    pub fn layer(&self, view: DebugView) -> Option<&[u8]> {
        let layers = self.layers.as_ref()?;
        if view == DebugView::Lit {
            Some(&self.rgba)
        } else {
            Some(&layers[view as usize - 1])
        }
    }

    /// 1-based index into the source triangle stream. Background pixels are zero.
    /// Available after render_debug.
    pub fn triangle_ids(&self) -> &[u32] {
        &self.triangle_ids
    }

    /// Native depth at each pixel, or 1.0 where no surface was written.
    pub fn depths(&self) -> &[f32] {
        &self.depth
    }

    /// Shadow-map depth in top-left row-major order. Empty for disabled shadows.
    pub fn shadow_depths(&self) -> &[f32] {
        &self.shadow
    }

    /// Number of covered, alpha-surviving fragments regardless of depth.
    /// Available after render_debug.
    pub fn overdraw(&self) -> &[u32] {
        &self.overdraw
    }

    /// Exposed linear scene radiance before tone mapping from the Lit debug view.
    /// Background pixels use the clear color decoded from sRGB.
    pub fn linear_radiance(&self) -> &[[f32; 3]] {
        &self.linear_radiance
    }

    fn render_inner(
        &mut self,
        frame: &EngineScene,
        vertices: &[EngineVertex],
        [width, height]: [usize; 2],
        settings: DebugSettings<'_>,
        mut capture: Capture<'_>,
    ) -> Result<&[u8], RasterError> {
        let diagnostics = !matches!(capture, Capture::None);
        let all = matches!(capture, Capture::Layers);
        let pixels = width
            .checked_mul(height)
            .filter(|&pixels| pixels > 0 && pixels <= 16_777_216)
            .ok_or(RasterError::InvalidDimensions)?;
        if vertices.len() != frame.vertex_count as usize || !vertices.len().is_multiple_of(3) {
            return Err(RasterError::InvalidVertexCount);
        }
        let shadow_size = frame.shadow_size as usize;
        if shadow_size != 0 && (!shadow_size.is_power_of_two() || shadow_size > 2048) {
            return Err(RasterError::InvalidShadowSize);
        }
        initialize(&mut self.rgba, pixels * 4, 255)?;
        initialize(&mut self.depth, pixels, 1.0)?;
        let clear = if settings.view == DebugView::Overdraw {
            [0; 3]
        } else {
            frame.clear_rgb.map(byte)
        };
        for pixel in self.rgba.as_chunks_mut::<4>().0 {
            pixel[..3].copy_from_slice(&clear);
        }
        if all {
            let layers = self.layers.get_or_insert_with(Default::default);
            for layer in layers {
                initialize(layer, pixels * 4, 255)?;
                layer.copy_from_slice(&self.rgba);
            }
        } else {
            self.layers = None;
        }
        initialize(
            &mut self.triangle_ids,
            if diagnostics { pixels } else { 0 },
            0,
        )?;
        initialize(&mut self.overdraw, if diagnostics { pixels } else { 0 }, 0)?;
        let linear_capture = diagnostics && settings.view == DebugView::Lit;
        initialize(
            &mut self.linear_radiance,
            if linear_capture { pixels } else { 0 },
            clear.map(linear),
        )?;

        let shadow_matrix = Mat4::from_cols_array(frame.light_view_projection);
        initialize(&mut self.shadow, shadow_size * shadow_size, 1.0)?;
        if shadow_size != 0 {
            draw(
                vertices,
                shadow_matrix,
                &mut RasterTarget {
                    size: [shadow_size, shadow_size],
                    depth: &mut self.shadow,
                    overdraw: &mut [],
                    shadow: true,
                    wireframe: false,
                    maps: settings.maps,
                },
                |_| {},
            );
        }

        let exposure = if settings.exposure_ev.is_finite() {
            libm::exp2f(settings.exposure_ev.clamp(-126.0, 127.0))
        } else {
            1.0
        };
        let shade = Shading {
            eye: frame.eye.into(),
            to_light: Vec3::from(frame.to_light).normalize_or(Vec3::Y),
            incoming: Vec3::from(frame.light_color) * frame.intensity,
            ambient: frame.ambient,
            points: frame.points,
            maps: settings.maps,
            environment: settings.environment,
            shadow_matrix,
            shadow_size,
            shadow: &self.shadow,
            exposure,
        };
        draw(
            vertices,
            Mat4::from_cols_array(frame.view_projection),
            &mut RasterTarget {
                size: [width, height],
                depth: &mut self.depth,
                overdraw: &mut self.overdraw,
                shadow: false,
                wireframe: all || settings.view == DebugView::Wireframe,
                maps: settings.maps,
            },
            |fragment| {
                let offset = fragment.offset;
                if diagnostics {
                    self.triangle_ids[offset] = fragment.id;
                }
                let rgb = match settings.view {
                    DebugView::Overdraw => return,
                    DebugView::TriangleId => id_color(fragment.id),
                    DebugView::Wireframe => {
                        if fragment.wire {
                            [117, 230, 247]
                        } else {
                            [17, 26, 34]
                        }
                    }
                    mode => {
                        let probe = match &mut capture {
                            Capture::Probe(index, out) if *index == offset => Some(&mut **out),
                            _ => None,
                        };
                        let (linear_rgb, radiance) =
                            shade.pixel(&fragment, mode, self.layers.as_mut(), probe);
                        if linear_capture {
                            self.linear_radiance[offset] = radiance.to_array();
                        }
                        linear_rgb.to_array().map(|component| byte(srgb(component)))
                    }
                };
                self.rgba[offset * 4..offset * 4 + 3].copy_from_slice(&rgb);
            },
        );
        if settings.view == DebugView::Overdraw || all {
            let buffer = if let Some(layers) = &mut self.layers {
                &mut layers[DebugView::Overdraw as usize - 1]
            } else {
                &mut self.rgba
            };
            let pixels = buffer.as_chunks_mut::<4>().0;
            for (pixel, &count) in pixels.iter_mut().zip(&self.overdraw) {
                pixel[..3].copy_from_slice(&overdraw_color(count));
            }
        }
        Ok(&self.rgba)
    }
}

fn initialize<T: Clone>(buffer: &mut Vec<T>, size: usize, value: T) -> Result<(), RasterError> {
    buffer.clear();
    buffer
        .try_reserve(size)
        .map_err(|_| RasterError::Allocation)?;
    buffer.resize(size, value);
    Ok(())
}

struct RasterTarget<'a> {
    size: [usize; 2],
    depth: &'a mut [f32],
    overdraw: &'a mut [u32],
    shadow: bool,
    wireframe: bool,
    maps: Option<&'a SurfaceMaps>,
}

fn draw(
    vertices: &[EngineVertex],
    matrix: Mat4,
    target: &mut RasterTarget<'_>,
    mut fragment: impl FnMut(Fragment<'_>),
) {
    for (index, triangle) in vertices.as_chunks::<3>().0.iter().enumerate() {
        let points = [0, 1, 2].map(|i| RasterVertex::transformed(&triangle[i], matrix));
        if points
            .iter()
            .flat_map(|point| point.clip)
            .any(|value| !value.is_finite())
        {
            continue;
        }
        let mut clipped = [RasterVertex::default(); 10];
        let count = clip_triangle(points, &mut clipped);
        let cutout = points.iter().any(|point| point.data[CUTOFF_VARYING] > 0.0);
        for i in 1..count.saturating_sub(1) {
            raster_triangle(
                [clipped[0], clipped[i], clipped[i + 1]],
                index as u32 + 1,
                [true, i + 2 == count, i == 1],
                cutout,
                target,
                &mut fragment,
            );
        }
    }
}

fn clip_triangle(triangle: [RasterVertex; 3], output: &mut [RasterVertex; 10]) -> usize {
    let mut temporary = [RasterVertex::default(); 10];
    output[..3].copy_from_slice(&triangle);
    let mut count = 3;
    for plane in 0..6 {
        let mut length = 0;
        let mut previous = output[count - 1];
        let mut previous_distance = clip_distances(previous.clip)[plane];
        for &vertex in &output[..count] {
            let distance = clip_distances(vertex.clip)[plane];
            if (distance < 0.0 && previous_distance > 0.0)
                || (distance > 0.0 && previous_distance < 0.0)
            {
                let t = previous_distance / (previous_distance - distance);
                temporary[length] = previous.lerp(vertex, t);
                length += 1;
            }
            if distance >= 0.0 {
                temporary[length] = vertex;
                length += 1;
            }
            previous = vertex;
            previous_distance = distance;
        }
        if length < 3 {
            return 0;
        }
        output[..length].copy_from_slice(&temporary[..length]);
        count = length;
    }
    count
}

struct Fragment<'a> {
    offset: usize,
    triangle: &'a [RasterVertex; 3],
    weights: [f32; 3],
    id: u32,
    wire: bool,
    depth: f32,
}

impl Fragment<'_> {
    fn interpolate<const N: usize>(&self, start: usize) -> [f32; N] {
        let total = self.weights.iter().sum::<f32>();
        let [a, b, c] = self.triangle;
        let [u, v, w] = self.weights;
        core::array::from_fn(|i| {
            let i = start + i;
            (a.data[i] * u + b.data[i] * v + c.data[i] * w) / total
        })
    }

    fn passes_cutout(&self, maps: Option<&SurfaceMaps>) -> bool {
        let [u, v, mapped] = self.interpolate(UV_VARYING);
        let [cutoff] = self.interpolate(CUTOFF_VARYING);
        if mapped > 0.5 && cutoff > 0.0 {
            let uv = mapped_uv(Vec2(u, v), mapped, self.interpolate(RECT_VARYING));
            maps.map_or(1.0, |maps| maps.opacity(uv)) >= cutoff
        } else {
            true
        }
    }
}

fn raster_triangle(
    triangle: [RasterVertex; 3],
    id: u32,
    outline: [bool; 3],
    cutout: bool,
    target: &mut RasterTarget<'_>,
    mut fragment: impl FnMut(Fragment<'_>),
) {
    let [width, height] = target.size;
    if triangle.iter().any(|point| point.clip[3] <= 0.0) {
        return;
    }
    let projected = triangle.map(|point| {
        let [x, y, z, w] = point.clip;
        [
            (x / w * 0.5 + 0.5) * width as f32,
            (0.5 - y / w * 0.5) * height as f32,
            z / w,
        ]
    });
    let [a, b, c] = projected;
    let area = edge(a, b, [c[0], c[1]]);
    if !area.is_finite() || area.abs() < 1e-9 {
        return;
    }
    let range = |axis: usize, limit: usize| {
        let low = libm::floorf(a[axis].min(b[axis]).min(c[axis])).max(0.0) as usize;
        let high = libm::ceilf(a[axis].max(b[axis]).max(c[axis])).min(limit as f32) as usize;
        low..high
    };
    let reciprocal_area = 1.0 / area;
    let bias = if target.shadow {
        let slope_x =
            ((c[1] - b[1]) * (a[2] - c[2]) + (a[1] - c[1]) * (b[2] - c[2])) * reciprocal_area;
        let slope_y =
            ((c[0] - b[0]) * (a[2] - c[2]) + (a[0] - c[0]) * (b[2] - c[2])) * reciprocal_area;
        (0.0002 + slope_x.abs().max(slope_y.abs())).min(0.002)
    } else {
        0.0
    };
    let reciprocal_w = triangle.map(|vertex| 1.0 / vertex.clip[3]);
    let bounds = [(b, c), (c, a), (a, b)];
    let edges = bounds.map(|(from, to)| ScreenEdge::new(from, to, area.signum()));
    let inverse_area = reciprocal_area.abs();
    let wire_limits = if target.wireframe {
        edges.map(|edge| libm::sqrtf(edge.x * edge.x + edge.y * edge.y) * 1.1)
    } else {
        [0.0; 3]
    };
    let x_range = range(0, width);
    for y in range(1, height) {
        for x in x_range.clone() {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let values = edges.map(|edge| edge.value(p));
            if values
                .iter()
                .zip(edges)
                .any(|(&value, edge)| value < 0.0 || (value == 0.0 && !edge.inclusive))
            {
                continue;
            }
            let u = values[0] * inverse_area;
            let v = values[1] * inverse_area;
            let w = 1.0 - u - v;
            let z = (u * a[2] + v * b[2] + w * c[2] + bias).clamp(0.0, 1.0);
            let offset = y * width + x;
            let nearer = z < target.depth[offset];
            if !nearer && target.overdraw.is_empty() {
                continue;
            }
            let hit = Fragment {
                offset,
                triangle: &triangle,
                weights: [
                    u * reciprocal_w[0],
                    v * reciprocal_w[1],
                    w * reciprocal_w[2],
                ],
                id,
                wire: target.wireframe && (0..3).any(|i| outline[i] && values[i] <= wire_limits[i]),
                depth: z,
            };
            if cutout && !hit.passes_cutout(target.maps) {
                continue;
            }
            if let Some(overdraw) = target.overdraw.get_mut(offset) {
                *overdraw = overdraw.saturating_add(1);
            }
            if nearer {
                target.depth[offset] = z;
                fragment(hit);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ScreenEdge {
    x: f32,
    y: f32,
    constant: f32,
    inclusive: bool,
}

impl ScreenEdge {
    fn new(a: [f32; 3], b: [f32; 3], orientation: f32) -> Self {
        let dx = (b[0] - a[0]) * orientation;
        let dy = (b[1] - a[1]) * orientation;
        Self {
            x: -dy,
            y: dx,
            constant: (a[0] * b[1] - a[1] * b[0]) * orientation,
            inclusive: dy < 0.0 || (dy == 0.0 && dx > 0.0),
        }
    }

    fn value(self, [x, y]: [f32; 2]) -> f32 {
        self.x * x + self.y * y + self.constant
    }
}

fn edge(a: [f32; 3], b: [f32; 3], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

struct Shading<'a> {
    eye: Vec3,
    to_light: Vec3,
    incoming: Vec3,
    ambient: f32,
    points: [PointLight; 2],
    maps: Option<&'a SurfaceMaps>,
    environment: Option<&'a Environment>,
    exposure: f32,
    shadow_matrix: Mat4,
    shadow_size: usize,
    shadow: &'a [f32],
}

impl Shading<'_> {
    fn pixel(
        &self,
        fragment: &Fragment<'_>,
        mode: DebugView,
        layers: Option<&mut [Vec<u8>; DebugView::TriangleId as usize]>,
        probe: Option<&mut Option<SurfaceSample>>,
    ) -> (Vec3, Vec3) {
        let [x, y, z, nx, ny, nz, r, g, b, mut roughness, mut metallic, emissive, tx, ty, tz, hand, u, v, mapped, ao, rect_x, rect_y, rect_w, rect_h, er, eg, eb, _] =
            fragment.interpolate(0);
        let position = Vec3(x, y, z);
        let mut normal = Vec3(nx, ny, nz).normalize_or(Vec3::Y);
        let mut albedo = Vec3(r, g, b).max(Vec3::ZERO);
        let mut additive = Vec3(er, eg, eb);
        let mut visibility = 1.0 - ao.clamp(0.0, 1.0);
        if let Some(maps) = self.maps.filter(|_| mapped > 0.5) {
            let uv = mapped_uv(Vec2(u, v), mapped, [rect_x, rect_y, rect_w, rect_h]);
            let mut m = maps.sample(uv);
            if mapped > 3.5 {
                visibility *= (0.5 * m.normal.2 + 0.5).clamp(0., 1.);
                m.normal.2 =
                    libm::sqrtf((1. - m.normal.0 * m.normal.0 - m.normal.1 * m.normal.1).max(0.));
            }
            albedo = albedo * m.color;
            roughness *= m.roughness;
            metallic *= m.metallic;
            if additive != Vec3::ZERO {
                additive = additive * maps.emission(uv);
            }
            if hand.abs() > 0.5 {
                let t = Vec3(tx, ty, tz);
                let t = (t - normal * normal.dot(t)).normalize_or(Vec3::ZERO);
                let b = normal.cross(t) * hand.signum();
                normal =
                    (t * m.normal.0 + b * m.normal.1 + normal * m.normal.2).normalize_or(normal);
            }
        }
        let emission = albedo * emissive + additive;
        let roughness = roughness.clamp(0.045, 1.0);
        let metal = metallic.clamp(0.0, 1.0);
        let gray = |value| Vec3::ONE * value;
        let ordinary = match mode {
            DebugView::Albedo => Some(albedo),
            DebugView::Normal => Some(normal * 0.5 + gray(0.5)),
            DebugView::Roughness => Some(gray(roughness)),
            DebugView::Metallic => Some(gray(metal)),
            DebugView::Uv => Some(Vec3(fract(u), fract(v), 0.0)),
            DebugView::Depth => Some(gray(fragment.depth)),
            DebugView::Shadow => Some(gray(
                self.lit_fraction(position, normal.dot(self.to_light).clamp(0.0, 1.0)),
            )),
            DebugView::Emission => Some(tone_map(emission)),
            DebugView::Occlusion => Some(gray(visibility)),
            _ => None,
        };
        if let Some(rgb) = ordinary {
            return (rgb, Vec3::ZERO);
        }

        let view = (self.eye - position).normalize_or(Vec3::Y);
        let nv = normal.dot(view).clamp(0.0, 1.0);
        let alpha2 = roughness * roughness * roughness * roughness;
        let f0 = Vec3(0.04, 0.04, 0.04).lerp(albedo, metal);
        let env = if let Some(environment) = self.environment {
            let reflected = normal * (2.0 * normal.dot(view)) - view;
            environment.sample(reflected, roughness * 5.0)
        } else {
            let reflected = normal * (2.0 * nv) - view;
            Vec3(0.29, 0.23, 0.30).lerp(
                Vec3(0.64, 0.92, 1.42),
                (reflected.1 * 0.5 + 0.5).clamp(0.0, 1.0),
            )
        };
        let reflection = f0 * env * (1.0 - 0.6 * roughness);
        if mode == DebugView::Reflection {
            return (tone_map(reflection), Vec3::ZERO);
        }

        let smith = |cosine: f32| {
            2.0 * cosine
                / (cosine + libm::sqrtf(alpha2 + (1. - alpha2) * cosine * cosine)).max(0.00001)
        };
        let brdf = |l: Vec3| {
            let nl = normal.dot(l).clamp(0., 1.);
            let halfway = (l + view).normalize_or(normal);
            let nh = normal.dot(halfway).clamp(0., 1.);
            let facing = 1. - view.dot(halfway).clamp(0., 1.);
            let ggx = nh * nh * (alpha2 - 1.) + 1.;
            let distribution = alpha2 / (core::f32::consts::PI * ggx * ggx).max(0.0000001);
            let fresnel = f0 + (Vec3::ONE - f0) * (facing * facing * facing * facing * facing);
            let specular =
                fresnel * (distribution * smith(nv) * smith(nl) / (4. * nl * nv).max(0.00001));
            let diffuse = (Vec3::ONE - fresnel) * albedo * ((1. - metal) / core::f32::consts::PI);
            (diffuse + specular) * nl
        };
        let shadow = self.lit_fraction(position, normal.dot(self.to_light).clamp(0., 1.));
        if let Some(result) = probe {
            *result = Some(SurfaceSample {
                position: position.to_array(),
                normal: normal.to_array(),
                uv: [u, v],
                albedo: albedo.to_array(),
                roughness,
                metallic: metal,
                ambient_visibility: visibility,
                light_visibility: shadow,
                reflection: reflection.to_array(),
                emission: emission.to_array(),
            });
        }
        if let Some(layers) = layers {
            let start = fragment.offset * 4;
            let mut write = |view: DebugView, rgb: [u8; 3]| {
                layers[view as usize - 1][start..start + 3].copy_from_slice(&rgb)
            };
            for (view, rgb) in [
                (DebugView::Albedo, albedo),
                (DebugView::Normal, normal * 0.5 + gray(0.5)),
                (DebugView::Roughness, gray(roughness)),
                (DebugView::Metallic, gray(metal)),
                (DebugView::Uv, Vec3(fract(u), fract(v), 0.)),
                (DebugView::Depth, gray(fragment.depth)),
                (DebugView::Shadow, gray(shadow)),
                (DebugView::Reflection, tone_map(reflection)),
                (DebugView::Emission, tone_map(emission)),
                (DebugView::Occlusion, gray(visibility)),
            ] {
                write(view, rgb.to_array().map(|v| byte(srgb(v))));
            }
            write(DebugView::TriangleId, id_color(fragment.id));
            write(
                DebugView::Wireframe,
                if fragment.wire {
                    [117, 230, 247]
                } else {
                    [17, 26, 34]
                },
            );
        }
        let mut color = brdf(self.to_light) * self.incoming * shadow;
        for p in self.points {
            if p.radius <= 0. || p.intensity <= 0. {
                continue;
            }
            let delta = Vec3::from(p.position) - position;
            let dist2 = delta.dot(delta);
            let r = dist2 / (p.radius * p.radius);
            let falloff = (1. - r * r).clamp(0., 1.);
            if falloff > 0. {
                color += brdf(delta.normalize_or(Vec3::ZERO))
                    * Vec3::from(p.color)
                    * (p.intensity * falloff * falloff / (dist2 + 0.05));
            }
        }
        let sky = self.environment.map_or_else(
            || {
                Vec3(0.23, 0.18, 0.20).lerp(
                    Vec3(0.75, 0.92, 1.22),
                    (normal.1 * 0.5 + 0.5).clamp(0.0, 1.0),
                )
            },
            |environment| environment.sample(normal, 5.0),
        );
        let ambient = albedo * sky * (1.0 - metal) + reflection;
        let hdr = (color + (ambient * (self.ambient * visibility) + emission)) * self.exposure;
        (tone_map(hdr), hdr)
    }

    fn lit_fraction(&self, Vec3(x, y, z): Vec3, nl: f32) -> f32 {
        if self.shadow_size == 0 {
            return 1.0;
        }
        let [x, y, depth, w] = self.shadow_matrix.transform_homogeneous([x, y, z, 1.0]);
        if w <= 0.0 || x.abs() > w || y.abs() > w || depth < 0.0 || depth > w {
            return 1.0;
        }
        let size = self.shadow_size as f32;
        let x = libm::floorf((0.5 + 0.5 * x / w) * size);
        let y = libm::floorf((0.5 - 0.5 * y / w) * size);
        let bias = 0.0003 + (1.0 - nl) * 0.0012;
        let depth = depth / w - bias;
        let mut light = 0.0;
        for row in [y - 1.0, y, y + 1.0] {
            for column in [x - 1.0, x, x + 1.0] {
                let row = row.clamp(0.0, size - 1.0) as usize;
                let column = column.clamp(0.0, size - 1.0) as usize;
                if depth <= self.shadow[row * self.shadow_size + column] {
                    light += 1.0;
                }
            }
        }
        light / 9.0
    }
}

fn tone_map(hdr: Vec3) -> Vec3 {
    let mapped = hdr.to_array().map(|channel| {
        let channel = channel.clamp(0.0, 1.0e7);
        (channel * (2.51 * channel + 0.03) / (channel * (2.43 * channel + 0.59) + 0.14))
            .clamp(0.0, 1.0)
    });
    mapped.into()
}

fn id_color(id: u32) -> [u8; 3] {
    let key = id.wrapping_mul(0x9e37_79b9);
    [key as u8, (key >> 8) as u8, (key >> 16) as u8].map(|channel| 52 + channel / 2)
}

fn overdraw_color(count: u32) -> [u8; 3] {
    match count {
        0 => [0, 0, 0],
        1 => [37, 93, 184],
        2 => [37, 172, 195],
        3..=4 => [108, 212, 105],
        5..=7 => [239, 225, 61],
        8..=11 => [246, 154, 48],
        _ => [251, 72, 58],
    }
}

fn srgb(value: f32) -> f32 {
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * libm::powf(value, 1.0 / 2.4) - 0.055
    }
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests;
