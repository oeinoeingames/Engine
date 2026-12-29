//! Separating axes and face clipping for boxes, hulls and triangles.

use super::*;

pub(in crate::physics) const BOX_FACES: [(u8, f32, [u16; 4]); 6] = [
    (0, -1.0, [0, 4, 6, 2]),
    (0, 1.0, [1, 3, 7, 5]),
    (1, -1.0, [0, 1, 5, 4]),
    (1, 1.0, [2, 6, 7, 3]),
    (2, -1.0, [0, 2, 3, 1]),
    (2, 1.0, [4, 5, 7, 6]),
];

pub(in crate::physics) const BOX_EDGES: [[u16; 2]; 12] = [
    [0, 1],
    [2, 3],
    [4, 5],
    [6, 7],
    [0, 2],
    [1, 3],
    [4, 6],
    [5, 7],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

/// World-space faces and edges of a box or hull.
pub(in crate::physics) fn polytope(shape: &Shape, pose: Pose, out: &mut PolyData) {
    out.clear();
    let rotation = Mat3::from_quat(pose.rotation);
    match shape {
        Shape::Box { half } => {
            let (x, y, z) = (
                rotation.x * half.0,
                rotation.y * half.1,
                rotation.z * half.2,
            );
            out.vertices.extend((0..8).map(|i| {
                let sign = |bit: u32| if i & bit == 0 { -1.0 } else { 1.0 };
                pose.position + x * sign(1) + y * sign(2) + z * sign(4)
            }));
            let axes = [rotation.x, rotation.y, rotation.z];
            for (axis, sign, corners) in BOX_FACES {
                out.push_face(axes[usize::from(axis)] * sign, &corners);
            }
            out.edges.extend_from_slice(&BOX_EDGES);
            out.directions.extend_from_slice(&axes);
            out.center = pose.position;
        }
        Shape::Hull(hull) => {
            let data = &hull.data;
            let place = |v: Vec3| pose.position + rotation * v;
            out.vertices.extend(data.vertices.iter().map(|&v| place(v)));
            out.normals
                .extend(data.normals.iter().map(|&n| rotation * n));
            out.face_start.extend_from_slice(&data.face_start);
            out.indices.extend_from_slice(&data.indices);
            out.edges.extend_from_slice(&data.edges);
            out.directions
                .extend(data.directions.iter().map(|&d| rotation * d));
            out.center = place(data.center);
        }
        _ => unreachable!("only polyhedral shapes have faces"),
    }
}

pub(in crate::physics) fn triangle_polytope(
    [a, b, c]: [Vec3; 3],
    normal: Vec3,
    out: &mut PolyData,
) {
    out.clear();
    out.vertices.extend([a, b, c]);
    out.push_face(normal, &[0, 1, 2]);
    out.push_face(-normal, &[0, 2, 1]);
    out.edges.extend([[0, 1], [1, 2], [0, 2]]);
    out.directions.extend(
        [b - a, c - b, a - c]
            .into_iter()
            .map(|d| d.normalize_or(Vec3::X)),
    );
    out.center = (a + b + c) / 3.0;
}

pub(in crate::physics) fn project(poly: &PolyData, axis: Vec3) -> (f32, f32) {
    poly.vertices
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), v| {
            let s = v.dot(axis);
            (low.min(s), high.max(s))
        })
}

/// Greatest separation over the faces of `a`.
pub(in crate::physics) fn face_axis(a: &PolyData, b: &[Vec3]) -> (f32, usize) {
    let mut best = (f32::MIN, 0);
    for (face, &normal) in a.normals.iter().enumerate() {
        let origin = a.vertices[usize::from(a.face(face)[0])];
        let separation = gjk::support(b, -normal).dot(normal) - origin.dot(normal);
        if separation > best.0 {
            best = (separation, face);
        }
    }
    best
}

pub(in crate::physics) fn unit_cross(a: Vec3, b: Vec3) -> Option<Vec3> {
    let c = a.cross(b);
    let length = c.length();
    (length > 1.0e-4).then(|| c / length)
}

pub(in crate::physics) struct EdgeAxis {
    separation: f32,
    normal: Vec3,
    direction_a: Vec3,
    direction_b: Vec3,
}

pub(in crate::physics) fn edge_axis(a: &PolyData, b: &PolyData) -> Option<EdgeAxis> {
    let mut best: Option<EdgeAxis> = None;
    for &da in &a.directions {
        for &db in &b.directions {
            let Some(axis) = unit_cross(da, db) else {
                continue;
            };
            let (low_a, high_a) = project(a, axis);
            let (low_b, high_b) = project(b, axis);
            let forward = low_b - high_a;
            let backward = low_a - high_b;
            let (separation, normal) = if forward >= backward {
                (forward, axis)
            } else {
                (backward, -axis)
            };
            if best.as_ref().is_none_or(|e| separation > e.separation) {
                best = Some(EdgeAxis {
                    separation,
                    normal,
                    direction_a: da,
                    direction_b: db,
                });
            }
        }
    }
    best
}

/// The edge parallel to `direction` furthest along `toward`.
pub(in crate::physics) fn support_edge(
    poly: &PolyData,
    direction: Vec3,
    toward: Vec3,
) -> (usize, Vec3, Vec3) {
    let mut best = (f32::MIN, 0, Vec3::ZERO, Vec3::ZERO);
    for (index, &[i, j]) in poly.edges.iter().enumerate() {
        let a = poly.vertices[usize::from(i)];
        let b = poly.vertices[usize::from(j)];
        if (b - a).normalize_or(Vec3::ZERO).dot(direction).abs() < 0.999 {
            continue;
        }
        let score = (a + b).dot(toward);
        if score > best.0 {
            best = (score, index, a, b);
        }
    }
    (best.1, best.2, best.3)
}

pub(in crate::physics) fn edge_contact(a: &PolyData, b: &PolyData, axis: &EdgeAxis) -> Manifold {
    let (ia, a0, a1) = support_edge(a, axis.direction_a, axis.normal);
    let (ib, b0, b1) = support_edge(b, axis.direction_b, -axis.normal);
    let (pa, pb) = segment_points(a0, a1, b0, b1);
    Manifold::single(
        axis.normal,
        (pa + pb) * 0.5,
        axis.separation,
        0x8000_0000 | (ia as u32) << 12 | ib as u32,
    )
}

/// Clips the most opposed face of `incident` against a reference face. The
/// manifold normal points away from the reference.
pub(in crate::physics) fn face_contact(
    reference: &PolyData,
    face: usize,
    incident: &PolyData,
    margin: f32,
) -> Option<Manifold> {
    let normal = reference.normals[face];
    let other = most_opposed(incident, normal);
    let mut buffers = [[(Vec3::ZERO, 0u32); MAX_CLIP]; 2];
    let [mut polygon, mut clipped] = buffers.each_mut();
    let mut len = 0;
    for &i in incident.face(other).iter().take(MAX_CLIP) {
        polygon[len] = (incident.vertices[usize::from(i)], u32::from(i));
        len += 1;
    }
    let corners = reference.face(face);
    for c in 0..corners.len() {
        let a = reference.vertices[usize::from(corners[c])];
        let b = reference.vertices[usize::from(corners[(c + 1) % corners.len()])];
        let side = (b - a).cross(normal).normalize_or(Vec3::ZERO);
        let mut count = 0;
        for i in 0..len {
            let (p, id) = polygon[i];
            let (q, next_id) = polygon[(i + 1) % len];
            let dp = side.dot(p - a) - 1.0e-5;
            let dq = side.dot(q - a) - 1.0e-5;
            if dp <= 0.0 && count < MAX_CLIP {
                clipped[count] = (p, id);
                count += 1;
            }
            if (dp <= 0.0) != (dq <= 0.0) && count < MAX_CLIP {
                let from = if dp <= 0.0 { id } else { next_id };
                clipped[count] = (
                    p + (q - p) * (dp / (dp - dq)),
                    0x100 + (c as u32) * 0x100 + (from & 0xff),
                );
                count += 1;
            }
        }
        core::mem::swap(&mut polygon, &mut clipped);
        len = count;
        if len == 0 {
            return None;
        }
    }
    let origin = reference.vertices[usize::from(corners[0])];
    let mut points = [Point::default(); MAX_CLIP];
    let mut count = 0;
    for &(p, id) in &polygon[..len] {
        let separation = (p - origin).dot(normal);
        if separation <= margin {
            points[count] = Point {
                position: p - normal * (separation * 0.5),
                separation,
                id: (face as u32) << 16 | id,
            };
            count += 1;
        }
    }
    Manifold::reduced(normal, &points[..count])
}

pub(in crate::physics) fn poly_poly(a: &PolyData, b: &PolyData, margin: f32) -> Option<Manifold> {
    let (sa, fa) = face_axis(a, &b.vertices);
    if sa > margin {
        return None;
    }
    let (sb, fb) = face_axis(b, &a.vertices);
    if sb > margin {
        return None;
    }
    let edge = edge_axis(a, b);
    if edge.as_ref().is_some_and(|e| e.separation > margin) {
        return None;
    }
    let flipped = sb > sa + AXIS_BIAS;
    let face_separation = if flipped { sb } else { sa };
    if let Some(edge) = &edge {
        if edge.separation > face_separation + AXIS_BIAS {
            return Some(edge_contact(a, b, edge));
        }
    }
    let manifold = if flipped {
        face_contact(b, fb, a, margin).map(|mut m| {
            m.normal = -m.normal;
            for p in &mut m.points {
                p.id |= 0x4000_0000;
            }
            m
        })
    } else {
        face_contact(a, fa, b, margin)
    };
    manifold.or_else(|| {
        // Speculative features outside the reference face.
        gjk::distance(&a.vertices, &b.vertices, Vec3::ZERO)
            .filter(|c| c.distance <= margin)
            .map(|c| {
                let normal = (c.b - c.a) / c.distance;
                Manifold::single(normal, (c.a + c.b) * 0.5, c.distance, 0x2000_0000)
            })
    })
}

pub(in crate::physics) fn poly_triangle(
    poly: &PolyData,
    triangle: &PolyData,
    active: u8,
    margin: f32,
) -> Option<Manifold> {
    let normal = triangle.normals[0];
    let origin = triangle.vertices[0];
    if (poly.center - origin).dot(normal) < 0.0 {
        return None;
    }
    let plane = gjk::support(&poly.vertices, -normal).dot(normal) - origin.dot(normal);
    if plane > margin {
        return None;
    }
    let (face_separation, face) = face_axis(poly, &triangle.vertices);
    if face_separation > margin {
        return None;
    }
    let edge = edge_axis(poly, triangle);
    if edge.as_ref().is_some_and(|e| e.separation > margin) {
        return None;
    }
    let is_active = |i: usize| active & (1 << i) != 0;
    if let Some(edge) = &edge {
        if edge.separation > plane + AXIS_BIAS
            && edge.separation > face_separation + AXIS_BIAS
            && edge.normal.dot(normal) < 0.0
        {
            let (index, ..) = support_edge(triangle, edge.direction_b, -edge.normal);
            // Triangle edges are stored as 01, 12, 02, matching the mask order.
            if is_active(index) {
                return Some(edge_contact(poly, triangle, edge));
            }
        }
    }
    if face_separation > plane + AXIS_BIAS && poly.normals[face].dot(normal) < 0.0 {
        let toward = poly.normals[face];
        let low = triangle
            .vertices
            .iter()
            .map(|v| v.dot(toward))
            .fold(f32::MAX, f32::min);
        let touching: [bool; 3] =
            core::array::from_fn(|i| triangle.vertices[i].dot(toward) <= low + 1.0e-4);
        let convex = (0..3).any(|i| is_active(i) && (touching[i] || touching[(i + 1) % 3]));
        if convex {
            if let Some(manifold) = face_contact(poly, face, triangle, margin) {
                return Some(manifold);
            }
        }
    }
    face_contact(triangle, 0, poly, margin).map(|mut m| {
        m.normal = -m.normal;
        m
    })
}

/// Cheap rejection of box pairs before building their faces: separated along a
/// face normal, or meeting only along an edge or corner, where there is no area
/// to support anything.
pub(in crate::physics) fn boxes_apart(
    (ha, a): (Vec3, Pose),
    (hb, b): (Vec3, Pose),
    margin: f32,
) -> bool {
    let (ra, rb) = (Mat3::from_quat(a.rotation), Mat3::from_quat(b.rotation));
    let (axes_a, axes_b) = ([ra.x, ra.y, ra.z], [rb.x, rb.y, rb.z]);
    let (ha, hb) = ([ha.0, ha.1, ha.2], [hb.0, hb.1, hb.2]);
    let offset = b.position - a.position;
    // Half extents of a box projected on an axis.
    let radius = |axes: &[Vec3; 3], half: &[f32; 3], on: Vec3| {
        (0..3)
            .map(|i| libm::fabsf(axes[i].dot(on)) * half[i])
            .sum::<f32>()
    };
    let mut best = (f32::MIN, &axes_a, &ha, &axes_b, &hb, 0);
    let pairs = [(&axes_a, &ha, &axes_b, &hb), (&axes_b, &hb, &axes_a, &ha)];
    for (own, half, others, other_half) in pairs {
        for i in 0..3 {
            let on = own[i];
            let separation = libm::fabsf(offset.dot(on)) - half[i] - radius(others, other_half, on);
            if separation > margin {
                return true;
            }
            if separation > best.0 + AXIS_BIAS {
                best = (separation, own, half, others, other_half, i);
            }
        }
    }
    let (_, own, half, others, other_half, face) = best;
    (0..3).filter(|&i| i != face).any(|i| {
        let other = radius(others, other_half, own[i]);
        let overlap = half[i] + other - libm::fabsf(offset.dot(own[i]));
        overlap < GRAZE.min(half[i].min(other) * 0.25)
    })
}
