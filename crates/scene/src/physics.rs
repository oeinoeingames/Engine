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

    fn crosses_interior(self, from: Vec3, to: Vec3) -> bool {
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

/// An object's layer membership and the layers it accepts. Both masks must
/// accept the other object's membership for a collision or query match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionFilter {
    pub layer: u32,
    pub mask: u32,
}

impl CollisionFilter {
    pub const ALL: Self = Self::new(u32::MAX, u32::MAX);

    pub const fn new(layer: u32, mask: u32) -> Self {
        Self { layer, mask }
    }

    pub const fn matches(self, other: Self) -> bool {
        self.layer & other.mask != 0 && other.layer & self.mask != 0
    }
}

impl Default for CollisionFilter {
    fn default() -> Self {
        Self::ALL
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColliderKind {
    Solid,
    Trigger,
}

struct Collider {
    bounds: Aabb,
    filter: CollisionFilter,
    kind: ColliderKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerPhase {
    Enter,
    Stay,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerEvent {
    pub collider: usize,
    pub phase: TriggerPhase,
}

/// Tracks one body's trigger contacts in a single world. Create a fresh
/// tracker when replacing that world or resetting the body's history.
#[derive(Default)]
pub struct TriggerTracker {
    previous: Vec<usize>,
    current: Vec<usize>,
    events: Vec<TriggerEvent>,
}

impl TriggerTracker {
    /// Samples the final bounds once per fixed tick. Events are sorted by
    /// collider index. A trigger crossed entirely within one tick is not sampled.
    pub fn update(
        &mut self,
        world: &PhysicsWorld,
        bounds: Aabb,
        filter: CollisionFilter,
    ) -> &[TriggerEvent] {
        self.sample(world, bounds, filter);
        &self.events
    }

    /// Samples a fixed-size box translated along a straight path this tick.
    /// A trigger crossed in between samples emits Enter followed by Exit.
    /// Pass the box at the start of the tick and its actual final center.
    pub fn update_swept(
        &mut self,
        world: &PhysicsWorld,
        start: Aabb,
        end_center: Vec3,
        filter: CollisionFilter,
    ) -> &[TriggerEvent] {
        let half_size = start.size() * 0.5;
        let end = Aabb::from_center_half_size(end_center, half_size);
        self.sample(world, end, filter);
        // After sampling, current holds the previous tick's indices.
        for collider in world.swept_trigger_overlaps(start, end_center, filter) {
            if self.previous.binary_search(&collider).is_err()
                && self.current.binary_search(&collider).is_err()
            {
                self.events.push(TriggerEvent {
                    collider,
                    phase: TriggerPhase::Enter,
                });
                self.events.push(TriggerEvent {
                    collider,
                    phase: TriggerPhase::Exit,
                });
            }
        }
        self.events
            .sort_unstable_by_key(|event| (event.collider, event.phase == TriggerPhase::Exit));
        &self.events
    }

    fn sample(&mut self, world: &PhysicsWorld, bounds: Aabb, filter: CollisionFilter) {
        self.current.clear();
        self.current
            .extend(world.overlaps(bounds, filter, ColliderKind::Trigger));
        self.events.clear();
        let mut previous = self.previous.iter().copied().peekable();
        for collider in self.current.iter().copied() {
            while previous.peek().is_some_and(|&index| index < collider) {
                self.events.push(TriggerEvent {
                    collider: previous.next().expect("peeked collider"),
                    phase: TriggerPhase::Exit,
                });
            }
            let phase = if previous.next_if_eq(&collider).is_some() {
                TriggerPhase::Stay
            } else {
                TriggerPhase::Enter
            };
            self.events.push(TriggerEvent { collider, phase });
        }
        self.events.extend(previous.map(|collider| TriggerEvent {
            collider,
            phase: TriggerPhase::Exit,
        }));
        core::mem::swap(&mut self.previous, &mut self.current);
    }
}

/// Applies world-space movement input, preserving analog magnitude up to
/// unit length. Works in either an XY plane or a 3D world.
pub struct CharacterController {
    pub filter: CollisionFilter,
    pub speed: f32,
}

impl CharacterController {
    pub fn step(
        &self,
        world: &PhysicsWorld,
        body: &mut PhysicsBody,
        direction: Vec3,
        seconds: f32,
    ) {
        if !seconds.is_finite()
            || seconds <= 0.0
            || !direction.is_finite()
            || !self.speed.is_finite()
            || self.speed < 0.0
        {
            return;
        }
        let direction = if direction.length() > 1.0 {
            direction.normalize_or(Vec3::ZERO)
        } else {
            direction
        };
        body.velocity = direction * self.speed;
        world.move_body(body, seconds, self.filter);
    }
}

/// Swept axis-aligned bodies against static geometry with sliding contacts.
/// The caller owns the fixed timestep and the order of body updates.
pub struct PhysicsWorld {
    pub gravity: Vec3,
    colliders: Vec<Collider>,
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
        self.add_filtered_collider(bounds, CollisionFilter::ALL, ColliderKind::Solid)
    }

    pub fn add_filtered_collider(
        &mut self,
        bounds: Aabb,
        filter: CollisionFilter,
        kind: ColliderKind,
    ) -> usize {
        let index = self.colliders.len();
        self.colliders.push(Collider {
            bounds,
            filter,
            kind,
        });
        index
    }

    pub fn set_collider(&mut self, index: usize, bounds: Aabb) -> bool {
        if let Some(collider) = self.colliders.get_mut(index) {
            collider.bounds = bounds;
            true
        } else {
            false
        }
    }

    pub fn raycast(&self, from: Vec3, to: Vec3) -> Option<RayHit> {
        self.raycast_filtered(from, to, CollisionFilter::ALL)
    }

    /// Returns the nearest matching solid along the segment.
    pub fn raycast_filtered(
        &self,
        from: Vec3,
        to: Vec3,
        filter: CollisionFilter,
    ) -> Option<RayHit> {
        self.colliders
            .iter()
            .enumerate()
            .filter(|(_, collider)| {
                collider.kind == ColliderKind::Solid && filter.matches(collider.filter)
            })
            .filter_map(|(index, collider)| {
                let mut hit = collider.bounds.segment_hit(from, to)?;
                hit.collider = Some(index);
                Some(hit)
            })
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    /// Lists matching collider indices in insertion order, including touch.
    pub fn overlaps(
        &self,
        bounds: Aabb,
        filter: CollisionFilter,
        kind: ColliderKind,
    ) -> impl Iterator<Item = usize> + '_ {
        self.colliders
            .iter()
            .enumerate()
            .filter(move |(_, collider)| {
                collider.kind == kind
                    && filter.matches(collider.filter)
                    && bounds.overlaps(collider.bounds)
            })
            .map(|(index, _)| index)
    }

    /// Lists matching trigger indices whose interior is crossed by a
    /// translated box. Stationary movement and grazing contacts are excluded.
    pub fn swept_trigger_overlaps(
        &self,
        start: Aabb,
        end_center: Vec3,
        filter: CollisionFilter,
    ) -> impl Iterator<Item = usize> + '_ {
        let start_center = start.center();
        let half_size = start.size() * 0.5;
        self.colliders
            .iter()
            .enumerate()
            .filter(move |(_, collider)| {
                collider.kind == ColliderKind::Trigger
                    && filter.matches(collider.filter)
                    && collider
                        .bounds
                        .expanded(half_size)
                        .crosses_interior(start_center, end_center)
            })
            .map(|(index, _)| index)
    }

    pub fn step(&self, body: &mut PhysicsBody, seconds: f32) {
        self.step_filtered(body, seconds, CollisionFilter::ALL);
    }

    /// Applies gravity and sweeps the body against matching solids.
    pub fn step_filtered(&self, body: &mut PhysicsBody, seconds: f32, filter: CollisionFilter) {
        if Self::valid_motion(body, seconds) {
            let velocity = body.velocity + self.gravity * seconds;
            if velocity.is_finite() {
                body.velocity = velocity;
                self.move_body(body, seconds, filter);
            }
        }
    }

    fn valid_motion(body: &PhysicsBody, seconds: f32) -> bool {
        seconds.is_finite()
            && seconds > 0.0
            && body.center.is_finite()
            && body.half_size.is_finite()
            && body.velocity.is_finite()
            && (body.velocity * seconds).is_finite()
    }

    /// Sweeps with the body's current velocity and leaves gravity untouched.
    pub fn move_body(&self, body: &mut PhysicsBody, seconds: f32, filter: CollisionFilter) {
        if !Self::valid_motion(body, seconds) {
            return;
        }
        let half_size = body.half_size.max(-body.half_size);
        let solids = self
            .colliders
            .iter()
            .filter(|collider| {
                collider.kind == ColliderKind::Solid && filter.matches(collider.filter)
            })
            .map(|collider| collider.bounds.expanded(half_size));
        // Resolve shallow pre-existing overlaps before initiating the sweep.
        for bounds in solids.clone() {
            if let Some(offset) = bounds.depenetration(body.center) {
                body.center += offset;
                Self::stop_inward(body, offset.normalize_or(Vec3::ZERO));
            }
        }

        let mut remaining = seconds;
        for _ in 0..3 {
            let delta = body.velocity * remaining;
            let contact = solids
                .clone()
                .filter_map(|bounds| bounds.segment_entry(body.center, delta))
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

    #[test]
    fn character_sweeps_only_mutually_matching_solids() {
        let mut world = PhysicsWorld::default();
        let player = CollisionFilter::new(1, 2 | 4);
        let slab = |x| Aabb::from_center_half_size(Vec3(x, 0.0, 0.0), Vec3(0.1, 2.0, 2.0));
        world.add_filtered_collider(slab(1.0), CollisionFilter::new(2, 8), ColliderKind::Solid);
        world.add_filtered_collider(slab(2.0), CollisionFilter::new(8, 1), ColliderKind::Solid);
        let trigger = world.add_filtered_collider(
            slab(3.0),
            CollisionFilter::new(4, 1),
            ColliderKind::Trigger,
        );
        let wall =
            world.add_filtered_collider(slab(4.0), CollisionFilter::new(2, 1), ColliderKind::Solid);
        let mut body = PhysicsBody {
            center: Vec3::ZERO,
            half_size: Vec3(0.25, 0.25, 0.25),
            velocity: Vec3::ZERO,
        };
        let controller = CharacterController {
            filter: player,
            speed: 10.0,
        };
        controller.step(&world, &mut body, Vec3::X * 0.5, 0.2);
        assert_eq!(body.center, Vec3::X);
        controller.step(&world, &mut body, Vec3::X, 1.0);
        assert!((body.center.0 - 3.65).abs() < 0.001);
        assert_eq!(body.velocity, Vec3::ZERO);
        let hit = world.raycast_filtered(Vec3::ZERO, Vec3::X * 6.0, player);
        assert_eq!(hit.unwrap().collider, Some(wall));
        assert_eq!(
            world
                .overlaps(slab(3.0), player, ColliderKind::Trigger)
                .next(),
            Some(trigger)
        );
    }

    #[test]
    fn trigger_events_include_exit_and_preserve_collider_order() {
        let mut world = PhysicsWorld::default();
        let player = CollisionFilter::new(1, 2);
        let sensor = CollisionFilter::new(2, 1);
        let bounds = |x| Aabb::from_center_half_size(Vec3(x, 0.0, 0.0), Vec3::ONE);
        let a = world.add_filtered_collider(bounds(0.0), sensor, ColliderKind::Trigger);
        let b = world.add_filtered_collider(bounds(6.0), sensor, ColliderKind::Trigger);
        let mut tracker = TriggerTracker::default();
        assert_eq!(
            tracker.update(&world, bounds(0.0), player),
            &[TriggerEvent {
                collider: a,
                phase: TriggerPhase::Enter,
            }]
        );
        assert_eq!(
            tracker.update(&world, bounds(0.0), player)[0].phase,
            TriggerPhase::Stay
        );
        assert_eq!(
            tracker.update(&world, bounds(6.0), player),
            &[
                TriggerEvent {
                    collider: a,
                    phase: TriggerPhase::Exit
                },
                TriggerEvent {
                    collider: b,
                    phase: TriggerPhase::Enter
                },
            ]
        );
        assert!(world.set_collider(b, bounds(10.0)));
        assert_eq!(
            tracker.update(&world, bounds(6.0), player)[0].phase,
            TriggerPhase::Exit
        );
        assert!(tracker.update(&world, bounds(6.0), player).is_empty());
    }

    #[test]
    fn swept_triggers_report_thin_crossings_but_skip_grazing_and_stationary_paths() {
        let mut world = PhysicsWorld::default();
        let player = CollisionFilter::new(1, 2);
        let sensor = CollisionFilter::new(2, 1);
        let thin = Aabb::new(Vec3(1.0, -1.0, 0.0), Vec3(1.01, 1.0, 0.0));
        world.add_filtered_collider(thin, CollisionFilter::new(2, 4), ColliderKind::Trigger);
        let trigger = world.add_filtered_collider(thin, sensor, ColliderKind::Trigger);
        let bounds = |y| Aabb::from_center_half_size(Vec3(0.0, y, 0.0), Vec3(0.25, 0.25, 0.0));
        let mut tracker = TriggerTracker::default();
        assert!(tracker
            .update_swept(&world, bounds(0.0), Vec3::ZERO, player)
            .is_empty());
        assert!(tracker
            .update_swept(&world, bounds(1.25), Vec3(2.0, 1.25, 0.0), player)
            .is_empty());
        assert_eq!(
            tracker.update_swept(&world, bounds(0.0), Vec3(2.0, 0.0, 0.0), player),
            &[
                TriggerEvent {
                    collider: trigger,
                    phase: TriggerPhase::Enter
                },
                TriggerEvent {
                    collider: trigger,
                    phase: TriggerPhase::Exit
                },
            ]
        );
        assert!(tracker
            .update_swept(&world, bounds(0.0), Vec3::ZERO, player)
            .is_empty());
    }
}
