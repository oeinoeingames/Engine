//! Exact ray tests.

use super::*;

/// Entry fraction and normal of a ray into a shape. Inside reports zero.
pub(in crate::physics) fn ray_shape(
    shape: &Shape,
    pose: Pose,
    from: Vec3,
    delta: Vec3,
) -> Option<(f32, Vec3)> {
    let origin = pose.inverse_transform_point(from);
    let direction = pose.rotation.inverse_rotate(delta);
    let world = |(t, n): (f32, Vec3)| (t, pose.rotation.rotate(n));
    let finish = |hit: (f32, Vec3)| (hit.0 <= 1.0).then(|| world(hit));
    match shape {
        Shape::Sphere { radius } => {
            ray_sphere(origin, direction, Vec3::ZERO, *radius).and_then(finish)
        }
        Shape::Capsule {
            radius,
            half_height,
        } => ray_capsule(origin, direction, *radius, *half_height).and_then(finish),
        Shape::Box { half } => Aabb {
            min: -*half,
            max: *half,
        }
        .segment_entry(origin, direction)
        .map(world),
        Shape::Hull(hull) => {
            let data = &hull.data;
            let (mut entry, mut exit, mut normal) = (0.0_f32, 1.0_f32, Vec3::ZERO);
            for (face, &n) in data.normals.iter().enumerate() {
                let v = data.vertices[usize::from(data.face(face)[0])];
                let distance = n.dot(origin - v);
                let speed = n.dot(direction);
                if speed == 0.0 {
                    if distance > 0.0 {
                        return None;
                    }
                    continue;
                }
                let t = -distance / speed;
                if speed < 0.0 {
                    if t > entry {
                        entry = t;
                        normal = n;
                    }
                } else {
                    exit = exit.min(t);
                }
                if entry > exit {
                    return None;
                }
            }
            Some(world((entry, normal)))
        }
        Shape::Mesh(_) | Shape::HeightField(_) => {
            let mut best: Option<(f32, Vec3, u32)> = None;
            // A little room so rounding cannot drop a box the ray grazes.
            let slack = Vec3::ONE * 1.0e-4;
            let segment = (origin, direction, slack);
            contact::local_segment(shape, segment, 1.0, &mut |index, [a, b, c]| {
                if let Some((t, n)) = ray_triangle(origin, direction, a, b, c) {
                    if best.is_none_or(|b| t < b.0 || (t == b.0 && index < b.2)) {
                        best = Some((t, n, index));
                    }
                }
                best.map_or(1.0, |b| b.0)
            });
            best.map(|(t, n, _)| world((t, n)))
        }
    }
}

pub(in crate::physics) fn ray_sphere(
    origin: Vec3,
    delta: Vec3,
    center: Vec3,
    radius: f32,
) -> Option<(f32, Vec3)> {
    let offset = origin - center;
    let c = offset.dot(offset) - radius * radius;
    if c <= 0.0 {
        return Some((0.0, Vec3::ZERO));
    }
    let a = delta.dot(delta);
    let b = offset.dot(delta);
    if b >= 0.0 || a == 0.0 {
        return None;
    }
    // Measure from the closest approach to keep precision for distant rays.
    let closest = offset - delta * (b / a);
    let remaining = radius * radius - closest.dot(closest);
    if remaining < 0.0 {
        return None;
    }
    let t = -b / a - libm::sqrtf(remaining / a);
    Some((t.max(0.0), (offset + delta * t).normalize_or(Vec3::Y)))
}

pub(in crate::physics) fn ray_capsule(
    origin: Vec3,
    delta: Vec3,
    radius: f32,
    half: f32,
) -> Option<(f32, Vec3)> {
    let nearest = Vec3(0.0, origin.1.clamp(-half, half), 0.0);
    if (origin - nearest).length() <= radius {
        return Some((0.0, Vec3::ZERO));
    }
    let mut best: Option<(f32, Vec3)> = None;
    let flat = Vec3(origin.0, 0.0, origin.2);
    let movement = Vec3(delta.0, 0.0, delta.2);
    let a = movement.dot(movement);
    if a > 1.0e-12 {
        let b = flat.dot(movement);
        let closest = flat - movement * (b / a);
        let remaining = radius * radius - closest.dot(closest);
        if remaining >= 0.0 {
            let t = -b / a - libm::sqrtf(remaining / a);
            let y = origin.1 + delta.1 * t;
            if t >= 0.0 && y.abs() <= half {
                best = Some((t, (flat + movement * t).normalize_or(Vec3::X)));
            }
        }
    }
    for end in [-half, half] {
        if let Some(hit) = ray_sphere(origin, delta, Vec3(0.0, end, 0.0), radius) {
            if best.is_none_or(|b| hit.0 < b.0) {
                best = Some(hit);
            }
        }
    }
    best
}

/// Front faces only.
pub(in crate::physics) fn ray_triangle(
    from: Vec3,
    delta: Vec3,
    a: Vec3,
    b: Vec3,
    c: Vec3,
) -> Option<(f32, Vec3)> {
    let (ab, ac) = (b - a, c - a);
    let normal = ab.cross(ac);
    let denominator = -delta.dot(normal);
    if denominator <= 0.0 {
        return None;
    }
    let offset = from - a;
    let t = offset.dot(normal) / denominator;
    if !(0.0..=1.0).contains(&t) {
        return None;
    }
    let e = offset.cross(delta);
    let v = ac.dot(e) / denominator;
    let w = -ab.dot(e) / denominator;
    let slack = -1.0e-6;
    (v >= slack && w >= slack && v + w <= 1.0 - slack).then(|| (t, normal.normalize_or(Vec3::Y)))
}
