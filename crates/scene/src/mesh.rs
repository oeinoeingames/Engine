use alloc::{vec, vec::Vec};
use core::mem::size_of;

use crate::{Aabb, EngineScene, EngineVertex, Mat4, SkinWeights, Vec2, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeshError {
    Empty,
    InvalidIndex,
    InvalidAttribute,
    InvalidTexture,
}

#[derive(Clone, Copy, Debug)]
struct Vertex {
    position: Vec3,
    normal: Vec3,
    uv: Vec2,
}

pub struct Mesh {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    skin: Option<Vec<SkinWeights>>,
    colors: Vec<[f32; 3]>,
    targets: Vec<crate::model::MorphTarget>,
    bounds: Aabb,
}

impl Mesh {
    pub(crate) fn skin_by_height(&mut self) {
        let height = self.bounds.size().1.max(0.0001);
        self.skin = Some(
            self.vertices
                .iter()
                .map(|vertex| {
                    let mix = ((vertex.position.1 - self.bounds.min.1) / height).clamp(0.0, 1.0);
                    SkinWeights {
                        joints: [0, 1, 0, 0],
                        weights: [1.0 - mix, mix, 0.0, 0.0],
                    }
                })
                .collect(),
        );
    }

    /// Creates a counter-clockwise indexed triangle mesh. If normals are absent,
    /// this generates area-weighted normals across faces sharing a vertex.
    pub fn from_indexed(
        positions: &[[f32; 3]],
        normals: Option<&[[f32; 3]]>,
        texcoords: Option<&[[f32; 2]]>,
        indices: &[u32],
    ) -> Result<Self, MeshError> {
        if positions.is_empty() || indices.is_empty() {
            return Err(MeshError::Empty);
        }
        if !indices.len().is_multiple_of(3)
            || indices
                .iter()
                .any(|&index| index as usize >= positions.len())
        {
            return Err(MeshError::InvalidIndex);
        }
        if normals.is_some_and(|data| {
            data.len() != positions.len() || data.iter().flatten().any(|f| !f.is_finite())
        }) || texcoords.is_some_and(|data| {
            data.len() != positions.len() || data.iter().flatten().any(|f| !f.is_finite())
        }) || positions.iter().flatten().any(|f| !f.is_finite())
        {
            return Err(MeshError::InvalidAttribute);
        }
        let mut vertices: Vec<Vertex> = positions
            .iter()
            .enumerate()
            .map(|(index, &position)| Vertex {
                position: position.into(),
                normal: normals.map_or(Vec3::ZERO, |data| data[index].into()),
                uv: texcoords.map_or(Vec2::ZERO, |data| Vec2(data[index][0], data[index][1])),
            })
            .collect();
        if normals.is_none() {
            for triangle in indices.as_chunks::<3>().0 {
                let a = vertices[triangle[0] as usize].position;
                let b = vertices[triangle[1] as usize].position;
                let c = vertices[triangle[2] as usize].position;
                let face = (b - a).cross(c - a);
                for &index in triangle {
                    vertices[index as usize].normal += face;
                }
            }
        }
        for vertex in &mut vertices {
            vertex.normal = vertex.normal.normalize_or(Vec3::Y);
        }
        let bounds = Aabb::from_points(vertices.iter().map(|vertex| vertex.position))
            .ok_or(MeshError::Empty)?;
        Ok(Self {
            vertices,
            indices: indices.to_vec(),
            skin: None,
            colors: Vec::new(),
            targets: Vec::new(),
            bounds,
        })
    }

    /// Optional linear RGB multiplier for each vertex. An empty vector resets it.
    pub fn set_colors(&mut self, colors: Vec<[f32; 3]>) -> Result<(), MeshError> {
        if (!colors.is_empty() && colors.len() != self.vertices.len())
            || colors.iter().flatten().any(|v| !(0.0..=1.0).contains(v))
        {
            return Err(MeshError::InvalidAttribute);
        }
        self.colors = colors;
        Ok(())
    }
    pub fn colors(&self) -> &[[f32; 3]] {
        &self.colors
    }
    pub fn targets(&self) -> &[crate::model::MorphTarget] {
        &self.targets
    }
    // ModelData validates the size and content of every optional attribute once.
    pub(crate) fn set_targets(&mut self, targets: Vec<crate::model::MorphTarget>) {
        self.targets = targets;
    }
    fn morph(&self, index: usize, weights: &[f32]) -> Vertex {
        let mut v = self.vertices[index];
        for (t, &w) in self.targets.iter().zip(weights) {
            if w == 0. {
                continue;
            }
            if let Some(&p) = t.positions.get(index) {
                v.position += Vec3::from(p) * w;
            }
            if let Some(&n) = t.normals.get(index) {
                v.normal += Vec3::from(n) * w;
            }
        }
        v
    }
    pub fn set_skin(&mut self, skin: Option<Vec<SkinWeights>>) -> Result<(), MeshError> {
        if skin
            .as_ref()
            .is_some_and(|data| data.len() != self.vertices.len())
        {
            return Err(MeshError::InvalidAttribute);
        }
        self.skin = skin;
        Ok(())
    }

    pub(crate) fn posed_positions<'a>(
        &'a self,
        world: Mat4,
        palette: Option<&'a [Mat4]>,
        morph_weights: &'a [f32],
    ) -> impl Iterator<Item = Vec3> + 'a {
        // Iterate referenced positions so unused vertices cannot move a preview
        // camera. A valid mesh has a nonempty, bounds-checked index list.
        self.indices.iter().map(move |&i| {
            let pos = self.morph(i as usize, morph_weights).position;
            match (self.skin.as_deref(), palette) {
                (Some(weights), Some(p)) => weights[i as usize].deform(pos, Vec3::Y, p, p).0,
                _ => world.transform_point(pos),
            }
        })
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    /// Rest-pose vertex positions in object space.
    pub fn positions(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.vertices.iter().map(|vertex| vertex.position)
    }

    /// Counter-clockwise triangle corner indices.
    pub fn indices(&self) -> &[u32] {
        &self.indices
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn resident_bytes(&self) -> usize {
        self.vertices.capacity() * size_of::<Vertex>()
            + self.colors.capacity() * size_of::<[f32; 3]>()
            + self.targets.capacity() * size_of::<crate::model::MorphTarget>()
            + self
                .targets
                .iter()
                .map(|t| (t.positions.capacity() + t.normals.capacity()) * size_of::<[f32; 3]>())
                .sum::<usize>()
            + self.indices.capacity() * size_of::<u32>()
            + self
                .skin
                .as_ref()
                .map_or(0, |skin| skin.capacity() * size_of::<SkinWeights>())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub albedo: Vec3,
    pub roughness: f32,
    pub metallic: f32,
    pub emissive: f32,
}

impl Material {
    pub const fn new(albedo: Vec3, roughness: f32, metallic: f32, emissive: f32) -> Self {
        Self {
            albedo,
            roughness,
            metallic,
            emissive,
        }
    }
}

impl Default for Material {
    fn default() -> Self {
        Self::new(Vec3(0.62, 0.62, 0.62), 0.53, 0.0, 0.0)
    }
}

/// Uncompressed RGB8 tangent-space normals sampled in top-left UV convention.
pub struct NormalMap {
    width: u32,
    height: u32,
    rgb: Vec<[u8; 3]>,
}

impl NormalMap {
    pub fn resident_bytes(&self) -> usize {
        self.rgb.capacity() * size_of::<[u8; 3]>()
    }

    pub fn new(width: u32, height: u32, rgb: Vec<[u8; 3]>) -> Result<Self, MeshError> {
        if width == 0
            || height == 0
            || (width as usize).checked_mul(height as usize) != Some(rgb.len())
        {
            return Err(MeshError::InvalidTexture);
        }
        Ok(Self { width, height, rgb })
    }

    pub fn sample(&self, uv: Vec2) -> Vec3 {
        fn coordinate(value: f32, size: u32) -> (u32, u32, f32) {
            let value = if value.is_finite() { value } else { 0.0 };
            let texel = (value - libm::floorf(value)) * size as f32 - 0.5;
            let low = libm::floorf(texel);
            let index = (low as i64).rem_euclid(size as i64) as u32;
            (index, (index + 1) % size, texel - low)
        }
        let (x, x_next, tx) = coordinate(uv.0, self.width);
        let (y, y_next, ty) = coordinate(uv.1, self.height);
        let texel = |x, y| {
            let [r, g, b] = self.rgb[y as usize * self.width as usize + x as usize];
            Vec3(r as f32, g as f32, b as f32) * (2.0 / 255.0) - Vec3::ONE
        };
        let a = texel(x, y).lerp(texel(x_next, y), tx);
        let b = texel(x, y_next).lerp(texel(x_next, y_next), tx);
        a.lerp(b, ty).normalize_or(Vec3::Z)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub up: Vec3,
    pub vertical_fov: f32,
    pub aspect: f32,
    pub near: f32,
    pub far: f32,
}

impl Camera {
    pub fn view_projection(self) -> Mat4 {
        Mat4::perspective(self.vertical_fov, self.aspect, self.near, self.far)
            * Mat4::look_at(self.eye, self.target, self.up)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DirectionalLight {
    pub to_light: Vec3,
    pub color: Vec3,
    pub intensity: f32,
    pub shadow_center: Vec3,
    pub shadow_radius: f32,
    pub shadow_size: u32,
}

impl DirectionalLight {
    pub fn view_projection(self) -> Mat4 {
        let direction = self.to_light.normalize_or(Vec3::Y);
        let radius = self.shadow_radius.max(0.1);
        Mat4::orthographic(radius, radius, 0.0, radius * 4.0)
            * Mat4::look_at(
                self.shadow_center + direction * radius * 2.0,
                self.shadow_center,
                Vec3::Y,
            )
    }

    fn shadow_size(self) -> u32 {
        if self.shadow_size == 0 {
            return 0;
        }
        self.shadow_size.min(2048).next_power_of_two()
    }
}

pub struct Lod<'a> {
    /// First distance at which this mesh can replace the base mesh.
    pub min_distance: f32,
    pub mesh: &'a Mesh,
}

pub struct MeshInstance<'a> {
    pub mesh: &'a Mesh,
    pub transform: Mat4,
    pub material: Material,
    pub normal_map: Option<&'a NormalMap>,
    /// Sample the frame's SurfaceMaps pair at each pixel using the mesh UVs.
    pub mapped: bool,
    /// An optional atlas tile. Origin and extent are normalized to the entire texture.
    pub uv_rect: Option<[f32; 4]>,
    pub clamp_uv: bool,
    /// Atlas stores tangent normal XY, linear ambient visibility and metallic.
    pub packed_ao: bool,
    /// Additive linear RGB modulated by the optional emission texture.
    pub emission: Vec3,
    pub alpha_cutoff: f32,
    /// Fraction of indirect lighting occluded. Zero keeps full ambient light.
    pub occlusion: f32,
    pub palette: Option<&'a [Mat4]>,
    /// Relative shape keys are applied in local space before joint skinning.
    pub morph_weights: &'a [f32],
    pub lods: &'a [Lod<'a>],
    /// Optional object-space bound enclosing all LODs and poses.
    /// Skinned meshes without a conservative bound skip frustum culling.
    pub bounds_override: Option<Aabb>,
}

impl<'a> MeshInstance<'a> {
    pub fn new(mesh: &'a Mesh, transform: Mat4, material: Material) -> Self {
        Self {
            mesh,
            transform,
            material,
            normal_map: None,
            mapped: false,
            uv_rect: None,
            clamp_uv: false,
            packed_ao: false,
            emission: Vec3::ZERO,
            alpha_cutoff: 0.,
            occlusion: 0.,
            palette: None,
            morph_weights: &[],
            lods: &[],
            bounds_override: None,
        }
    }
}

#[derive(Default)]
pub struct SceneBuilder {
    frame: EngineScene,
    vertices: Vec<EngineVertex>,
    normal_palette: Vec<Mat4>,
    posed: Vec<EngineVertex>,
}

impl SceneBuilder {
    /// Retained across begin() calls.
    pub fn set_anti_aliasing(&mut self, mode: crate::AntiAliasing) {
        self.frame.set_anti_aliasing(mode);
    }
    pub fn with_capacity(vertex_count: usize) -> Self {
        Self {
            vertices: Vec::with_capacity(vertex_count),
            ..Self::default()
        }
    }

    pub fn begin(
        &mut self,
        camera: Camera,
        light: DirectionalLight,
        ambient: f32,
        clear_rgb: Vec3,
    ) {
        self.vertices.clear();
        self.frame = EngineScene {
            reserved: self.frame.reserved,
            shadow_size: light.shadow_size(),
            view_projection: camera.view_projection().to_cols_array(),
            light_view_projection: light.view_projection().to_cols_array(),
            eye: camera.eye.to_array(),
            ambient: ambient.max(0.0),
            to_light: light.to_light.normalize_or(Vec3::Y).to_array(),
            intensity: light.intensity.max(0.0),
            light_color: light.color.to_array(),
            clear_rgb: clear_rgb.to_array(),
            ..EngineScene::default()
        };
    }

    pub fn set_point_lights(&mut self, lights: [crate::PointLight; 2]) {
        self.frame.points = lights;
    }
    pub fn submit(&mut self, instance: MeshInstance<'_>) {
        let eye = Vec3::from(self.frame.eye);
        let center = instance
            .transform
            .transform_point(instance.mesh.bounds.center());
        let distance = (eye - center).length();
        let mesh = instance
            .lods
            .iter()
            .filter(|lod| lod.min_distance <= distance)
            .max_by(|a, b| a.min_distance.total_cmp(&b.min_distance))
            .map_or(instance.mesh, |lod| lod.mesh);
        let skin = mesh.skin.as_ref().zip(instance.palette);
        let cull_bounds = instance
            .bounds_override
            .or_else(|| (skin.is_none() && mesh.targets.is_empty()).then_some(mesh.bounds));
        if let Some(bounds) = cull_bounds {
            let corners = bounds.transformed(instance.transform).corners();
            let outside_view = outside_clip(corners, self.frame.view_projection);
            let outside_shadow = self.frame.shadow_size == 0
                || outside_clip(corners, self.frame.light_view_projection);
            if outside_view && outside_shadow {
                return;
            }
        }
        let normal_matrix = instance.transform.normal_matrix();
        let reverse = instance.transform.flips_winding();
        if let Some((_, palette)) = skin {
            self.normal_palette.clear();
            self.normal_palette
                .extend(palette.iter().copied().map(Mat4::normal_matrix));
        }
        let palette = skin.map(|(weights, palette)| (weights, palette, &self.normal_palette));
        let pose = |mut vertex: Vertex, index: usize| {
            if let Some((weights, palette, normals)) = palette {
                (vertex.position, vertex.normal) =
                    weights[index].deform(vertex.position, vertex.normal, palette, normals);
            }
            vertex.position = instance.transform.transform_point(vertex.position);
            vertex.normal = normal_matrix
                .transform_vector(vertex.normal)
                .normalize_or(Vec3::Y);
            vertex
        };
        let albedo = instance.material.albedo.max(Vec3::ZERO);
        let shared = EngineVertex {
            roughness: instance.material.roughness.clamp(0.0, 1.0),
            metallic: instance.material.metallic.clamp(0.0, 1.0),
            albedo: albedo.to_array(),
            emissive: instance.material.emissive.max(0.0),
            mapped: match (instance.mapped, instance.uv_rect, instance.clamp_uv) {
                (false, _, _) => 0.,
                (true, None, _) => 1.,
                (true, Some(_), false) if instance.packed_ao => 4.,
                (true, Some(_), true) if instance.packed_ao => 5.,
                (true, Some(_), false) => 2.,
                (true, Some(_), true) => 3.,
            },
            uv_rect: instance.uv_rect.unwrap_or([0., 0., 1., 1.]),
            emission: instance.emission.max(Vec3::ZERO).to_array(),
            alpha_cutoff: instance.alpha_cutoff.clamp(0., 1.),
            occlusion: instance.occlusion.clamp(0., 1.),
            ..EngineVertex::default()
        };
        let finish = |vertex: Vertex, index: usize| EngineVertex {
            position: vertex.position.to_array(),
            normal: vertex.normal.to_array(),
            uv: [vertex.uv.0, vertex.uv.1],
            albedo: mesh.colors.get(index).map_or(shared.albedo, |&tint| {
                (albedo * Vec3::from(tint)).to_array()
            }),
            ..shared
        };
        // Triangles share vertices, so finish each vertex once and copy it.
        // Normal maps change a vertex per triangle and cannot share the result.
        self.posed.clear();
        if instance.normal_map.is_none() {
            self.posed.extend((0..mesh.vertices.len()).map(|index| {
                finish(
                    pose(mesh.morph(index, instance.morph_weights), index),
                    index,
                )
            }));
        }
        self.vertices.reserve(mesh.indices.len());
        // Without per-triangle work every corner is a copy of a posed vertex.
        if instance.normal_map.is_none() && !instance.mapped && !reverse {
            let whole = mesh.indices.len() / 3 * 3;
            let posed = &self.posed;
            self.vertices.extend(
                mesh.indices[..whole]
                    .iter()
                    .map(|&index| posed[index as usize]),
            );
            return;
        }
        for indices in mesh.indices.as_chunks::<3>().0 {
            let mut order = indices.map(|index| index as usize);
            let mut triangle = if let Some(map) = instance.normal_map {
                let mut triangle = order.map(|index| mesh.morph(index, instance.morph_weights));
                perturb_normals(&mut triangle, map);
                core::array::from_fn(|corner| {
                    finish(pose(triangle[corner], order[corner]), order[corner])
                })
            } else {
                if reverse {
                    order.swap(1, 2);
                }
                if !instance.mapped {
                    for index in order {
                        self.vertices.push(self.posed[index]);
                    }
                    continue;
                }
                order.map(|index| self.posed[index])
            };
            if reverse && instance.normal_map.is_some() {
                triangle.swap(1, 2);
            }
            if instance.mapped {
                let corners = triangle.map(|vertex| Vertex {
                    position: vertex.position.into(),
                    normal: vertex.normal.into(),
                    uv: Vec2(vertex.uv[0], vertex.uv[1]),
                });
                if let Some((t, b)) = tangent_basis(corners) {
                    for (out, corner) in triangle.iter_mut().zip(corners) {
                        let n = corner.normal;
                        let t = (t - n * n.dot(t)).normalize_or(Vec3::ZERO);
                        out.tangent = t.to_array();
                        out.handedness = if t == Vec3::ZERO {
                            0.
                        } else if n.cross(t).dot(b) < 0. {
                            -1.
                        } else {
                            1.
                        };
                    }
                }
            }
            self.vertices.extend_from_slice(&triangle);
        }
    }

    /// Copies the packet. Its vertex pointer follows the lifetime documented on
    /// EngineScene. Safe software consumers can instead use vertices().
    pub fn frame(&self) -> EngineScene {
        let count = self.vertices.len().min((u32::MAX as usize / 3) * 3) as u32;
        EngineScene {
            vertices: if count == 0 {
                core::ptr::null()
            } else {
                self.vertices.as_ptr()
            },
            vertex_count: count,
            ..self.frame
        }
    }

    pub fn vertices(&self) -> &[EngineVertex] {
        &self.vertices[..self.vertices.len().min((u32::MAX as usize / 3) * 3)]
    }

    pub fn resident_bytes(&self) -> usize {
        self.vertices.capacity() * size_of::<EngineVertex>()
            + self.normal_palette.capacity() * size_of::<Mat4>()
            + self.posed.capacity() * size_of::<EngineVertex>()
    }
}

pub(crate) fn clip_distances([x, y, z, w]: [f32; 4]) -> [f32; 6] {
    [w + x, w - x, w + y, w - y, z, w - z]
}

fn outside_clip(corners: [Vec3; 8], matrix: [f32; 16]) -> bool {
    let matrix = Mat4::from_cols_array(matrix);
    let mut common = 0b11_1111;
    for Vec3(x, y, z) in corners {
        let clip = matrix.transform_homogeneous([x, y, z, 1.0]);
        let mut mask = 0;
        for (plane, distance) in clip_distances(clip).into_iter().enumerate() {
            if distance < 0.0 {
                mask |= 1 << plane;
            }
        }
        common &= mask;
    }
    common != 0
}

fn tangent_basis([a, b, c]: [Vertex; 3]) -> Option<(Vec3, Vec3)> {
    let ab = b.position - a.position;
    let ac = c.position - a.position;
    let duv_ab = b.uv - a.uv;
    let duv_ac = c.uv - a.uv;
    let determinant = duv_ab.0 * duv_ac.1 - duv_ab.1 * duv_ac.0;
    if !determinant.is_finite() || determinant.abs() < 1e-10 {
        return None;
    }
    let tangent = (ab * duv_ac.1 - ac * duv_ab.1) / determinant;
    let bitangent = (ac * duv_ab.0 - ab * duv_ac.0) / determinant;
    Some((tangent, bitangent))
}

fn perturb_normals(triangle: &mut [Vertex; 3], map: &NormalMap) {
    let Some((tangent, bitangent)) = tangent_basis(*triangle) else {
        return;
    };
    for vertex in triangle {
        let normal = vertex.normal;
        let tangent = (tangent - normal * normal.dot(tangent)).normalize_or(Vec3::ZERO);
        if tangent == Vec3::ZERO {
            continue;
        }
        let bitangent_basis = normal.cross(tangent);
        let sign = if bitangent_basis.dot(bitangent) < 0.0 {
            -1.0
        } else {
            1.0
        };
        let Vec3(x, y, z) = map.sample(vertex.uv);
        vertex.normal =
            (tangent * x + bitangent_basis * (y * sign) + normal * z).normalize_or(normal);
    }
}

pub(crate) fn cube() -> Mesh {
    let faces = [
        (Vec3::X, -Vec3::Z, Vec3::Y),
        (-Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::X, -Vec3::Z),
        (-Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (-Vec3::Z, -Vec3::X, Vec3::Y),
    ];
    let mut positions = Vec::with_capacity(24);
    let mut normals = Vec::with_capacity(24);
    let mut uv = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);
    for (normal, right, up) in faces {
        let base = positions.len() as u32;
        positions.extend(
            [
                (normal - right - up).to_array(),
                (normal + right - up).to_array(),
                (normal + right + up).to_array(),
                (normal - right + up).to_array(),
            ]
            .map(|point| point.map(|coordinate| coordinate * 0.5)),
        );
        normals.extend([normal.to_array(); 4]);
        uv.extend([
            [0.125, 0.875],
            [0.875, 0.875],
            [0.875, 0.125],
            [0.125, 0.125],
        ]);
        indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    Mesh::from_indexed(&positions, Some(&normals), Some(&uv), &indices).expect("cube geometry")
}

pub(crate) fn octahedron() -> Mesh {
    let mut positions = Vec::with_capacity(24);
    let equator = [Vec3::X, -Vec3::Z, -Vec3::X, Vec3::Z];
    for index in 0..4 {
        let a = equator[index];
        let b = equator[(index + 1) % 4];
        positions.extend([Vec3::Y.to_array(), a.to_array(), b.to_array()]);
        positions.extend([-Vec3::Y, b, a].map(Vec3::to_array));
    }
    let indices: Vec<u32> = (0..positions.len() as u32).collect();
    Mesh::from_indexed(&positions, None, None, &indices).expect("octahedron geometry")
}

pub(crate) fn cylinder(sides: u32) -> Mesh {
    let mut positions = vec![[0.0, 0.5, 0.0], [0.0, -0.5, 0.0]];
    let mut indices = Vec::new();
    for side in 0..sides {
        let angle = core::f32::consts::TAU * side as f32 / sides as f32;
        let next = core::f32::consts::TAU * (side + 1) as f32 / sides as f32;
        let top_a = [libm::cosf(angle), 0.5, -libm::sinf(angle)];
        let top_b = [libm::cosf(next), 0.5, -libm::sinf(next)];
        let bottom_a = [top_a[0], -0.5, top_a[2]];
        let bottom_b = [top_b[0], -0.5, top_b[2]];
        let start = positions.len() as u32;
        positions.extend([
            top_a, top_b, bottom_a, bottom_b, top_a, top_b, bottom_a, bottom_b,
        ]);
        indices.extend([
            0,
            start,
            start + 1,
            1,
            start + 3,
            start + 2,
            start + 4,
            start + 6,
            start + 7,
            start + 4,
            start + 7,
            start + 5,
        ]);
    }
    Mesh::from_indexed(&positions, None, None, &indices).expect("cylinder geometry")
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn camera() -> Camera {
        Camera {
            eye: Vec3(0.0, 0.0, 5.0),
            target: Vec3::ZERO,
            up: Vec3::Y,
            vertical_fov: 0.75,
            near: 0.1,
            far: 40.0,
            aspect: 1.0,
        }
    }

    fn light() -> DirectionalLight {
        DirectionalLight {
            to_light: Vec3::Y,
            color: Vec3::ONE,
            intensity: 1.0,
            shadow_center: Vec3::ZERO,
            shadow_radius: 7.0,
            shadow_size: 0,
        }
    }

    #[test]
    fn selects_lod_and_culls_outside_view() {
        let base = cube();
        let lod = octahedron();
        let mut builder = SceneBuilder::default();
        builder.begin(camera(), light(), 0.25, Vec3::ZERO);
        let material = Material::default();
        builder.submit(MeshInstance::new(&base, Mat4::IDENTITY, material));
        let mut distant =
            MeshInstance::new(&base, Mat4::translation(Vec3(0.0, 0.0, -9.0)), material);
        let lods = [Lod {
            min_distance: 10.0,
            mesh: &lod,
        }];
        distant.lods = &lods;
        builder.submit(distant);
        builder.submit(MeshInstance::new(
            &base,
            Mat4::translation(Vec3(30.0, 0.0, 0.0)),
            material,
        ));
        assert_eq!(builder.vertices().len(), 36 + 24);
        assert_eq!(builder.frame().vertex_count, 60);
    }

    #[test]
    fn shadow_casters_outside_camera_are_preserved() {
        let mut sun = light();
        sun.shadow_size = 200;
        let mut builder = SceneBuilder::default();
        builder.begin(camera(), sun, 0.2, Vec3::ZERO);
        let mesh = cube();
        builder.submit(MeshInstance::new(
            &mesh,
            Mat4::translation(Vec3(4.0, 0.0, 0.0)),
            Material::default(),
        ));
        assert_eq!(builder.frame().shadow_size, 256);
        assert_eq!(builder.frame().vertex_count, 36);
    }

    #[test]
    fn normal_map_perturbs_world_space_normals() {
        let mesh = Mesh::from_indexed(
            &[[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0]],
            None,
            Some(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]),
            &[0, 1, 2],
        )
        .unwrap();
        let map = NormalMap::new(1, 1, vec![[218, 128, 218]]).unwrap();
        let mut instance = MeshInstance::new(
            &mesh,
            Mat4::scale(Vec3(-2.0, 1.0, 1.0)),
            Material::default(),
        );
        instance.normal_map = Some(&map);
        let mut builder = SceneBuilder::default();
        builder.begin(camera(), light(), 0.25, Vec3::ZERO);
        builder.submit(instance);
        let vertex = builder.vertices()[0];
        assert!(vertex.normal[0] < -0.4 && vertex.normal[2] > 0.8);
        assert_eq!(builder.vertices()[1].position, [-2.0, 1.0, 0.0]);
    }
}
