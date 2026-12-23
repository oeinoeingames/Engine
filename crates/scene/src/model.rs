//! Native, reusable scene assets. The host converts interchange formats once.
//! A model owns immutable geometry and clips. Each Animator keeps only its pose,
//! playback state and joint palettes, so a crowd can share a single Arc<Model>.
use crate::{Aabb, Mat4, Mesh, Quat, SkinWeights, Transform, Vec3};
use alloc::{string::String, sync::Arc, vec::Vec};
use serde::{Deserialize, Serialize};
mod player;
pub use player::{Animator, Repeat};
const MAGIC: &[u8; 8] = b"RLMODEL3";
const LEGACY_MAGIC: &[u8; 8] = b"RLMODEL2";
pub const MAX_MORPH_TARGETS: usize = 32;
const MAX_INDICES: usize = 300_000;
pub const MAX_BYTES: usize = 64 << 20;
type Result<T> = core::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize, Debug)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Part {
    pub name: String,
    pub node: usize,
    pub skin: Option<usize>,
    pub material: Material,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uv: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    /// Optional linear RGB multipliers, in vertex order.
    pub colors: Vec<[f32; 3]>,
    pub targets: Vec<MorphTarget>,
}

/// A Blender relative shape key in mesh space. Empty attributes mean zero deltas.
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct MorphTarget {
    pub weight: f32,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
}

// Version 2 encoded exactly the first ten Part fields. Keep old .rmodel and
// embedded packages readable without touching their backing files.
#[derive(Deserialize)]
struct LegacyPart {
    name: String,
    node: usize,
    skin: Option<usize>,
    material: Material,
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uv: Vec<[f32; 2]>,
    indices: Vec<u32>,
    joints: Vec<[u16; 4]>,
    weights: Vec<[f32; 4]>,
}
impl From<LegacyPart> for Part {
    fn from(p: LegacyPart) -> Self {
        Self {
            name: p.name,
            node: p.node,
            skin: p.skin,
            material: p.material,
            positions: p.positions,
            normals: p.normals,
            uv: p.uv,
            indices: p.indices,
            joints: p.joints,
            weights: p.weights,
            ..Self::default()
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Material {
    pub name: String,
    pub albedo: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub emission: [f32; 3],
    pub alpha_cutoff: f32,
    /// 0 constant, 1 repeat entire texture, 2/3 repeat/clamp atlas,
    /// 4/5 repeat/clamp atlas with normal XY and ambient visibility in B.
    pub mapped: u32,
    pub rect: [f32; 4],
}

impl Default for Material {
    fn default() -> Self {
        Self {
            name: "Default".into(),
            albedo: [1.; 3],
            roughness: 1.,
            metallic: 0.,
            emission: [0.; 3],
            alpha_cutoff: 0.,
            mapped: 0,
            rect: [0.; 4],
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Skin {
    pub name: String,
    pub joints: Vec<usize>,
    pub inverse_bind: Vec<[f32; 16]>,
}

impl Node {
    pub fn local(&self) -> Transform {
        let [x, y, z, w] = self.rotation;
        Transform {
            translation: self.translation.into(),
            rotation: Quat(x, y, z, w).normalized(),
            scale: self.scale.into(),
        }
    }
}
impl Default for Node {
    fn default() -> Self {
        Self {
            name: String::new(),
            parent: None,
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Property {
    Translation,
    Rotation,
    Scale,
    /// Each weight sample contains ceil(number of shape keys / 4) vectors.
    Weights,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Step,
    Linear,
    CubicSpline,
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Track {
    pub node: usize,
    pub property: Property,
    pub interpolation: Interpolation,
    pub times: Vec<f32>,
    /// xyzw for rotations, xyz0 for vectors. Cubic keys carry in/value/out triples.
    pub values: Vec<[f32; 4]>,
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Clip {
    pub name: String,
    pub tracks: Vec<Track>,
}
impl Clip {
    pub fn duration(&self) -> f32 {
        self.tracks
            .iter()
            .filter_map(|track| track.times.last().copied())
            .fold(0., f32::max)
    }
}
#[derive(Serialize, Deserialize, Default, Debug)]
pub struct ModelData {
    pub nodes: Vec<Node>,
    pub parts: Vec<Part>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
}
fn invalid(values: &[f32]) -> bool {
    values.iter().any(|x| !x.is_finite())
}
fn rotation_ok(q: [f32; 4]) -> bool {
    let magnitude = q.iter().map(|x| x * x).sum::<f32>();
    magnitude.is_finite() && magnitude > 1e-12
}
impl ModelData {
    pub fn validate(&self) -> Result<()> {
        let nodes = self.nodes.len();
        if !(1..=10000).contains(&nodes)
            || !(1..=4096).contains(&self.parts.len())
            || self.skins.len() > 4096
            || self.clips.len() > 4096
        {
            return Err("model counts out of range");
        }
        for (i, node) in self.nodes.iter().enumerate() {
            if node.parent.is_some_and(|p| p >= i)
                || invalid(&node.translation)
                || invalid(&node.scale)
                || !rotation_ok(node.rotation)
            {
                return Err("invalid transform or non parent-first node");
            }
        }
        for skin in &self.skins {
            if !(1..=65536).contains(&skin.joints.len())
                || skin.inverse_bind.len() != skin.joints.len()
                || skin.joints.iter().any(|&i| i >= nodes)
                || skin.inverse_bind.iter().any(|m| invalid(m))
            {
                return Err("invalid joint or inverse bind matrix");
            }
        }
        let mut indices = 0;
        let mut vertices = 0;
        let mut shapes: Vec<Option<&[MorphTarget]>> = alloc::vec![None;nodes];
        for part in &self.parts {
            let n = part.positions.len();
            indices += part.indices.len();
            vertices += n;
            if n == 0
                || part.node >= nodes
                || part.indices.is_empty()
                || indices > MAX_INDICES
                || vertices > 1_000_000
                || !part.indices.len().is_multiple_of(3)
                || part.indices.iter().any(|&i| i as usize >= n)
                || part.normals.len() != n
                || part.uv.len() != n
                || part
                    .positions
                    .iter()
                    .chain(&part.normals)
                    .any(|p| invalid(p))
                || part.uv.iter().any(|uv| invalid(uv))
            {
                return Err("invalid model geometry or attributes");
            }
            if (!part.colors.is_empty() && part.colors.len() != n)
                || part
                    .colors
                    .iter()
                    .flatten()
                    .any(|v| !(0.0..=1.0).contains(v))
                || part.targets.len() > MAX_MORPH_TARGETS
                || part.targets.iter().any(|shape| {
                    !shape.weight.is_finite()
                        || [&shape.positions, &shape.normals].into_iter().any(|delta| {
                            !delta.is_empty()
                                && (delta.len() != n || delta.iter().any(|d| invalid(d)))
                        })
                })
            {
                return Err("invalid vertex colors or shape key deltas");
            }
            let previous = shapes[part.node].get_or_insert(&part.targets);
            if previous.len() != part.targets.len()
                || previous
                    .iter()
                    .zip(&part.targets)
                    .any(|(a, b)| a.weight != b.weight)
            {
                return Err("inconsistent shape keys on one node");
            }
            let mat = &part.material;
            if invalid(&mat.albedo)
                || invalid(&mat.emission)
                || invalid(&mat.rect)
                || [mat.roughness, mat.metallic, mat.alpha_cutoff]
                    .iter()
                    .any(|f| !(0.0..=1.0).contains(f))
                || mat.mapped > 5
                || (mat.mapped >= 2
                    && (0..2).any(|k| {
                        mat.rect[k] < 0.0
                            || mat.rect[k + 2] <= 0.0
                            || mat.rect[k] + mat.rect[k + 2] > 1.00001
                    }))
            {
                return Err("invalid material or atlas coordinates");
            }
            if let Some(s) = part.skin {
                let count = self
                    .skins
                    .get(s)
                    .ok_or("invalid skin reference")?
                    .joints
                    .len();
                if part.joints.len() != n || part.weights.len() != n {
                    return Err("invalid skin buffer size");
                }
                for (joints, weights) in part.joints.iter().zip(&part.weights) {
                    if invalid(weights)
                        || !weights.iter().any(|w| *w > 0.)
                        || joints.iter().zip(weights).any(|(&joint, &weight)| {
                            weight < 0. || (weight > 0. && joint as usize >= count)
                        })
                    {
                        return Err("invalid skin weights or joint reference");
                    }
                }
            } else if !part.joints.is_empty() || !part.weights.is_empty() {
                return Err("skin data without a skin");
            }
        }
        for clip in &self.clips {
            if clip.tracks.is_empty() || clip.tracks.len() > 3 * nodes {
                return Err("invalid animation track count");
            }
            let mut seen = alloc::vec![0u8;nodes];
            for track in &clip.tracks {
                let step = if track.interpolation == Interpolation::CubicSpline {
                    3
                } else {
                    1
                };
                let groups = if track.property == Property::Weights {
                    shapes
                        .get(track.node)
                        .copied()
                        .flatten()
                        .map_or(0, |targets| targets.len().div_ceil(4))
                } else {
                    1
                };
                let bit = 1u8 << (track.property as u8);
                if track.node >= nodes
                    || groups == 0
                    || seen[track.node] & bit != 0
                    || track.times.is_empty()
                    || track.times.len() * step * groups != track.values.len()
                    || invalid(&track.times)
                    || track.times[0] < 0.
                    || track.times.windows(2).any(|pair| pair[0] >= pair[1])
                    || track.values.iter().any(|v| invalid(v))
                    || (track.property == Property::Rotation
                        && track
                            .values
                            .iter()
                            .skip(step / 2)
                            .step_by(step)
                            .any(|&q| !rotation_ok(q)))
                {
                    return Err("invalid animation target, timestamps or keyframes");
                }
                seen[track.node] |= bit;
            }
        }
        Ok(())
    }
    /// Versioned cooked format shared by the host, headless renderer and Switch.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let count = self
            .parts
            .iter()
            .map(|p| p.indices.len() as u32)
            .sum::<u32>();
        use postcard::ser_flavors::{AllocVec, Flavor};
        let mut storage = AllocVec::new();
        storage
            .try_extend(MAGIC)
            .and_then(|_| storage.try_extend(&count.to_le_bytes()))
            .map_err(|_| "cannot encode header")?;
        let bytes =
            postcard::serialize_with_flavor(self, storage).map_err(|_| "cannot encode model")?;
        if bytes.len() > MAX_BYTES {
            return Err("model exceeds package limit");
        }
        Ok(bytes)
    }
}

struct Draw {
    name: String,
    node: usize,
    skin: Option<usize>,
    material: Material,
    mesh: Mesh,
}
pub struct Model {
    nodes: Vec<Node>,
    parts: Vec<Draw>,
    skins: Vec<Skin>,
    clips: Vec<Clip>,
    bounds: Aabb,
    weight_offsets: Vec<usize>,
    rest_weights: Vec<f32>,
}
impl Model {
    pub fn is_encoded(bytes: &[u8]) -> bool {
        bytes.starts_with(MAGIC) || bytes.starts_with(LEGACY_MAGIC)
    }
    /// Per-frame world expansion count for preflight memory budgeting.
    pub fn expanded_vertices(bytes: &[u8]) -> Result<usize> {
        if !Self::is_encoded(bytes) || bytes.len() > MAX_BYTES {
            return Err("invalid model header");
        }
        let count = u32::from_le_bytes(
            bytes
                .get(8..12)
                .ok_or("truncated model header")?
                .try_into()
                .unwrap(),
        ) as usize;
        if count == 0 || count > MAX_INDICES || !count.is_multiple_of(3) {
            return Err("invalid model index count");
        }
        Ok(count)
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let count = Self::expanded_vertices(bytes)?;
        let (data, tail) = if bytes.starts_with(LEGACY_MAGIC) {
            type LegacyData = (Vec<Node>, Vec<LegacyPart>, Vec<Skin>, Vec<Clip>);
            let ((nodes, parts, skins, clips), rest) =
                postcard::take_from_bytes::<LegacyData>(&bytes[12..])
                    .map_err(|_| "invalid version 2 model payload")?;
            (
                ModelData {
                    nodes,
                    parts: parts.into_iter().map(Part::from).collect(),
                    skins,
                    clips,
                },
                rest,
            )
        } else {
            postcard::take_from_bytes::<ModelData>(&bytes[12..])
                .map_err(|_| "invalid model payload")?
        };
        if !tail.is_empty() || data.parts.iter().map(|p| p.indices.len()).sum::<usize>() != count {
            return Err("model payload length or index count mismatch");
        }
        Self::from_data(data)
    }
    pub fn from_data(data: ModelData) -> Result<Self> {
        data.validate()?;
        let mut bind = Vec::with_capacity(data.nodes.len());
        for node in &data.nodes {
            let mat = node.parent.map_or(Mat4::IDENTITY, |i| bind[i]) * node.local().matrix();
            if invalid(&mat.to_cols_array()) {
                return Err("model bind matrix overflow");
            }
            bind.push(mat);
        }
        let mut bounds: Option<Aabb> = None;
        let mut parts = Vec::with_capacity(data.parts.len());
        let mut weight_offsets = Vec::new();
        let mut rest_weights = Vec::new();
        if data.parts.iter().any(|p| !p.targets.is_empty()) {
            weight_offsets.resize(data.nodes.len() + 1, 0);
            for p in &data.parts {
                weight_offsets[p.node + 1] = p.targets.len();
            }
            for i in 1..weight_offsets.len() {
                weight_offsets[i] += weight_offsets[i - 1];
            }
            rest_weights.resize(weight_offsets[data.nodes.len()], 0.);
        }
        for part in data.parts {
            let mut mesh = Mesh::from_indexed(
                &part.positions,
                Some(&part.normals),
                Some(&part.uv),
                &part.indices,
            )
            .map_err(|_| "invalid mesh")?;
            mesh.set_colors(part.colors)
                .map_err(|_| "invalid vertex colors")?;
            for (i, t) in part.targets.iter().enumerate() {
                rest_weights[weight_offsets[part.node] + i] = t.weight;
            }
            mesh.set_targets(part.targets);
            let weights = if weight_offsets.is_empty() {
                &[][..]
            } else {
                &rest_weights[weight_offsets[part.node]..weight_offsets[part.node + 1]]
            };
            let b = if let Some(index) = part.skin {
                let skin = &data.skins[index];
                let palette: Vec<_> = skin
                    .joints
                    .iter()
                    .zip(&skin.inverse_bind)
                    .map(|(&j, &b)| bind[j] * Mat4::from_cols_array(b))
                    .collect();
                let skin_weights: Vec<_> = part
                    .joints
                    .into_iter()
                    .zip(part.weights)
                    .map(|(joints, weights)| SkinWeights { joints, weights })
                    .collect();
                mesh.set_skin(Some(skin_weights))
                    .map_err(|_| "invalid skin")?;
                Aabb::from_points(mesh.posed_positions(Mat4::IDENTITY, Some(&palette), weights))
                    .ok_or("empty skin")?
            } else {
                Aabb::from_points(mesh.posed_positions(bind[part.node], None, weights))
                    .ok_or("empty mesh")?
            };
            if !b.min.is_finite() || !b.max.is_finite() {
                return Err("nonfinite model bounds");
            }
            bounds =
                Some(bounds.map_or(b, |old| Aabb::new(old.min.min(b.min), old.max.max(b.max))));
            parts.push(Draw {
                name: part.name,
                node: part.node,
                skin: part.skin,
                material: part.material,
                mesh,
            });
        }
        Ok(Self {
            nodes: data.nodes,
            parts,
            skins: data.skins,
            clips: data.clips,
            weight_offsets,
            rest_weights,
            bounds: bounds.ok_or("missing model geometry")?,
        })
    }
    fn weight_range(&self, node: usize) -> core::ops::Range<usize> {
        if self.weight_offsets.is_empty() || node >= self.nodes.len() {
            0..0
        } else {
            self.weight_offsets[node]..self.weight_offsets[node + 1]
        }
    }
    pub fn rest_weights(&self, node: usize) -> &[f32] {
        &self.rest_weights[self.weight_range(node)]
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
    pub fn fit(&self, extent: f32) -> Mat4 {
        let s = self.bounds.size();
        Mat4::scale(Vec3::ONE * (extent / s.0.max(s.1).max(s.2).max(1e-6)))
            * Mat4::translation(-self.bounds.center())
    }
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }
    pub fn skins(&self) -> &[Skin] {
        &self.skins
    }
    pub fn parts(&self) -> impl ExactSizeIterator<Item = (&str, usize, &Material, &Mesh)> {
        self.parts
            .iter()
            .map(|p| (p.name.as_str(), p.node, &p.material, &p.mesh))
    }
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|p| p.mesh.triangle_count()).sum()
    }
    pub fn uses_atlas(&self) -> bool {
        self.parts.iter().any(|p| p.material.mapped != 0)
    }
    pub fn instantiate(self: &Arc<Self>) -> Animator {
        Animator::new(self.clone())
    }
    pub fn into_player(self) -> Animator {
        Animator::new(Arc::new(self))
    }
    pub fn resident_bytes(&self) -> usize {
        fn bytes<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        bytes(&self.parts)
            + bytes(&self.rest_weights)
            + bytes(&self.weight_offsets)
            + bytes(&self.nodes)
            + bytes(&self.skins)
            + bytes(&self.clips)
            + self
                .parts
                .iter()
                .map(|p| p.mesh.resident_bytes() + p.name.capacity() + p.material.name.capacity())
                .sum::<usize>()
            + self.nodes.iter().map(|n| n.name.capacity()).sum::<usize>()
            + self
                .skins
                .iter()
                .map(|s| s.name.capacity() + bytes(&s.joints) + bytes(&s.inverse_bind))
                .sum::<usize>()
            + self
                .clips
                .iter()
                .map(|c| {
                    c.name.capacity()
                        + bytes(&c.tracks)
                        + c.tracks
                            .iter()
                            .map(|t| bytes(&t.times) + bytes(&t.values))
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
}
#[cfg(test)]
mod tests;
