//! Decides which vertex runs each pass has to draw.
use alloc::vec::Vec;

use crate::{mesh::clip_distances, EngineScene, EngineVertex, Mat4};

/// Vertices tested as one unit. A multiple of three keeps triangles whole.
const CHUNK: usize = 384;

/// A run of whole triangles.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawRange {
    pub first: u32,
    pub count: u32,
}

/// Marks leading vertices that stay the same from frame to frame.
///
/// Renderers keep them on the GPU and upload only the rest. Change `key`
/// whenever any of those vertices change, or old geometry stays on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedVertices {
    pub key: u64,
    pub count: usize,
}

#[derive(Clone, Copy)]
struct Bounds {
    min: [f32; 3],
    max: [f32; 3],
}

impl Bounds {
    fn new(vertices: &[EngineVertex]) -> Self {
        let (mut min, mut max) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for vertex in vertices {
            for axis in 0..3 {
                let value = vertex.position[axis];
                min[axis] = if value < min[axis] { value } else { min[axis] };
                max[axis] = if value > max[axis] { value } else { max[axis] };
            }
        }
        Self { min, max }
    }

    /// True only if the whole box lies beyond one clip plane.
    fn outside(&self, matrix: Mat4) -> bool {
        let mut common = 0b11_1111;
        for corner in 0..8 {
            let [x, y, z] = core::array::from_fn(|axis| {
                if corner >> axis & 1 == 0 {
                    self.min[axis]
                } else {
                    self.max[axis]
                }
            });
            let clip = matrix.transform_homogeneous([x, y, z, 1.]);
            // Leave room for the GPU rounding the same product differently.
            let slack = -1e-4 * (1. + clip[3].abs());
            let mut mask = 0;
            for (plane, distance) in clip_distances(clip).into_iter().enumerate() {
                mask |= u32::from(distance < slack) << plane;
            }
            common &= mask;
        }
        common != 0
    }
}

/// Vertex runs that can reach the camera and the shadow map. Reuse one plan
/// between frames so that fixed vertices are measured only once.
#[derive(Default)]
pub struct DrawPlan {
    bounds: Vec<Bounds>,
    fixed: Option<FixedVertices>,
    view: Vec<DrawRange>,
    shadow: Vec<DrawRange>,
}

impl DrawPlan {
    pub fn update(
        &mut self,
        scene: &EngineScene,
        vertices: &[EngineVertex],
        fixed: Option<FixedVertices>,
    ) {
        let vertices = &vertices[..vertices.len().min(scene.vertex_count as usize)];
        let fixed = fixed.filter(|fixed| fixed.count <= vertices.len());
        let known = match fixed {
            Some(value) if self.fixed == fixed => value.count / CHUNK,
            _ => 0,
        };
        self.fixed = fixed;
        self.bounds.truncate(known);
        self.bounds
            .extend(vertices[known * CHUNK..].chunks(CHUNK).map(Bounds::new));

        let view = Mat4::from_cols_array(scene.view_projection);
        let light = Mat4::from_cols_array(scene.light_view_projection);
        self.view.clear();
        self.shadow.clear();
        for (index, bounds) in self.bounds.iter().enumerate() {
            let first = index * CHUNK;
            let count = CHUNK.min(vertices.len() - first);
            if !bounds.outside(view) {
                push(&mut self.view, first, count);
            }
            if scene.shadow_size > 0 && !bounds.outside(light) {
                push(&mut self.shadow, first, count);
            }
        }
    }

    /// Runs that may be visible to the camera, in submission order.
    pub fn view(&self) -> &[DrawRange] {
        &self.view
    }

    /// Runs that may cast a shadow, in submission order.
    pub fn shadow(&self) -> &[DrawRange] {
        &self.shadow
    }
}

fn push(ranges: &mut Vec<DrawRange>, first: usize, count: usize) {
    let (first, count) = (first as u32, count as u32);
    match ranges.last_mut() {
        Some(last) if last.first + last.count == first => last.count += count,
        _ => ranges.push(DrawRange { first, count }),
    }
}
