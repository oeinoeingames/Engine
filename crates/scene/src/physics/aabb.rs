use super::RayHit;
use crate::{Mat4, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(a: Vec3, b: Vec3) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    pub fn from_center_half_size(center: Vec3, half_size: Vec3) -> Self {
        Self::new(center - half_size, center + half_size)
    }

    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Option<Self> {
        let mut points = points.into_iter();
        let first = points.next()?;
        let mut bounds = Self {
            min: first,
            max: first,
        };
        for point in points {
            bounds.min = bounds.min.min(point);
            bounds.max = bounds.max.max(point);
        }
        Some(bounds)
    }

    pub fn center(self) -> Vec3 {
        (self.max + self.min) * 0.5
    }

    pub fn size(self) -> Vec3 {
        self.max - self.min
    }

    pub fn corners(self) -> [Vec3; 8] {
        let Vec3(x0, y0, z0) = self.min;
        let Vec3(x1, y1, z1) = self.max;
        [
            Vec3(x0, y0, z0),
            Vec3(x1, y0, z0),
            Vec3(x0, y1, z0),
            Vec3(x1, y1, z0),
            Vec3(x0, y0, z1),
            Vec3(x1, y0, z1),
            Vec3(x0, y1, z1),
            Vec3(x1, y1, z1),
        ]
    }

    pub fn transformed(self, transform: Mat4) -> Self {
        let corners = self.corners().map(|point| transform.transform_point(point));
        Self::from_points(corners).expect("eight corners")
    }

    pub fn contains(self, point: Vec3) -> bool {
        let min_delta = point - self.min;
        let max_delta = self.max - point;
        min_delta.to_array().into_iter().all(|value| value >= 0.0)
            && max_delta.to_array().into_iter().all(|value| value >= 0.0)
    }

    pub fn overlaps(self, other: Self) -> bool {
        let min = self.min.max(other.min);
        let max = self.max.min(other.max);
        let Vec3(x, y, z) = max - min;
        x >= 0.0 && y >= 0.0 && z >= 0.0
    }

    /// The smallest box enclosing both.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// Grows every side by `margin`.
    pub fn inflated(self, margin: f32) -> Self {
        self.expanded(Vec3::ONE * margin)
    }

    /// The nearest point of the box, which is `point` itself when inside.
    pub fn closest_point(self, point: Vec3) -> Vec3 {
        point.max(self.min).min(self.max)
    }

    pub(super) fn expanded(self, half_size: Vec3) -> Self {
        Self {
            min: self.min - half_size,
            max: self.max + half_size,
        }
    }

    pub(super) fn crosses_interior(self, from: Vec3, to: Vec3) -> bool {
        let delta = to - from;
        if !from.is_finite() || !delta.is_finite() || delta == Vec3::ZERO {
            return false;
        }
        let mut entry = 0.0_f32;
        let mut exit = 1.0_f32;
        for axis in 0..3 {
            let start = from.component(axis);
            let movement = delta.component(axis);
            let min = self.min.component(axis);
            let max = self.max.component(axis);
            if movement == 0.0 {
                // Allow explicit zero-thickness planes shared by 2D volumes.
                let inside = if min == max {
                    start == min
                } else {
                    start > min && start < max
                };
                if !inside {
                    return false;
                }
            } else {
                let first = (min - start) / movement;
                let last = (max - start) / movement;
                entry = entry.max(first.min(last));
                exit = exit.min(first.max(last));
                if entry >= exit {
                    return false;
                }
            }
        }
        true
    }

    /// Intersects a finite segment. Distances are in world units.
    pub fn segment_hit(self, from: Vec3, to: Vec3) -> Option<RayHit> {
        let delta = to - from;
        let (t, normal) = self.segment_entry(from, delta)?;
        Some(RayHit {
            distance: delta.length() * t,
            position: from + delta * t,
            normal,
            collider: None,
            body: None,
        })
    }

    pub(super) fn segment_entry(self, origin: Vec3, delta: Vec3) -> Option<(f32, Vec3)> {
        if !origin.is_finite() || !delta.is_finite() {
            return None;
        }
        let mut entry = f32::NEG_INFINITY;
        let mut exit = 1.0_f32;
        let mut normal = Vec3::ZERO;
        for (axis, direction) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
            let start = origin.component(axis);
            let movement = delta.component(axis);
            let min = self.min.component(axis);
            let max = self.max.component(axis);
            if movement == 0.0 {
                if start < min || start > max {
                    return None;
                }
                continue;
            }
            let near = (min - start) / movement;
            let far = (max - start) / movement;
            let candidate = near.min(far);
            if candidate > entry {
                entry = candidate;
                normal = direction * if movement < 0.0 { 1.0 } else { -1.0 };
            }
            exit = exit.min(near.max(far));
            if exit < entry.max(0.0) {
                return None;
            }
        }
        Some(if entry < 0.0 {
            (0.0, Vec3::ZERO)
        } else {
            (entry, normal)
        })
    }

    pub(super) fn depenetration(self, point: Vec3) -> Option<Vec3> {
        let min = point - self.min;
        let max = self.max - point;
        let distances = [min.0, max.0, min.1, max.1, min.2, max.2];
        if distances.into_iter().any(|distance| distance <= 0.0) {
            return None;
        }
        let mut nearest = 0;
        for face in 1..distances.len() {
            if distances[face] < distances[nearest] {
                nearest = face;
            }
        }
        let axis = [-Vec3::X, Vec3::X, -Vec3::Y, Vec3::Y, -Vec3::Z, Vec3::Z][nearest];
        Some(axis * (distances[nearest] + 0.0001))
    }
}
