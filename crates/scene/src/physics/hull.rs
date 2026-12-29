//! Convex hulls and the face and edge data used by the contact generator.

use alloc::vec::Vec;
use core::f32::consts::PI;

use super::{shape::bounded, MassProperties};
use crate::{Mat3, Vec3};

/// Larger inputs are reduced to their extreme points.
pub const MAX_HULL_VERTICES: usize = 64;

/// Faces wind counter-clockwise seen from outside.
#[derive(Clone, Debug, Default)]
pub(crate) struct PolyData {
    pub vertices: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    /// `faces + 1` offsets into `indices`.
    pub face_start: Vec<u16>,
    pub indices: Vec<u16>,
    pub edges: Vec<[u16; 2]>,
    /// Unique edge directions.
    pub directions: Vec<Vec3>,
    pub center: Vec3,
}

impl PolyData {
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.normals.clear();
        self.face_start.clear();
        self.indices.clear();
        self.edges.clear();
        self.directions.clear();
    }

    pub fn face(&self, face: usize) -> &[u16] {
        &self.indices[usize::from(self.face_start[face])..usize::from(self.face_start[face + 1])]
    }

    pub fn push_face(&mut self, normal: Vec3, indices: &[u16]) {
        if self.face_start.is_empty() {
            self.face_start.push(0);
        }
        self.normals.push(normal);
        self.indices.extend_from_slice(indices);
        self.face_start.push(self.indices.len() as u16);
    }
}

/// An immutable convex polyhedron.
#[derive(Debug)]
pub struct Hull {
    pub(crate) data: PolyData,
    volume: f32,
    center: Vec3,
    /// Per unit density, about `center`.
    inertia: Mat3,
    inner_radius: f32,
    /// Radius about local Y for cylinders, which can roll.
    pub(super) roll_radius: Option<f32>,
}

impl Hull {
    /// Returns `None` for non-finite input or a cloud without volume.
    pub fn new(points: &[Vec3]) -> Option<Self> {
        if points.len() < 4 || points.iter().any(|&p| !bounded(p)) {
            return None;
        }
        let mut min = points[0];
        let mut max = points[0];
        for &p in points {
            min = min.min(p);
            max = max.max(p);
        }
        let extent = (max - min).length();
        let tolerance = extent * 2.0e-5 + 1.0e-7;
        let mut unique: Vec<Vec3> = Vec::new();
        if points.len() > 4096 {
            for p in extreme_points(points) {
                push_unique(&mut unique, p, tolerance);
            }
        } else {
            for &p in points {
                push_unique(&mut unique, p, tolerance);
                if unique.len() > MAX_HULL_VERTICES {
                    break;
                }
            }
        }
        if unique.len() > MAX_HULL_VERTICES {
            unique.clear();
            for p in extreme_points(points) {
                push_unique(&mut unique, p, tolerance);
                if unique.len() == MAX_HULL_VERTICES {
                    break;
                }
            }
        }
        Self::build(&unique, tolerance)
    }

    /// A sixteen-sided prism along local Y.
    pub fn cylinder(radius: f32, half_height: f32) -> Option<Self> {
        if !(radius > 0.0 && half_height > 0.0) {
            return None;
        }
        let points: Vec<Vec3> = (0..16)
            .flat_map(|side| {
                let angle = side as f32 / 16.0 * 2.0 * PI;
                let (x, z) = (radius * libm::cosf(angle), radius * libm::sinf(angle));
                [Vec3(x, -half_height, z), Vec3(x, half_height, z)]
            })
            .collect();
        Self::new(&points).map(|hull| Self {
            roll_radius: Some(radius),
            ..hull
        })
    }

    pub fn vertices(&self) -> &[Vec3] {
        &self.data.vertices
    }

    /// Vertex index pairs of the polygon edges.
    pub fn edges(&self) -> &[[u16; 2]] {
        &self.data.edges
    }

    pub fn face_count(&self) -> usize {
        self.data.normals.len()
    }

    pub(crate) fn inner_radius(&self) -> f32 {
        self.inner_radius
    }

    pub(crate) fn mass_properties(&self, density: f32) -> MassProperties {
        MassProperties {
            mass: self.volume * density,
            center: self.center,
            inertia: Mat3::from_cols(
                self.inertia.x * density,
                self.inertia.y * density,
                self.inertia.z * density,
            ),
        }
    }

    fn build(points: &[Vec3], tolerance: f32) -> Option<Self> {
        let count = points.len();
        let mut planes: Vec<(Vec3, f32)> = Vec::new();
        for i in 0..count {
            for j in i + 1..count {
                for k in j + 1..count {
                    let normal = (points[j] - points[i]).cross(points[k] - points[i]);
                    let length = normal.length();
                    if length <= tolerance * tolerance {
                        continue;
                    }
                    let normal = normal / length;
                    let offset = normal.dot(points[i]);
                    let (mut above, mut below) = (false, false);
                    for &p in points {
                        let distance = normal.dot(p) - offset;
                        above |= distance > tolerance;
                        below |= distance < -tolerance;
                        if above && below {
                            break;
                        }
                    }
                    if above == below {
                        // Either a supporting plane was not found or all points are flat.
                        continue;
                    }
                    let (normal, offset) = if above {
                        (-normal, -offset)
                    } else {
                        (normal, offset)
                    };
                    if !planes.iter().any(|(n, d)| {
                        n.dot(normal) > 0.9999 && (d - offset).abs() <= tolerance * 4.0
                    }) {
                        planes.push((normal, offset));
                    }
                }
            }
        }
        if planes.len() < 4 {
            return None;
        }

        let mut data = PolyData::default();
        let mut remap = [u16::MAX; MAX_HULL_VERTICES];
        for &(normal, offset) in &planes {
            let on: Vec<usize> = (0..count)
                .filter(|&i| (normal.dot(points[i]) - offset).abs() <= tolerance * 2.0)
                .collect();
            let polygon = convex_polygon(points, &on, normal, tolerance);
            if polygon.len() < 3 {
                continue;
            }
            let indices: Vec<u16> = polygon
                .iter()
                .map(|&i| {
                    if remap[i] == u16::MAX {
                        remap[i] = data.vertices.len() as u16;
                        data.vertices.push(points[i]);
                    }
                    remap[i]
                })
                .collect();
            data.push_face(normal, &indices);
        }
        if data.vertices.len() < 4 {
            return None;
        }
        for face in 0..data.normals.len() {
            let len = data.face(face).len();
            for corner in 0..len {
                let a = data.face(face)[corner];
                let b = data.face(face)[(corner + 1) % len];
                let edge = [a.min(b), a.max(b)];
                if !data.edges.contains(&edge) {
                    data.edges.push(edge);
                }
            }
        }
        for edge in 0..data.edges.len() {
            let [a, b] = data.edges[edge];
            let direction = (data.vertices[usize::from(b)] - data.vertices[usize::from(a)])
                .normalize_or(Vec3::X);
            if !data
                .directions
                .iter()
                .any(|d| d.dot(direction).abs() > 0.9999)
            {
                data.directions.push(direction);
            }
        }

        // Sum signed tetrahedra from an interior reference point.
        let reference =
            data.vertices.iter().fold(Vec3::ZERO, |sum, &v| sum + v) / data.vertices.len() as f32;
        let mut volume = 0.0;
        let mut weighted = Vec3::ZERO;
        let mut covariance = Mat3::ZERO;
        for face in 0..data.normals.len() {
            let polygon = data.face(face);
            let a = data.vertices[usize::from(polygon[0])] - reference;
            for pair in polygon[1..].windows(2) {
                let b = data.vertices[usize::from(pair[0])] - reference;
                let c = data.vertices[usize::from(pair[1])] - reference;
                let part = a.dot(b.cross(c)) / 6.0;
                let sum = a + b + c;
                volume += part;
                weighted += sum * (part * 0.25);
                let outer = Mat3::outer(a, a)
                    + Mat3::outer(b, b)
                    + Mat3::outer(c, c)
                    + Mat3::outer(sum, sum);
                let k = part / 20.0;
                covariance = covariance + Mat3::from_cols(outer.x * k, outer.y * k, outer.z * k);
            }
        }
        if !(volume.is_finite() && volume > tolerance * tolerance * tolerance) {
            return None;
        }
        let offset = weighted / volume;
        covariance = covariance - Mat3::outer(offset * volume, offset);
        let trace = covariance.x.0 + covariance.y.1 + covariance.z.2;
        let inertia = Mat3::diagonal(Vec3::ONE * trace) - covariance;
        let center = reference + offset;
        let mut inner_radius = f32::MAX;
        for face in 0..data.normals.len() {
            let v = data.vertices[usize::from(data.face(face)[0])];
            inner_radius = inner_radius.min(data.normals[face].dot(v - center));
        }
        data.center = center;
        Some(Self {
            data,
            volume,
            center,
            inertia,
            inner_radius: inner_radius.max(0.0),
            roll_radius: None,
        })
    }
}

fn push_unique(list: &mut Vec<Vec3>, point: Vec3, tolerance: f32) {
    if !list
        .iter()
        .any(|&q| (q - point).length() <= tolerance * 2.0)
    {
        list.push(point);
    }
}

/// Support points over evenly spread directions.
fn extreme_points(points: &[Vec3]) -> Vec<Vec3> {
    let mut directions = Vec::from([Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z]);
    directions.extend((0..96).map(|i| {
        let y = 1.0 - (i as f32 + 0.5) / 48.0;
        let radius = libm::sqrtf((1.0 - y * y).max(0.0));
        let angle = i as f32 * 2.399_963;
        Vec3(radius * libm::cosf(angle), y, radius * libm::sinf(angle))
    }));
    directions
        .into_iter()
        .map(|d| {
            *points
                .iter()
                .max_by(|a, b| a.dot(d).total_cmp(&b.dot(d)))
                .expect("nonempty cloud")
        })
        .collect()
}

/// Monotone chain in the face plane, counter-clockwise around `normal`.
fn convex_polygon(points: &[Vec3], on: &[usize], normal: Vec3, tolerance: f32) -> Vec<usize> {
    let Some(&first) = on.first() else {
        return Vec::new();
    };
    let helper = if normal.0.abs() < 0.7 {
        Vec3::X
    } else {
        Vec3::Y
    };
    let u = helper.cross(normal).normalize_or(Vec3::Z);
    let v = normal.cross(u);
    let mut flat: Vec<(f32, f32, usize)> = on
        .iter()
        .map(|&i| {
            let d = points[i] - points[first];
            (d.dot(u), d.dot(v), i)
        })
        .collect();
    flat.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let turn = |a: (f32, f32, usize), b: (f32, f32, usize), c: (f32, f32, usize)| {
        let (abx, aby) = (b.0 - a.0, b.1 - a.1);
        let length = libm::sqrtf(abx * abx + aby * aby);
        (abx * (c.1 - a.1) - aby * (c.0 - a.0)) / length.max(1.0e-20)
    };
    let chain = |iter: &mut dyn Iterator<Item = (f32, f32, usize)>| {
        let mut hull: Vec<(f32, f32, usize)> = Vec::new();
        for p in iter {
            while hull.len() >= 2
                && turn(hull[hull.len() - 2], hull[hull.len() - 1], p) <= tolerance
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
        hull
    };
    let mut lower = chain(&mut flat.iter().copied());
    lower.extend(chain(&mut flat.iter().rev().copied()));
    lower.into_iter().map(|p| p.2).collect()
}
