//! Melee sweeps, hit bookkeeping, explosions and projectiles.

use alloc::{collections::BTreeMap, vec::Vec};

use super::{
    BodyId, BodyKind, ColliderId, CollisionFilter, PhysicsWorld, PointHit, Pose, QueryFilter,
    RayHit, Shape,
};
use crate::{Quat, Vec3};

/// The collision volume of a blade between hilt and tip.
fn blade(hilt: Vec3, tip: Vec3, radius: f32) -> (Shape, Pose) {
    let axis = tip - hilt;
    (
        Shape::capsule(radius, axis.length() * 0.5),
        Pose::new((hilt + tip) * 0.5, Quat::from_arc(Vec3::Y, axis)),
    )
}

/// One attacker-to-target exposure of an explosion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlastHit {
    pub collider: ColliderId,
    pub body: Option<BodyId>,
    /// Nearest surface point to the center.
    pub position: Vec3,
    /// 1 at the center and 0 at the radius.
    pub falloff: f32,
    /// Fraction of the target not hidden behind fixed geometry.
    pub exposure: f32,
    /// Applied to dynamic bodies.
    pub impulse: Vec3,
}

/// Remembers who an attack has already hit.
#[derive(Clone, Debug, Default)]
pub struct HitTracker {
    interval: Option<f32>,
    time: f32,
    hits: BTreeMap<u64, f32>,
}

impl HitTracker {
    /// Each target is hit once until `reset`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Targets can be hit again after `seconds`.
    pub fn with_interval(seconds: f32) -> Self {
        Self {
            interval: (seconds.is_finite() && seconds > 0.0).then_some(seconds),
            ..Self::default()
        }
    }

    pub fn update(&mut self, seconds: f32) {
        if seconds.is_finite() && seconds > 0.0 {
            self.time += seconds;
        }
    }

    /// True when the hit should count. Targets are caller-chosen keys.
    pub fn try_hit(&mut self, target: u64) -> bool {
        let fresh = self.hits.get(&target).is_none_or(|&at| {
            self.interval
                .is_some_and(|interval| self.time - at >= interval - 1.0e-5)
        });
        if fresh {
            self.hits.insert(target, self.time);
        }
        fresh
    }

    /// Starts a new attack.
    pub fn reset(&mut self) {
        self.hits.clear();
        self.time = 0.0;
    }
}

/// The launch velocity of a given speed that passes through `to`. `high`
/// picks the lobbed arc.
pub fn launch_velocity(
    from: Vec3,
    to: Vec3,
    speed: f32,
    gravity: Vec3,
    high: bool,
) -> Option<Vec3> {
    let delta = to - from;
    if !(delta.is_finite() && gravity.is_finite() && speed.is_finite() && speed > 0.0) {
        return None;
    }
    let distance = delta.dot(delta);
    if distance == 0.0 {
        return None;
    }
    let g = gravity.dot(gravity);
    if g < 1.0e-12 {
        return Some(delta.normalize_or(Vec3::X) * speed);
    }
    // |delta/t - g t/2| = speed is a quadratic in t squared.
    let b = delta.dot(gravity) + speed * speed;
    let discriminant = b * b - g * distance;
    if discriminant < 0.0 {
        return None;
    }
    let root = libm::sqrtf(discriminant);
    let squared = if high {
        (b + root) * 2.0 / g
    } else {
        // Written to avoid cancellation for flat shots.
        distance * 2.0 / (b + root)
    };
    if !(squared > 0.0 && squared.is_finite()) {
        return None;
    }
    let time = libm::sqrtf(squared);
    Some(delta / time - gravity * (time * 0.5))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homing {
    pub target: Vec3,
    /// Radians per second.
    pub turn_rate: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectileOutcome {
    Pierced,
    Bounced,
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectileHit {
    pub hit: RayHit,
    pub outcome: ProjectileOutcome,
}

/// A swept point or sphere flying outside the rigid body solver.
#[derive(Clone, Debug)]
pub struct Projectile {
    pub position: Vec3,
    pub velocity: Vec3,
    pub radius: f32,
    pub gravity_scale: f32,
    /// Colliders it can pass through before being stopped.
    pub pierce: u32,
    /// Surfaces it can bounce from once piercing is used up.
    pub bounces: u32,
    pub restitution: f32,
    pub homing: Option<Homing>,
    pub filter: CollisionFilter,
    /// Usually the shooter.
    pub ignore_body: Option<BodyId>,
    pierced: Vec<ColliderId>,
    alive: bool,
}

impl Projectile {
    pub fn new(position: Vec3, velocity: Vec3) -> Self {
        Self {
            position,
            velocity,
            radius: 0.0,
            gravity_scale: 1.0,
            pierce: 0,
            bounces: 0,
            restitution: 1.0,
            homing: None,
            filter: CollisionFilter::ALL,
            ignore_body: None,
            pierced: Vec::new(),
            alive: true,
        }
    }

    pub fn is_alive(&self) -> bool {
        self.alive
    }

    fn steer(&mut self, seconds: f32) {
        let Some(homing) = self.homing else {
            return;
        };
        let speed = self.velocity.length();
        let heading = self.velocity.normalize_or(Vec3::ZERO);
        let wanted = (homing.target - self.position).normalize_or(heading);
        if speed == 0.0 || heading == Vec3::ZERO {
            return;
        }
        let angle = libm::acosf(heading.dot(wanted).clamp(-1.0, 1.0));
        if angle < 1.0e-4 {
            return;
        }
        let mix = (homing.turn_rate * seconds / angle).clamp(0.0, 1.0);
        let full = Quat::from_arc(heading, wanted);
        self.velocity = Quat::IDENTITY.slerp(full, mix).rotate(heading) * speed;
    }

    /// Flies one tick and reports what it met, in order.
    pub fn step(&mut self, world: &PhysicsWorld, seconds: f32) -> Vec<ProjectileHit> {
        let mut hits = Vec::new();
        if !(self.alive && seconds.is_finite() && seconds > 0.0) {
            return hits;
        }
        self.steer(seconds);
        let gravity = world.gravity * self.gravity_scale;
        let mut delta = self.velocity * seconds + gravity * (0.5 * seconds * seconds);
        self.velocity += gravity * seconds;
        for _ in 0..8 {
            if !delta.is_finite() || delta == Vec3::ZERO {
                break;
            }
            let pierced = &self.pierced;
            let fresh = |id: ColliderId, _: &super::Collider| !pierced.contains(&id);
            let mut filter = QueryFilter::new(self.filter).matching(&fresh);
            filter.exclude_body = self.ignore_body;
            let hit = if self.radius > 0.0 {
                world.cast_shape(
                    &Shape::sphere(self.radius),
                    Pose::at(self.position),
                    delta,
                    &filter,
                )
            } else {
                world.raycast_with(self.position, self.position + delta, &filter)
            };
            let Some(hit) = hit else {
                self.position += delta;
                break;
            };
            let fraction = (hit.distance / delta.length()).clamp(0.0, 1.0);
            let outcome = if self.pierce > 0 {
                self.pierce -= 1;
                self.pierced.extend(hit.collider);
                ProjectileOutcome::Pierced
            } else {
                self.position += delta * fraction;
                let normal = hit.normal;
                if self.bounces > 0 && normal != Vec3::ZERO {
                    self.bounces -= 1;
                    let reflect =
                        |v: Vec3| v - normal * (v.dot(normal).min(0.0) * (1.0 + self.restitution));
                    self.velocity = reflect(self.velocity);
                    delta = reflect(delta * (1.0 - fraction));
                    self.position += normal * 1.0e-4;
                    ProjectileOutcome::Bounced
                } else {
                    self.alive = false;
                    ProjectileOutcome::Stopped
                }
            };
            hits.push(ProjectileHit { hit, outcome });
            if !self.alive {
                break;
            }
        }
        hits
    }
}

impl PhysicsWorld {
    /// Everything a blade touches while moving from its previous hilt and tip
    /// to the current ones, each collider once, in sweep order.
    pub fn sweep_blade(
        &self,
        previous: (Vec3, Vec3),
        current: (Vec3, Vec3),
        radius: f32,
        filter: &QueryFilter<'_>,
    ) -> Vec<RayHit> {
        let mut hits: Vec<RayHit> = Vec::new();
        let ends = [previous.0, previous.1, current.0, current.1];
        if ends.iter().any(|p| !p.is_finite()) || !(radius.is_finite() && radius > 0.0) {
            return hits;
        }
        let (from, to) = (previous.1 - previous.0, current.1 - current.0);
        let turn = Quat::from_arc(from, to);
        let angle = libm::acosf(
            from.normalize_or(Vec3::Y)
                .dot(to.normalize_or(Vec3::Y))
                .clamp(-1.0, 1.0),
        );
        let travel = (current.0 - previous.0)
            .length()
            .max((current.1 - previous.1).length());
        // Fine enough for both arcing and long sweeps.
        let steps = libm::ceilf((travel / (radius * 2.0)).max(angle / 0.17)).clamp(1.0, 64.0);
        let segment = |i: f32| {
            let t = i / steps;
            let direction = Quat::IDENTITY
                .slerp(turn, t)
                .rotate(from.normalize_or(Vec3::Y));
            let length = from.length() * (1.0 - t) + to.length() * t;
            let hilt = previous.0.lerp(current.0, t);
            (hilt, hilt + direction * length)
        };
        for i in 0..=steps as usize {
            let (hilt, tip) = segment(i as f32);
            let (shape, pose) = blade(hilt, tip, radius);
            let mut found: Vec<RayHit> = Vec::new();
            for id in self.overlap_shape(&shape, pose, filter) {
                let only = |other: ColliderId, _: &super::Collider| other == id;
                let near = self.closest_point(
                    pose.position,
                    f32::MAX,
                    &QueryFilter {
                        predicate: Some(&only),
                        ..*filter
                    },
                );
                if let Some(near) = near {
                    found.push(RayHit {
                        distance: near.distance,
                        position: near.position,
                        normal: near.normal,
                        collider: Some(id),
                        body: near.body,
                    });
                }
            }
            if (i as f32) < steps {
                let (next_hilt, next_tip) = segment(i as f32 + 1.0);
                let delta = (next_hilt + next_tip - hilt - tip) * 0.5;
                found.extend(self.cast_shape_all(&shape, pose, delta, filter));
            }
            for hit in found {
                if !hits.iter().any(|h| h.collider == hit.collider) {
                    hits.push(hit);
                }
            }
        }
        hits
    }

    /// Colliders with a surface point inside a cone, nearest first.
    pub fn overlap_cone(
        &self,
        origin: Vec3,
        direction: Vec3,
        range: f32,
        half_angle: f32,
        filter: &QueryFilter<'_>,
    ) -> Vec<PointHit> {
        let mut hits = Vec::new();
        if !(range.is_finite() && range > 0.0 && half_angle.is_finite()) {
            return hits;
        }
        let axis = direction.normalize_or(Vec3::X);
        let limit = libm::cosf(half_angle.clamp(0.0, core::f32::consts::PI));
        for id in self.overlap_shape(&Shape::sphere(range), Pose::at(origin), filter) {
            let only = |other: ColliderId, _: &super::Collider| other == id;
            let single = QueryFilter {
                predicate: Some(&only),
                ..*filter
            };
            // The nearest points to the apex and to samples along the axis.
            for part in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let probe = origin + axis * (range * part);
                let Some(near) = self.closest_point(probe, range * 2.0, &single) else {
                    continue;
                };
                let point = if near.inside { probe } else { near.position };
                let offset = point - origin;
                let distance = offset.length();
                if distance <= range
                    && (distance < 1.0e-4 || offset.dot(axis) >= limit * distance - 1.0e-5)
                {
                    hits.push(PointHit {
                        position: point,
                        distance,
                        ..near
                    });
                    break;
                }
            }
        }
        hits.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then(a.collider.cmp(&b.collider))
        });
        hits
    }

    /// Damages and pushes everything in range that fixed geometry does not
    /// hide. Reports one entry per body or bodiless collider.
    pub fn explode(
        &mut self,
        center: Vec3,
        radius: f32,
        impulse: f32,
        filter: &QueryFilter<'_>,
    ) -> Vec<BlastHit> {
        let mut hits: Vec<BlastHit> = Vec::new();
        if !(center.is_finite() && radius.is_finite() && radius > 0.0 && impulse.is_finite()) {
            return hits;
        }
        for id in self.overlap_shape(&Shape::sphere(radius), Pose::at(center), filter) {
            let Some(collider) = self.collider(id) else {
                continue;
            };
            let body = collider.body();
            let only = |other: ColliderId, _: &super::Collider| other == id;
            let single = QueryFilter {
                predicate: Some(&only),
                ..*filter
            };
            let Some(near) = self.closest_point(center, radius, &single) else {
                continue;
            };
            let distance = if near.inside { 0.0 } else { near.distance };
            let falloff = (1.0 - distance / radius).clamp(0.0, 1.0);
            // Only things that do not move under forces give cover.
            let cover = |other: ColliderId, c: &super::Collider| {
                other != id
                    && (body.is_none() || c.body() != body)
                    && c.body()
                        .and_then(|b| self.body(b))
                        .is_none_or(|b| b.kind() != BodyKind::Dynamic)
            };
            let walls = QueryFilter::new(filter.collision).matching(&cover);
            let bounds = collider.bounds();
            let (middle, half) = (bounds.center(), bounds.size() * 0.4);
            let samples = [
                Vec3::ZERO,
                Vec3::X,
                -Vec3::X,
                Vec3::Y,
                -Vec3::Y,
                Vec3::Z,
                -Vec3::Z,
            ];
            let clear = samples
                .iter()
                .filter(|&&offset| {
                    self.raycast_with(center, middle + half * offset, &walls)
                        .is_none()
                })
                .count();
            let exposure = clear as f32 / samples.len() as f32;
            let hit = BlastHit {
                collider: id,
                body,
                position: near.position,
                falloff,
                exposure,
                impulse: Vec3::ZERO,
            };
            match hits.iter_mut().find(|h| body.is_some() && h.body == body) {
                Some(found) => {
                    if falloff * exposure > found.falloff * found.exposure {
                        *found = hit;
                    }
                }
                None => hits.push(hit),
            }
        }
        for hit in &mut hits {
            let Some(id) = hit.body else {
                continue;
            };
            let Some(body) = self.body(id).filter(|b| b.kind() == BodyKind::Dynamic) else {
                continue;
            };
            let strength = impulse * hit.falloff * hit.exposure;
            if strength == 0.0 {
                continue;
            }
            hit.impulse = (body.center_of_mass() - center).normalize_or(Vec3::Y) * strength;
            self.apply_impulse_at(id, hit.impulse, hit.position);
        }
        hits
    }

    /// Samples a ballistic arc until it meets something.
    pub fn predict_path(
        &self,
        from: Vec3,
        velocity: Vec3,
        seconds: f32,
        steps: usize,
        filter: &QueryFilter<'_>,
    ) -> (Vec<Vec3>, Option<RayHit>) {
        let mut points = Vec::from([from]);
        if !(from.is_finite() && velocity.is_finite() && seconds.is_finite() && seconds > 0.0) {
            return (points, None);
        }
        let mut previous = from;
        for i in 1..=steps.min(10_000) {
            let t = i as f32 * seconds;
            let next = from + velocity * t + self.gravity * (0.5 * t * t);
            if let Some(hit) = self.raycast_with(previous, next, filter) {
                points.push(hit.position);
                return (points, Some(hit));
            }
            points.push(next);
            previous = next;
        }
        (points, None)
    }
}
