//! Static triangle soups with a bounding hierarchy, and regular height fields.

use alloc::{collections::BTreeMap, vec::Vec};

use super::{shape::bounded, tree, Aabb};
use crate::Vec3;

/// Receives a triangle index, its corners and a mask of its convex edges.
/// Bit `i` covers the edge from corner `i` to corner `i + 1`.
pub(crate) type TriangleSink<'a> = dyn FnMut(u32, [Vec3; 3], u8) + 'a;

#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Aabb,
    /// Leaves hold `count` entries of `order` starting at `first`. Inner nodes
    /// have `count == 0` and children at `first` and `first + 1`.
    first: u32,
    count: u32,
}

/// A triangle on the way of a segment. Returns the fraction beyond which
/// nothing more is needed.
pub(crate) type SegmentSink<'a> = dyn FnMut(u32, [Vec3; 3]) -> f32 + 'a;

/// Counter-clockwise triangles collide on their front side.
#[derive(Debug)]
pub struct TriMesh {
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    active: Vec<u8>,
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl TriMesh {
    /// Returns `None` for bad indices, non-finite vertices or only degenerate faces.
    pub fn new(vertices: &[Vec3], indices: &[u32]) -> Option<Self> {
        if !indices.len().is_multiple_of(3)
            || vertices.iter().any(|&v| !bounded(v))
            || indices.iter().any(|&i| i as usize >= vertices.len())
        {
            return None;
        }
        // Weld equal positions so seams between parts still share edges.
        let mut weld = BTreeMap::new();
        let welded: Vec<u32> = vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let key = v.to_array().map(|c| (c + 0.0).to_bits());
                *weld.entry(key).or_insert(i as u32)
            })
            .collect();
        let triangles: Vec<[u32; 3]> = indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(|i| welded[i as usize]))
            .filter(|t| {
                let [a, b, c] = t.map(|i| vertices[i as usize]);
                let area = (b - a).cross(c - a).length();
                area.is_finite() && area > 1.0e-10
            })
            .collect();
        if triangles.is_empty() {
            return None;
        }
        let mut neighbours: BTreeMap<(u32, u32), Vec<(u32, u32)>> = BTreeMap::new();
        for (t, tri) in triangles.iter().enumerate() {
            for edge in 0..3 {
                let (a, b) = (tri[edge], tri[(edge + 1) % 3]);
                neighbours
                    .entry((a.min(b), a.max(b)))
                    .or_default()
                    .push((t as u32, tri[(edge + 2) % 3]));
            }
        }
        let active = triangles
            .iter()
            .enumerate()
            .map(|(t, tri)| {
                let corners = tri.map(|i| vertices[i as usize]);
                (0..3).fold(0u8, |mask, edge| {
                    let (a, b) = (tri[edge], tri[(edge + 1) % 3]);
                    let shared = &neighbours[&(a.min(b), a.max(b))];
                    let mut others = shared.iter().filter(|(other, _)| *other != t as u32);
                    let convex = match others.next() {
                        None => true,
                        Some(&(_, apex)) => folds_away(corners, vertices[apex as usize]),
                    };
                    mask | (u8::from(convex) << edge)
                })
            })
            .collect();
        let mut mesh = Self {
            vertices: vertices.to_vec(),
            order: (0..triangles.len() as u32).collect(),
            triangles,
            active,
            nodes: Vec::new(),
        };
        mesh.build();
        Some(mesh)
    }

    /// Collision geometry from a render mesh.
    pub fn from_mesh(mesh: &crate::Mesh) -> Option<Self> {
        let vertices: Vec<Vec3> = mesh.positions().collect();
        Self::new(&vertices, mesh.indices())
    }

    pub fn bounds(&self) -> Aabb {
        self.nodes[0].bounds
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    pub(crate) fn triangle(&self, index: u32) -> [Vec3; 3] {
        self.triangles[index as usize].map(|i| self.vertices[i as usize])
    }

    fn bounds_of(&self, triangles: &[u32]) -> Aabb {
        Aabb::from_points(triangles.iter().flat_map(|&t| self.triangle(t))).expect("triangles")
    }

    fn build(&mut self) {
        let mut order = core::mem::take(&mut self.order);
        self.nodes.push(Node {
            bounds: self.bounds_of(&order),
            first: 0,
            count: order.len() as u32,
        });
        let mut pending = Vec::from([0usize]);
        while let Some(index) = pending.pop() {
            let Node {
                bounds,
                first,
                count,
            } = self.nodes[index];
            if count <= 4 {
                continue;
            }
            let size = bounds.size();
            let axis = if size.0 >= size.1 && size.0 >= size.2 {
                0
            } else if size.1 >= size.2 {
                1
            } else {
                2
            };
            let range = first as usize..(first + count) as usize;
            order[range.clone()].sort_by(|&a, &b| {
                let center = |t| {
                    let [p, q, r] = self.triangle(t);
                    (p + q + r).component(axis)
                };
                center(a).total_cmp(&center(b)).then(a.cmp(&b))
            });
            let half = count / 2;
            let child = self.nodes.len() as u32;
            for (start, len) in [(first, half), (first + half, count - half)] {
                let slice = &order[start as usize..(start + len) as usize];
                self.nodes.push(Node {
                    bounds: self.bounds_of(slice),
                    first: start,
                    count: len,
                });
            }
            self.nodes[index].first = child;
            self.nodes[index].count = 0;
            pending.extend([child as usize, child as usize + 1]);
        }
        self.order = order;
    }

    /// Triangles that a box of half size `half` moving along `from + delta * t`
    /// can reach before `limit`, nearer nodes first. The sink returns the new
    /// limit.
    pub(crate) fn for_segment(
        &self,
        (from, delta, half): (Vec3, Vec3, Vec3),
        mut limit: f32,
        sink: &mut SegmentSink<'_>,
    ) {
        let at = |bounds: Aabb, limit| tree::entry(bounds.expanded(half), from, delta, limit);
        let Some(root) = at(self.nodes[0].bounds, limit) else {
            return;
        };
        // Each node is kept with where the segment enters it.
        let mut stack = [(0u32, 0.0f32); 64];
        stack[0] = (0, root);
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let (index, enter) = stack[top];
            if enter > limit {
                continue;
            }
            let node = self.nodes[index as usize];
            if node.count == 0 {
                let [a, b] = [node.first, node.first + 1];
                let near = at(self.nodes[a as usize].bounds, limit).map(|t| (a, t));
                let far = at(self.nodes[b as usize].bounds, limit).map(|t| (b, t));
                let (first, second) = match (near, far) {
                    (Some(x), Some(y)) if y.1 < x.1 => (Some(y), Some(x)),
                    other => other,
                };
                for child in [second, first].into_iter().flatten() {
                    stack[top] = child;
                    top += 1;
                }
                continue;
            }
            for &t in &self.order[node.first as usize..(node.first + node.count) as usize] {
                let corners = self.triangle(t);
                let bounds = Aabb::from_points(corners).expect("three corners");
                if at(bounds, limit).is_some() {
                    limit = limit.min(sink(t, corners));
                }
            }
        }
    }

    pub(crate) fn for_triangles(&self, area: Aabb, sink: &mut TriangleSink<'_>) {
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let node = self.nodes[stack[top] as usize];
            if !node.bounds.overlaps(area) {
                continue;
            }
            if node.count == 0 {
                stack[top] = node.first + 1;
                stack[top + 1] = node.first;
                top += 2;
                continue;
            }
            for &t in &self.order[node.first as usize..(node.first + node.count) as usize] {
                let corners = self.triangle(t);
                let bounds = Aabb::from_points(corners).expect("three corners");
                if bounds.overlaps(area) {
                    sink(t, corners, self.active[t as usize]);
                }
            }
        }
    }
}

/// Whether the neighbouring apex lies behind the face, making a convex ridge.
fn folds_away([a, b, c]: [Vec3; 3], apex: Vec3) -> bool {
    let normal = (b - a).cross(c - a).normalize_or(Vec3::Y);
    let reach = (apex - a).length();
    normal.dot(apex - a) < -0.02 * reach
}

/// Heights sampled on a regular XZ grid centered on the local origin. Each cell
/// is two triangles facing +Y.
#[derive(Debug)]
pub struct HeightField {
    columns: usize,
    rows: usize,
    spacing_x: f32,
    spacing_z: f32,
    heights: Vec<f32>,
    bounds: Aabb,
}

impl HeightField {
    /// `heights` is row major with `columns` samples along X and `rows` along Z.
    pub fn new(
        columns: usize,
        rows: usize,
        spacing_x: f32,
        spacing_z: f32,
        heights: Vec<f32>,
    ) -> Option<Self> {
        if columns < 2
            || rows < 2
            || columns.checked_mul(rows) != Some(heights.len())
            || !(spacing_x > 0.0 && spacing_z > 0.0)
            || heights.iter().any(|h| !h.is_finite())
        {
            return None;
        }
        let half_x = (columns - 1) as f32 * spacing_x * 0.5;
        let half_z = (rows - 1) as f32 * spacing_z * 0.5;
        let low = heights.iter().copied().fold(f32::MAX, f32::min);
        let high = heights.iter().copied().fold(f32::MIN, f32::max);
        let bounds = Aabb {
            min: Vec3(-half_x, low, -half_z),
            max: Vec3(half_x, high, half_z),
        };
        (bounded(bounds.min) && bounded(bounds.max)).then_some(Self {
            columns,
            rows,
            spacing_x,
            spacing_z,
            heights,
            bounds,
        })
    }

    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    pub fn triangle_count(&self) -> usize {
        (self.columns - 1) * (self.rows - 1) * 2
    }

    fn point(&self, i: usize, j: usize) -> Vec3 {
        Vec3(
            self.bounds.min.0 + i as f32 * self.spacing_x,
            self.heights[j * self.columns + i],
            self.bounds.min.2 + j as f32 * self.spacing_z,
        )
    }

    pub(crate) fn triangle(&self, index: u32) -> [Vec3; 3] {
        let cell = index as usize / 2;
        let (i, j) = (cell % (self.columns - 1), cell / (self.columns - 1));
        if index.is_multiple_of(2) {
            [self.point(i, j), self.point(i, j + 1), self.point(i + 1, j)]
        } else {
            [
                self.point(i + 1, j),
                self.point(i, j + 1),
                self.point(i + 1, j + 1),
            ]
        }
    }

    fn active_edges(&self, index: u32) -> u8 {
        let across = self.columns - 1;
        let cell = index as usize / 2;
        let (i, j) = (cell % across, cell / across);
        // Neighbour triangle and the corner of it that is off the shared edge.
        let neighbours: [Option<(usize, usize)>; 3] = if index.is_multiple_of(2) {
            [
                (i > 0).then(|| ((cell - 1) * 2 + 1, 1)),
                Some((cell * 2 + 1, 2)),
                (j > 0).then(|| ((cell - across) * 2 + 1, 0)),
            ]
        } else {
            [
                Some((cell * 2, 0)),
                (j + 2 < self.rows).then(|| ((cell + across) * 2, 1)),
                (i + 1 < across).then(|| ((cell + 1) * 2, 1)),
            ]
        };
        let corners = self.triangle(index);
        neighbours
            .iter()
            .enumerate()
            .fold(0, |mask, (edge, neighbour)| {
                let convex = neighbour.is_none_or(|(other, apex)| {
                    folds_away(corners, self.triangle(other as u32)[apex])
                });
                mask | (u8::from(convex) << edge)
            })
    }

    /// As [`TriMesh::for_segment`]: one row of cells at a time along the axis
    /// the segment crosses most, in the direction of travel.
    pub(crate) fn for_segment(
        &self,
        (from, delta, half): (Vec3, Vec3, Vec3),
        mut limit: f32,
        sink: &mut SegmentSink<'_>,
    ) {
        if tree::entry(self.bounds.expanded(half), from, delta, limit).is_none() {
            return;
        }
        let spacing = [self.spacing_x, 0.0, self.spacing_z];
        let samples = [self.columns, 0, self.rows];
        let major = if libm::fabsf(delta.0) / self.spacing_x >= libm::fabsf(delta.2) / self.spacing_z
        {
            0
        } else {
            2
        };
        let minor = 2 - major;
        // The cells that `low..=high` along an axis touches.
        let cells = |axis: usize, low: f32, high: f32| {
            let last = (samples[axis] - 2) as f32;
            let cell = |v: f32| {
                libm::floorf((v - self.bounds.min.component(axis)) / spacing[axis]).clamp(0.0, last)
                    as usize
            };
            (cell(low), cell(high))
        };
        let (start, step) = (from.component(major), delta.component(major));
        let reach = half.component(major);
        let end = start + step * limit;
        let (first, last) = cells(major, start.min(end) - reach, start.max(end) + reach);
        for n in 0..=last - first {
            let slab = if step < 0.0 { last - n } else { first + n };
            let low = self.bounds.min.component(major) + slab as f32 * spacing[major];
            let (low, high) = (low - reach, low + spacing[major] + reach);
            let (enter, exit) = if step == 0.0 {
                (0.0, limit)
            } else {
                let (a, b) = ((low - start) / step, (high - start) / step);
                (a.min(b).max(0.0), a.max(b).min(limit))
            };
            if enter > limit {
                break;
            }
            if enter > exit {
                continue;
            }
            let a = from.component(minor) + delta.component(minor) * enter;
            let b = from.component(minor) + delta.component(minor) * exit;
            let side = half.component(minor);
            let (near, far) = cells(minor, a.min(b) - side, a.max(b) + side);
            for m in near..=far {
                let (i, j) = if major == 0 { (slab, m) } else { (m, slab) };
                for half_cell in 0..2 {
                    let index = ((j * (self.columns - 1) + i) * 2 + half_cell) as u32;
                    let corners = self.triangle(index);
                    let bounds = Aabb::from_points(corners).expect("three corners");
                    if tree::entry(bounds.expanded(half), from, delta, limit).is_some() {
                        limit = limit.min(sink(index, corners));
                    }
                }
            }
        }
    }

    pub(crate) fn for_triangles(&self, area: Aabb, sink: &mut TriangleSink<'_>) {
        if !self.bounds.overlaps(area) {
            return;
        }
        let cell = |value: f32, origin: f32, spacing: f32, count: usize| {
            libm::floorf((value - origin) / spacing).clamp(0.0, (count - 2) as f32) as usize
        };
        let i0 = cell(area.min.0, self.bounds.min.0, self.spacing_x, self.columns);
        let i1 = cell(area.max.0, self.bounds.min.0, self.spacing_x, self.columns);
        let j0 = cell(area.min.2, self.bounds.min.2, self.spacing_z, self.rows);
        let j1 = cell(area.max.2, self.bounds.min.2, self.spacing_z, self.rows);
        for j in j0..=j1 {
            for i in i0..=i1 {
                for half in 0..2 {
                    let index = ((j * (self.columns - 1) + i) * 2 + half) as u32;
                    let corners = self.triangle(index);
                    let bounds = Aabb::from_points(corners).expect("three corners");
                    if bounds.overlaps(area) {
                        sink(index, corners, self.active_edges(index));
                    }
                }
            }
        }
    }
}
