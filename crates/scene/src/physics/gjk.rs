//! Distance between convex point clouds and conservative-advancement casts.
//! Rounded shapes are a point or segment core plus a radius.

use crate::Vec3;

const ITERATIONS: usize = 32;

#[derive(Clone, Copy)]
struct Vertex {
    w: Vec3,
    a: Vec3,
    b: Vec3,
}

#[derive(Clone, Copy)]
struct Simplex {
    vertices: [Vertex; 4],
    weights: [f32; 4],
    len: usize,
}

/// Closest points of two separated cores.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Closest {
    pub distance: f32,
    pub a: Vec3,
    pub b: Vec3,
}

pub(crate) fn support(points: &[Vec3], direction: Vec3) -> Vec3 {
    let mut best = points[0];
    let mut score = best.dot(direction);
    for &p in &points[1..] {
        let s = p.dot(direction);
        if s > score {
            score = s;
            best = p;
        }
    }
    best
}

/// `None` means the cores touch or intersect. `offset` translates `a`.
pub(crate) fn distance(a: &[Vec3], b: &[Vec3], offset: Vec3) -> Option<Closest> {
    // Work near the origin so large world coordinates keep their precision.
    let origin = b[0];
    let shift = offset - origin;
    let vertex = |direction: Vec3| {
        let p = support(a, -direction) + shift;
        let q = support(b, direction) - origin;
        Vertex {
            w: p - q,
            a: p,
            b: q,
        }
    };
    let first = Vertex {
        w: a[0] + shift - (b[0] - origin),
        a: a[0] + shift,
        b: b[0] - origin,
    };
    let mut simplex = Simplex {
        vertices: [first; 4],
        weights: [1.0, 0.0, 0.0, 0.0],
        len: 1,
    };
    let mut closest = first.w;
    let mut scale = closest.dot(closest).max(1.0e-12);
    for _ in 0..ITERATIONS {
        let squared = closest.dot(closest);
        if squared <= scale * 1.0e-12 {
            return None;
        }
        let next = vertex(closest);
        scale = scale.max(next.w.dot(next.w));
        if squared - closest.dot(next.w) <= squared * 1.0e-6
            || simplex.vertices[..simplex.len]
                .iter()
                .any(|v| v.w == next.w)
        {
            break;
        }
        let previous = simplex;
        simplex.vertices[simplex.len] = next;
        simplex.len += 1;
        let point = solve(&mut simplex)?;
        if point.dot(point) >= squared {
            // Rounding stopped the descent. Keep the better simplex.
            simplex = previous;
            break;
        }
        closest = point;
    }
    let mut on_a = Vec3::ZERO;
    let mut on_b = Vec3::ZERO;
    for i in 0..simplex.len {
        on_a += simplex.vertices[i].a * simplex.weights[i];
        on_b += simplex.vertices[i].b * simplex.weights[i];
    }
    let distance = (on_a - on_b).length();
    (distance > 1.0e-7).then_some(Closest {
        distance,
        a: on_a + origin,
        b: on_b + origin,
    })
}

/// Closest point of the simplex to the origin, reducing it to the supporting
/// feature. `None` when the origin is enclosed.
fn solve(s: &mut Simplex) -> Option<Vec3> {
    let v = s.vertices;
    match s.len {
        2 => Some(segment(s, v[0], v[1])),
        3 => Some(triangle(s, v[0], v[1], v[2])),
        _ => {
            let faces = [(0, 1, 2, 3), (0, 3, 1, 2), (0, 2, 3, 1), (1, 3, 2, 0)];
            let mut best: Option<(f32, Simplex, Vec3)> = None;
            for (i, j, k, l) in faces {
                let normal = (v[j].w - v[i].w).cross(v[k].w - v[i].w);
                let opposite = normal.dot(v[l].w - v[i].w);
                let origin = normal.dot(-v[i].w);
                let reach = (v[l].w - v[i].w)
                    .length()
                    .max((v[j].w - v[i].w).length())
                    .max((v[k].w - v[i].w).length());
                let flat = opposite.abs() <= 1.0e-5 * normal.length() * reach;
                if !flat && origin * opposite >= 0.0 {
                    continue;
                }
                let mut candidate = *s;
                let point = triangle(&mut candidate, v[i], v[j], v[k]);
                let squared = point.dot(point);
                if best.as_ref().is_none_or(|b| squared < b.0) {
                    best = Some((squared, candidate, point));
                }
            }
            let (_, simplex, point) = best?;
            *s = simplex;
            Some(point)
        }
    }
}

fn keep<const N: usize>(s: &mut Simplex, items: [(Vertex, f32); N]) -> Vec3 {
    let mut point = Vec3::ZERO;
    for (i, (vertex, weight)) in items.into_iter().enumerate() {
        s.vertices[i] = vertex;
        s.weights[i] = weight;
        point += vertex.w * weight;
    }
    s.len = N;
    point
}

fn segment(s: &mut Simplex, a: Vertex, b: Vertex) -> Vec3 {
    let ab = b.w - a.w;
    let length = ab.dot(ab);
    let t = if length > 0.0 {
        -a.w.dot(ab) / length
    } else {
        0.0
    };
    if t <= 0.0 {
        keep(s, [(a, 1.0)])
    } else if t >= 1.0 {
        keep(s, [(b, 1.0)])
    } else {
        keep(s, [(a, 1.0 - t), (b, t)])
    }
}

fn triangle(s: &mut Simplex, a: Vertex, b: Vertex, c: Vertex) -> Vec3 {
    let ab = b.w - a.w;
    let ac = c.w - a.w;
    let d1 = ab.dot(-a.w);
    let d2 = ac.dot(-a.w);
    if d1 <= 0.0 && d2 <= 0.0 {
        return keep(s, [(a, 1.0)]);
    }
    let d3 = ab.dot(-b.w);
    let d4 = ac.dot(-b.w);
    if d3 >= 0.0 && d4 <= d3 {
        return keep(s, [(b, 1.0)]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let t = d1 / (d1 - d3);
        return keep(s, [(a, 1.0 - t), (b, t)]);
    }
    let d5 = ab.dot(-c.w);
    let d6 = ac.dot(-c.w);
    if d6 >= 0.0 && d5 <= d6 {
        return keep(s, [(c, 1.0)]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let t = d2 / (d2 - d6);
        return keep(s, [(a, 1.0 - t), (c, t)]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let t = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return keep(s, [(b, 1.0 - t), (c, t)]);
    }
    let sum = va + vb + vc;
    if sum.abs() <= 1.0e-20 {
        return segment(s, a, b);
    }
    let v = vb / sum;
    let w = vc / sum;
    keep(s, [(a, 1.0 - v - w), (b, v), (c, w)])
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CastHit {
    /// Fraction of `delta` travelled.
    pub t: f32,
    /// From the obstacle toward the moving shape.
    pub normal: Vec3,
    /// On the obstacle surface.
    pub point: Vec3,
}

/// Sweeps core `a` by `delta` until the surfaces are `target` apart. Motion
/// that does not close an existing touch or overlap is not a hit.
pub(crate) fn cast(
    a: &[Vec3],
    radius_a: f32,
    b: &[Vec3],
    radius_b: f32,
    delta: Vec3,
    target: f32,
) -> Option<CastHit> {
    let length = delta.length();
    let radii = radius_a + radius_b;
    let tolerance = 1.0e-4_f32.min(target.max(1.0e-4) * 0.5);
    let mut t = 0.0;
    let mut last: Option<CastHit> = None;
    for _ in 0..ITERATIONS {
        let Some(closest) = distance(a, b, delta * t) else {
            // Cores meet: at the start, or exactly on arrival.
            return Some(match last {
                Some(hit) => CastHit { t, ..hit },
                None => {
                    let normal = (-delta).normalize_or(Vec3::Y);
                    CastHit {
                        t,
                        normal,
                        point: support(b, normal),
                    }
                }
            });
        };
        let normal = (closest.a - closest.b) / closest.distance;
        let separation = closest.distance - radii;
        let closing = -delta.dot(normal);
        let hit = CastHit {
            t,
            normal,
            point: closest.b + normal * radius_b,
        };
        if closing <= length * 1.0e-5 {
            return None;
        }
        if separation <= target + tolerance {
            return Some(hit);
        }
        last = Some(hit);
        t += (separation - target) / closing;
        if t > 1.0 {
            return None;
        }
    }
    last
}
