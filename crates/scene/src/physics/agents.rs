//! Separation of top-down movers.

use alloc::vec::Vec;

use crate::Vec3;

/// An agent on a ground plane, such as an enemy seen from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Agent {
    pub position: Vec3,
    pub radius: f32,
    /// Heavier agents move less.
    pub weight: f32,
    pub fixed: bool,
    /// Distinguishes agents sharing a position.
    pub id: u64,
}

/// Pushes overlapping agents apart perpendicular to `up`. The result does not
/// depend on the order of the slice.
pub fn separate_agents(agents: &mut [Agent], up: Vec3, iterations: usize) {
    let up = up.normalize_or(Vec3::Y);
    let side = if up.0.abs() < 0.6 { Vec3::X } else { Vec3::Z };
    let first = flatten(side, up).normalize_or(Vec3::Z);
    let second = up.cross(first);
    let usable = |a: &Agent| a.position.is_finite() && a.radius.is_finite() && a.weight.is_finite();
    let mut pushes: Vec<(usize, Vec3)> = Vec::new();
    for _ in 0..iterations {
        pushes.clear();
        // Sweep and prune along the first ground axis.
        let mut order: Vec<usize> = (0..agents.len()).filter(|&i| usable(&agents[i])).collect();
        let along = |a: &Agent| a.position.dot(first);
        order.sort_by(|&a, &b| along(&agents[a]).total_cmp(&along(&agents[b])));
        let widest = order.iter().fold(0.0_f32, |r, &i| r.max(agents[i].radius));
        for (n, &i) in order.iter().enumerate() {
            let a = agents[i];
            for &j in &order[n + 1..] {
                let b = agents[j];
                if along(&b) - along(&a) > a.radius + widest {
                    break;
                }
                let offset = flatten(b.position - a.position, up);
                let distance = offset.length();
                let overlap = a.radius + b.radius - distance;
                if overlap <= 0.0 {
                    continue;
                }
                // From `a` toward `b`. Coincident pairs split by identity.
                let direction = if distance > 1.0e-6 {
                    offset / distance
                } else {
                    let (low, high) = (a.id.min(b.id), a.id.max(b.id));
                    let mixed = low.wrapping_mul(0x9e37_79b9).wrapping_add(high);
                    let angle = (mixed % 1024) as f32 * 2.399_963;
                    let axis = first * libm::cosf(angle) + second * libm::sinf(angle);
                    if a.id <= b.id {
                        axis
                    } else {
                        -axis
                    }
                };
                let inverse = |v: &Agent| {
                    if v.fixed {
                        0.0
                    } else {
                        1.0 / v.weight.max(1.0e-3)
                    }
                };
                let (ma, mb) = (inverse(&a), inverse(&b));
                if ma + mb == 0.0 {
                    continue;
                }
                pushes.push((i, direction * (-overlap * ma / (ma + mb))));
                pushes.push((j, direction * (overlap * mb / (ma + mb))));
            }
        }
        // Summing in a canonical order keeps rounding independent of indices.
        pushes.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1 .0.total_cmp(&b.1 .0))
                .then(a.1 .1.total_cmp(&b.1 .1))
                .then(a.1 .2.total_cmp(&b.1 .2))
        });
        if pushes.is_empty() {
            break;
        }
        for &(i, push) in &pushes {
            agents[i].position += push;
        }
    }
}

fn flatten(v: Vec3, up: Vec3) -> Vec3 {
    v - up * v.dot(up)
}
