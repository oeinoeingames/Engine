use alloc::vec::Vec;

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

    fn expanded(self, half_size: Vec3) -> Self {
        Self {
            min: self.min - half_size,
            max: self.max + half_size,
        }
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
        })
    }

    fn segment_entry(self, origin: Vec3, delta: Vec3) -> Option<(f32, Vec3)> {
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

    fn depenetration(self, point: Vec3) -> Option<Vec3> {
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub distance: f32,
    pub position: Vec3,
    pub normal: Vec3,
    pub collider: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicsBody {
    pub center: Vec3,
    pub half_size: Vec3,
    pub velocity: Vec3,
}

impl PhysicsBody {
    pub fn bounds(self) -> Aabb {
        Aabb::from_center_half_size(self.center, self.half_size)
    }
}

/// Swept axis-aligned bodies against static geometry with sliding contacts.
/// The caller owns the fixed timestep and the order of body updates.
pub struct PhysicsWorld {
    pub gravity: Vec3,
    colliders: Vec<Aabb>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self {
            gravity: Vec3(0.0, -9.81, 0.0),
            colliders: Vec::new(),
        }
    }
}

impl PhysicsWorld {
    pub fn add_collider(&mut self, bounds: Aabb) -> usize {
        let index = self.colliders.len();
        self.colliders.push(bounds);
        index
    }

    pub fn set_collider(&mut self, index: usize, bounds: Aabb) -> bool {
        if let Some(collider) = self.colliders.get_mut(index) {
            *collider = bounds;
            true
        } else {
            false
        }
    }

    pub fn raycast(&self, from: Vec3, to: Vec3) -> Option<RayHit> {
        self.colliders
            .iter()
            .enumerate()
            .filter_map(|(index, bounds)| {
                let mut hit = bounds.segment_hit(from, to)?;
                hit.collider = Some(index);
                Some(hit)
            })
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    pub fn step(&self, body: &mut PhysicsBody, seconds: f32) {
        if !seconds.is_finite()
            || seconds <= 0.0
            || !body.center.is_finite()
            || !body.velocity.is_finite()
        {
            return;
        }
        let half_size = body.half_size.max(-body.half_size);
        body.velocity += self.gravity * seconds;
        // Resolve shallow pre-existing overlaps before initiating the sweep.
        for collider in &self.colliders {
            if let Some(offset) = collider.expanded(half_size).depenetration(body.center) {
                body.center += offset;
                Self::stop_inward(body, offset.normalize_or(Vec3::ZERO));
            }
        }

        let mut remaining = seconds;
        for _ in 0..3 {
            let delta = body.velocity * remaining;
            let contact = self
                .colliders
                .iter()
                .filter_map(|bounds| bounds.expanded(half_size).segment_entry(body.center, delta))
                .filter(|(_, normal)| delta.dot(*normal) < 0.0)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((time, normal)) = contact else {
                body.center += delta;
                break;
            };
            body.center += delta * time + normal * 0.0001;
            Self::stop_inward(body, normal);
            remaining *= 1.0 - time;
        }
    }

    fn stop_inward(body: &mut PhysicsBody, normal: Vec3) {
        let speed = body.velocity.dot(normal).min(0.0);
        body.velocity -= normal * speed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_is_bounded_and_reports_nearest_wall() {
        let mut world = PhysicsWorld::default();
        world.add_collider(Aabb::new(Vec3(4.0, -1.0, -1.0), Vec3(5.0, 1.0, 1.0)));
        let near = world.add_collider(Aabb::new(Vec3(2.0, -1.0, -1.0), Vec3(3.0, 1.0, 1.0)));
        assert!(world.raycast(Vec3::ZERO, Vec3(1.0, 0.0, 0.0)).is_none());
        assert!(world.raycast(Vec3::ZERO, Vec3(0.0, 2.0, 0.0)).is_none());
        let hit = world.raycast(Vec3::ZERO, Vec3(6.0, 0.0, 0.0)).unwrap();
        assert_eq!(hit.distance, 2.0);
        assert_eq!(hit.normal, -Vec3::X);
        assert_eq!(hit.collider, Some(near));
    }

    #[test]
    fn fast_body_stops_at_wall_and_slides() {
        let mut world = PhysicsWorld {
            gravity: Vec3::ZERO,
            ..PhysicsWorld::default()
        };
        world.add_collider(Aabb::new(Vec3(2.0, -10.0, -10.0), Vec3(2.02, 10.0, 10.0)));
        let mut body = PhysicsBody {
            center: Vec3::ZERO,
            half_size: Vec3(0.5, 0.5, 0.5),
            velocity: Vec3(100.0, 0.0, 3.0),
        };
        world.step(&mut body, 0.1);
        assert!((body.center.0 - 1.5).abs() < 0.001);
        assert!((body.center.2 - 0.3).abs() < 0.001);
        assert_eq!(body.velocity, Vec3(0.0, 0.0, 3.0));
        body.velocity = -Vec3::X;
        world.step(&mut body, 0.1);
        assert!(body.center.0 < 1.45);
    }
}
