//! Contact manifolds between shape pairs. Normals point from A to B.

mod polytope;

use polytope::{
    boxes_apart, face_axis, poly_poly, poly_triangle, polytope, project, triangle_polytope,
    unit_cross,
};

use alloc::vec::Vec;

use super::{gjk, hull::PolyData, Aabb, Pose, Shape};
use crate::{Mat3, Vec3};

const MAX_CLIP: usize = 72;
/// Separation advantage another axis needs over the preferred face.
const AXIS_BIAS: f32 = 0.002;
/// Box faces overlapping by less than this do not touch.
const GRAZE: f32 = 0.004;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Point {
    pub position: Vec3,
    pub separation: f32,
    /// Stable feature identifier for warm starting.
    pub id: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Manifold {
    /// Triangle index for mesh contacts, otherwise zero.
    pub sub: u32,
    pub normal: Vec3,
    pub points: [Point; 4],
    pub count: usize,
}

impl Manifold {
    pub fn points(&self) -> &[Point] {
        &self.points[..self.count]
    }

    pub fn deepest(&self) -> Point {
        *self
            .points()
            .iter()
            .min_by(|a, b| a.separation.total_cmp(&b.separation))
            .expect("manifolds have points")
    }

    fn single(normal: Vec3, position: Vec3, separation: f32, id: u32) -> Self {
        let mut points = [Point::default(); 4];
        points[0] = Point {
            position,
            separation,
            id,
        };
        Self {
            sub: 0,
            normal,
            points,
            count: 1,
        }
    }

    /// Keeps the deepest point and the three spanning the most area.
    fn reduced(normal: Vec3, candidates: &[Point]) -> Option<Self> {
        if candidates.is_empty() {
            return None;
        }
        let mut result = Self {
            sub: 0,
            normal,
            points: [Point::default(); 4],
            count: 0,
        };
        if candidates.len() <= 4 {
            result.points[..candidates.len()].copy_from_slice(candidates);
            result.count = candidates.len();
            return Some(result);
        }
        let pick = |score: &dyn Fn(Vec3) -> f32| {
            let mut best = candidates[0];
            let mut value = score(best.position);
            for &c in &candidates[1..] {
                let s = score(c.position);
                if s > value {
                    value = s;
                    best = c;
                }
            }
            (best, value)
        };
        let mut first = candidates[0];
        for &c in &candidates[1..] {
            if c.separation < first.separation - 1.0e-5 {
                first = c;
            }
        }
        let a = first.position;
        let (second, _) = pick(&|p| (p - a).dot(p - a));
        let b = second.position;
        let area = |p: Vec3| (a - p).cross(b - p).dot(normal);
        let (third, positive) = pick(&area);
        let (fourth, negative) = pick(&|p| -area(p));
        for (point, wanted) in [
            (first, true),
            (second, true),
            (third, positive > 1.0e-8),
            (fourth, negative > 1.0e-8),
        ] {
            if wanted {
                result.points[result.count] = point;
                result.count += 1;
            }
        }
        Some(result)
    }
}

/// Reusable buffers so steady state collision does not allocate.
#[derive(Default)]
pub(crate) struct Scratch {
    a: PolyData,
    b: PolyData,
    triangle: PolyData,
}

#[derive(Clone, Copy)]
struct Round {
    ends: [Vec3; 2],
    radius: f32,
}

impl Round {
    fn of(shape: &Shape, pose: Pose) -> Option<Self> {
        match shape {
            Shape::Sphere { radius } => Some(Self {
                ends: [pose.position; 2],
                radius: *radius,
            }),
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let axis = pose.rotation.rotate(Vec3::Y * *half_height);
                Some(Self {
                    ends: [pose.position - axis, pose.position + axis],
                    radius: *radius,
                })
            }
            _ => None,
        }
    }

    fn core(&self) -> &[Vec3] {
        if self.ends[0] == self.ends[1] {
            &self.ends[..1]
        } else {
            &self.ends
        }
    }
}

fn segment_points(p0: Vec3, p1: Vec3, q0: Vec3, q1: Vec3) -> (Vec3, Vec3) {
    let d1 = p1 - p0;
    let d2 = q1 - q0;
    let r = p0 - q0;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);
    let unit = |v: f32| v.clamp(0.0, 1.0);
    let (s, t) = if a <= 1.0e-12 && e <= 1.0e-12 {
        (0.0, 0.0)
    } else if a <= 1.0e-12 {
        (0.0, unit(f / e))
    } else {
        let c = d1.dot(r);
        if e <= 1.0e-12 {
            (unit(-c / a), 0.0)
        } else {
            let b = d1.dot(d2);
            let denominator = a * e - b * b;
            let mut s = if denominator > 1.0e-6 * a * e {
                unit((b * f - c * e) / denominator)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = unit(-c / a);
            } else if t > 1.0 {
                t = 1.0;
                s = unit((b - c) / a);
            }
            (s, t)
        }
    };
    (p0 + d1 * s, q0 + d2 * t)
}

fn any_perpendicular(v: Vec3) -> Vec3 {
    let side = if v.0.abs() < 0.6 * v.length() {
        Vec3::X
    } else {
        Vec3::Y
    };
    v.cross(side).normalize_or(Vec3::Y)
}

fn round_round(a: Round, b: Round, margin: f32) -> Option<Manifold> {
    let (pa, pb) = segment_points(a.ends[0], a.ends[1], b.ends[0], b.ends[1]);
    let radii = a.radius + b.radius;
    let delta = pb - pa;
    let distance = delta.length();
    if distance - radii > margin {
        return None;
    }
    let axis_a = a.ends[1] - a.ends[0];
    let axis_b = b.ends[1] - b.ends[0];
    let normal = if distance > 1.0e-6 {
        delta / distance
    } else if axis_a.cross(axis_b).length() > 1.0e-6 {
        axis_a.cross(axis_b).normalize_or(Vec3::Y)
    } else if axis_a.length() > 1.0e-6 {
        any_perpendicular(axis_a)
    } else {
        Vec3::Y
    };
    let contact = |pa: Vec3, pb: Vec3, id: u32| Point {
        position: (pa + normal * a.radius + pb - normal * b.radius) * 0.5,
        separation: (pb - pa).dot(normal) - radii,
        id,
    };
    // Parallel capsules lying side by side need both ends of the overlap.
    let (la, lb) = (axis_a.length(), axis_b.length());
    if la > 1.0e-6 && lb > 1.0e-6 && axis_a.cross(axis_b).length() < 0.02 * la * lb {
        let direction = axis_a / la;
        let project = |p: Vec3| (p - a.ends[0]).dot(direction);
        let (low, high) = (project(b.ends[0]), project(b.ends[1]));
        let start = low.min(high).max(0.0);
        let end = low.max(high).min(la);
        if end - start > 1.0e-3 {
            let points = [start, end].map(|s| {
                let p = a.ends[0] + direction * s;
                let t = ((p - b.ends[0]).dot(axis_b) / (lb * lb)).clamp(0.0, 1.0);
                (p, b.ends[0] + axis_b * t)
            });
            let points = [
                contact(points[0].0, points[0].1, 1),
                contact(points[1].0, points[1].1, 2),
            ];
            return Manifold::reduced(normal, &points);
        }
    }
    let point = contact(pa, pb, 0);
    Some(Manifold::single(
        normal,
        point.position,
        point.separation,
        0,
    ))
}

/// Restricts a segment to the prism over one face, returning its endpoints.
fn clip_to_face(ends: [Vec3; 2], poly: &PolyData, face: usize) -> Option<[Vec3; 2]> {
    let normal = poly.normals[face];
    let corners = poly.face(face);
    let [mut start, mut end] = ends;
    for i in 0..corners.len() {
        let a = poly.vertices[usize::from(corners[i])];
        let b = poly.vertices[usize::from(corners[(i + 1) % corners.len()])];
        let side = (b - a).cross(normal).normalize_or(Vec3::ZERO);
        let d0 = side.dot(start - a);
        let d1 = side.dot(end - a);
        if d0 > 1.0e-5 && d1 > 1.0e-5 {
            return None;
        }
        if d0 > 1.0e-5 {
            start += (end - start) * (d0 / (d0 - d1));
        } else if d1 > 1.0e-5 {
            end += (start - end) * (d1 / (d1 - d0));
        }
    }
    Some([start, end])
}

/// Up to two contacts of a rounded core resting on a face.
fn round_face(round: Round, poly: &PolyData, face: usize, margin: f32) -> Option<Manifold> {
    let normal = poly.normals[face];
    let origin = poly.vertices[usize::from(poly.face(face)[0])];
    let ends = clip_to_face(round.ends, poly, face)?;
    let count = if (ends[1] - ends[0]).length() > 1.0e-4 {
        2
    } else {
        1
    };
    let mut points = [Point::default(); 2];
    let mut used = 0;
    for (i, &end) in ends.iter().take(count).enumerate() {
        let separation = (end - origin).dot(normal) - round.radius;
        if separation <= margin {
            points[used] = Point {
                position: end - normal * (round.radius + separation * 0.5),
                separation,
                id: (face as u32) << 4 | i as u32,
            };
            used += 1;
        }
    }
    Manifold::reduced(-normal, &points[..used])
}

fn most_opposed(poly: &PolyData, direction: Vec3) -> usize {
    let mut best = (f32::MAX, 0);
    for (face, normal) in poly.normals.iter().enumerate() {
        let d = normal.dot(direction);
        if d < best.0 {
            best = (d, face);
        }
    }
    best.1
}

/// Sphere or capsule (A) against a box or hull (B).
fn round_poly(round: Round, poly: &PolyData, margin: f32) -> Option<Manifold> {
    let capsule = round.ends[0] != round.ends[1];
    let axis = (round.ends[1] - round.ends[0]).normalize_or(Vec3::Y);
    if let Some(closest) = gjk::distance(round.core(), &poly.vertices, Vec3::ZERO) {
        let separation = closest.distance - round.radius;
        if separation > margin {
            return None;
        }
        let normal = (closest.b - closest.a) / closest.distance;
        if capsule && axis.dot(normal).abs() < 0.2 {
            let face = most_opposed(poly, normal);
            if poly.normals[face].dot(normal) < -0.98 {
                if let Some(manifold) = round_face(round, poly, face, margin) {
                    return Some(manifold);
                }
            }
        }
        let position = (closest.a + normal * round.radius + closest.b) * 0.5;
        return Some(Manifold::single(normal, position, separation, 0));
    }
    // The core is inside: push out along the shallowest axis.
    let (mut separation, face) = face_axis(poly, round.core());
    let mut cross = None;
    if capsule {
        for &direction in &poly.directions {
            let Some(mut n) = unit_cross(axis, direction) else {
                continue;
            };
            if n.dot(round.ends[0] - poly.center) < 0.0 {
                n = -n;
            }
            let (_, high) = project(poly, n);
            let s = round.ends[0].dot(n).min(round.ends[1].dot(n)) - high;
            if s > separation + AXIS_BIAS {
                separation = s;
                cross = Some(n);
            }
        }
    }
    match cross {
        None => round_face(round, poly, face, margin),
        Some(n) => {
            let middle = (round.ends[0] + round.ends[1]) * 0.5;
            let on_surface = middle - n * (middle.dot(n) - project(poly, n).1);
            Some(Manifold::single(
                -n,
                on_surface,
                separation - round.radius,
                0xff,
            ))
        }
    }
}

/// Whether the point lies on a smooth or concave edge of the triangle.
fn on_inactive_edge(point: Vec3, corners: [Vec3; 3], active: u8) -> Option<bool> {
    let mut on_edge = false;
    let mut any_active = false;
    for edge in 0..3 {
        let a = corners[edge];
        let b = corners[(edge + 1) % 3];
        let (p, _) = segment_points(a, b, point, point);
        if (p - point).length() <= 1.0e-4 * (1.0 + (b - a).length()) {
            on_edge = true;
            any_active |= active & (1 << edge) != 0;
        }
    }
    on_edge.then_some(!any_active)
}

fn round_triangle(
    round: Round,
    triangle: &PolyData,
    corners: [Vec3; 3],
    active: u8,
    margin: f32,
) -> Option<Manifold> {
    let normal = triangle.normals[0];
    let middle = (round.ends[0] + round.ends[1]) * 0.5;
    if (middle - corners[0]).dot(normal) < 0.0 {
        return None;
    }
    if let Some(closest) = gjk::distance(round.core(), &triangle.vertices, Vec3::ZERO) {
        let separation = closest.distance - round.radius;
        if separation > margin {
            return None;
        }
        let direction = (closest.b - closest.a) / closest.distance;
        // A contact on a convex edge keeps its own direction. Smooth edges
        // use the face normal so sliding shapes never catch on them.
        if on_inactive_edge(closest.b, corners, active) == Some(false)
            && direction.dot(normal) < 0.0
        {
            let position = (closest.a + direction * round.radius + closest.b) * 0.5;
            return Some(Manifold::single(direction, position, separation, 0xff));
        }
    }
    round_face(round, triangle, 0, margin)
}

fn convex(a: (&Shape, Pose), b: (&Shape, Pose), margin: f32, s: &mut Scratch) -> Option<Manifold> {
    match (Round::of(a.0, a.1), Round::of(b.0, b.1)) {
        (Some(ra), Some(rb)) => round_round(ra, rb, margin),
        (Some(ra), None) => {
            polytope(b.0, b.1, &mut s.b);
            round_poly(ra, &s.b, margin)
        }
        (None, Some(rb)) => {
            polytope(a.0, a.1, &mut s.a);
            round_poly(rb, &s.a, margin).map(|mut m| {
                m.normal = -m.normal;
                m
            })
        }
        (None, None) => {
            if let (Shape::Box { half: ha }, Shape::Box { half: hb }) = (a.0, b.0) {
                if boxes_apart((*ha, a.1), (*hb, b.1), margin) {
                    return None;
                }
            }
            polytope(a.0, a.1, &mut s.a);
            polytope(b.0, b.1, &mut s.b);
            poly_poly(&s.a, &s.b, margin)
        }
    }
}

/// Visits the triangles of a mesh shape near a world-space box, in world space.
pub(crate) fn world_triangles(
    shape: &Shape,
    pose: Pose,
    area: Aabb,
    mut visit: impl FnMut(u32, [Vec3; 3], u8),
) {
    let local = Shape::Box {
        half: area.size() * 0.5,
    }
    .aabb(Pose::new(
        pose.inverse_transform_point(area.center()),
        pose.rotation.conjugate(),
    ));
    let mut sink = |index, corners: [Vec3; 3], active| {
        visit(index, corners.map(|v| pose.transform_point(v)), active);
    };
    match shape {
        Shape::Mesh(mesh) => mesh.for_triangles(local, &mut sink),
        Shape::HeightField(field) => field.for_triangles(local, &mut sink),
        _ => {}
    }
}

/// [`TriMesh::for_segment`](super::TriMesh) for a posed mesh or height field.
/// The segment and the triangles are in the shape's own space.
pub(crate) fn local_segment(
    shape: &Shape,
    segment: (Vec3, Vec3, Vec3),
    limit: f32,
    sink: &mut super::mesh::SegmentSink<'_>,
) {
    match shape {
        Shape::Mesh(mesh) => mesh.for_segment(segment, limit, sink),
        Shape::HeightField(field) => field.for_segment(segment, limit, sink),
        _ => {}
    }
}

/// Appends every manifold between two shapes whose surfaces are within `margin`.
pub(crate) fn collide(
    a: (&Shape, Pose),
    b: (&Shape, Pose),
    margin: f32,
    scratch: &mut Scratch,
    out: &mut Vec<Manifold>,
) {
    match (a.0.is_convex(), b.0.is_convex()) {
        (true, true) => out.extend(convex(a, b, margin, scratch)),
        (false, false) => {}
        (false, true) => {
            let start = out.len();
            collide(b, a, margin, scratch, out);
            for manifold in &mut out[start..] {
                manifold.normal = -manifold.normal;
            }
        }
        (true, false) => {
            let area = a.0.aabb(a.1).inflated(margin);
            let round = Round::of(a.0, a.1);
            if round.is_none() {
                polytope(a.0, a.1, &mut scratch.a);
            }
            let (poly, triangle) = (&scratch.a, &mut scratch.triangle);
            world_triangles(b.0, b.1, area, |index, corners, active| {
                let [p, q, r] = corners;
                let normal = (q - p).cross(r - p).normalize_or(Vec3::Y);
                triangle_polytope(corners, normal, triangle);
                let manifold = match round {
                    Some(round) => round_triangle(round, triangle, corners, active, margin),
                    None => poly_triangle(poly, triangle, active, margin),
                };
                if let Some(mut manifold) = manifold {
                    manifold.sub = index;
                    out.push(manifold);
                }
            });
        }
    }
}

/// Points of a convex shape core and its rounding radius.
pub(crate) fn core_points(shape: &Shape, pose: Pose, out: &mut Vec<Vec3>) -> f32 {
    out.clear();
    match shape {
        Shape::Sphere { radius } => {
            out.push(pose.position);
            *radius
        }
        Shape::Capsule {
            radius,
            half_height,
        } => {
            let axis = pose.rotation.rotate(Vec3::Y * *half_height);
            out.extend([pose.position - axis, pose.position + axis]);
            *radius
        }
        Shape::Box { half } => {
            out.extend((0..8).map(|i| {
                let sign = |bit: u32| if i & bit == 0 { -1.0 } else { 1.0 };
                pose.transform_point(*half * Vec3(sign(1), sign(2), sign(4)))
            }));
            0.0
        }
        Shape::Hull(hull) => {
            out.extend(hull.vertices().iter().map(|&v| pose.transform_point(v)));
            0.0
        }
        Shape::Mesh(_) | Shape::HeightField(_) => 0.0,
    }
}
