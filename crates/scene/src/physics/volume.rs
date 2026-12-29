//! Regions that change the forces on dynamic bodies, attached to triggers.

use alloc::vec::Vec;

use super::{
    contact, query::core_overlaps, shape::bounded, BodyId, Collider, ColliderId, ColliderKind,
    PhysicsWorld, Shape,
};
use crate::Vec3;

/// What a trigger does to the dynamic bodies inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ForceVolume {
    /// Replaces gravity with this acceleration.
    Gravity(Vec3),
    /// Replaces gravity with a pull of `acceleration` toward `center`.
    PointGravity { center: Vec3, acceleration: f32 },
    /// Drags bodies toward the air velocity at `drag` per second.
    Wind { velocity: Vec3, drag: f32 },
    /// A fluid filling the trigger up to its top, against gravity. Bodies less
    /// dense than `density` float.
    Buoyancy {
        density: f32,
        linear_drag: f32,
        angular_drag: f32,
    },
}

impl ForceVolume {
    fn is_valid(self) -> bool {
        let amount = |v: f32| v.is_finite() && v >= 0.0;
        match self {
            Self::Gravity(g) => bounded(g),
            Self::PointGravity {
                center,
                acceleration,
            } => bounded(center) && acceleration.is_finite(),
            Self::Wind { velocity, drag } => bounded(velocity) && amount(drag),
            Self::Buoyancy {
                density,
                linear_drag,
                angular_drag,
            } => amount(density) && amount(linear_drag) && amount(angular_drag),
        }
    }
}

struct Push {
    body: BodyId,
    force: Vec3,
    torque: Vec3,
    linear_drag: f32,
    angular_drag: f32,
}

/// Submerged volume and its centroid, sampled on a grid.
fn submerged(c: &Collider, surface: f32, up: Vec3, area: &Collider) -> Option<(f32, Vec3)> {
    const CELLS: usize = 4;
    let volume = c.shape.mass_properties(1.0).mass;
    let local = c.shape.aabb(super::Pose::IDENTITY);
    let cell = local.size() / CELLS as f32;
    let span = c.bounds.size().length() / CELLS as f32 * 0.5;
    let mut core = Vec::new();
    let mut scratch = Vec::new();
    let (mut inside, mut wet, mut weighted) = (0.0_f32, 0.0_f32, Vec3::ZERO);
    for i in 0..CELLS * CELLS * CELLS {
        let at = |index: usize, size: f32| (index as f32 + 0.5) * size;
        let point = local.min
            + Vec3(
                at(i % CELLS, cell.0),
                at(i / CELLS % CELLS, cell.1),
                at(i / (CELLS * CELLS), cell.2),
            );
        let world = c.world.transform_point(point);
        if !matches!(c.shape, Shape::Box { .. }) {
            let radius = contact::core_points(&c.shape, c.world, &mut core);
            if !core_overlaps(&[world], 0.0, c, &mut scratch) && radius >= 0.0 {
                continue;
            }
        }
        inside += 1.0;
        let level = up.dot(world);
        let reach = area.bounds.closest_point(world) - world;
        if (reach - up * reach.dot(up)).length() > 1.0e-4 {
            continue;
        }
        let share = ((surface - level) / span.max(1.0e-6) * 0.5 + 0.5).clamp(0.0, 1.0);
        wet += share;
        weighted += world * share;
    }
    (inside > 0.0 && wet > 0.0).then(|| (volume * wet / inside, weighted / wet))
}

impl PhysicsWorld {
    /// Attaches or removes the effect of a trigger collider.
    pub fn set_force_volume(&mut self, id: ColliderId, volume: Option<ForceVolume>) -> bool {
        if volume.is_some_and(|v| !v.is_valid()) {
            return false;
        }
        let Some(collider) = self.colliders.get_mut(id.slot()) else {
            return false;
        };
        if collider.kind != ColliderKind::Trigger {
            return false;
        }
        collider.volume = volume;
        let bounds = collider.bounds;
        self.wake_area(bounds);
        true
    }

    pub(super) fn apply_volumes(&mut self, seconds: f32) {
        let mut pushes = Vec::new();
        let up = (-self.gravity).normalize_or(Vec3::Y);
        let mut core = Vec::new();
        let mut scratch = Vec::new();
        for (_, area) in self.colliders() {
            let Some(volume) = area.volume.filter(|_| !area.disabled) else {
                continue;
            };
            if !area.shape.is_convex() {
                continue;
            }
            let radius = contact::core_points(&area.shape, area.world, &mut core);
            let surface = core.iter().fold(f32::MIN, |high, p| high.max(up.dot(*p))) + radius;
            let mut inside = Vec::new();
            self.tree.query(area.bounds, |index| {
                let id = ColliderId::from_slot((index, self.colliders.generation(index)));
                let Some(c) = self.collider(id) else {
                    return;
                };
                let awake = c
                    .body
                    .and_then(|b| self.body(b))
                    .is_some_and(|b| b.is_dynamic() && !b.is_sleeping());
                if awake
                    && c.kind == ColliderKind::Solid
                    && area.filter.matches(c.filter)
                    && core_overlaps(&core, radius, c, &mut scratch)
                {
                    inside.push(id);
                }
            });
            inside.sort_unstable();
            let mut seen = Vec::new();
            for id in inside {
                let Some((c, body_id)) = self.collider(id).and_then(|c| Some((c, c.body?))) else {
                    continue;
                };
                let Some(body) = self.body(body_id) else {
                    continue;
                };
                let first = !seen.contains(&body_id);
                seen.push(body_id);
                let weight = body.mass() * body.desc.gravity_scale;
                let mut push = Push {
                    body: body_id,
                    force: Vec3::ZERO,
                    torque: Vec3::ZERO,
                    linear_drag: 0.0,
                    angular_drag: 0.0,
                };
                match volume {
                    ForceVolume::Gravity(g) if first => push.force = (g - self.gravity) * weight,
                    ForceVolume::PointGravity {
                        center,
                        acceleration,
                    } if first => {
                        let pull = (center - body.center_of_mass()).normalize_or(Vec3::ZERO)
                            * acceleration;
                        push.force = (pull - self.gravity) * weight;
                    }
                    ForceVolume::Wind { velocity, drag } if first => {
                        push.force = (velocity - body.linear_velocity()) * (drag * body.mass());
                    }
                    ForceVolume::Buoyancy {
                        density,
                        linear_drag,
                        angular_drag,
                    } => {
                        let Some((volume, center)) = submerged(c, surface, up, area) else {
                            continue;
                        };
                        let total = c.shape.mass_properties(1.0).mass.max(1.0e-9);
                        let share = volume / total;
                        push.force = -self.gravity * (density * volume);
                        push.torque = (center - body.center_of_mass()).cross(push.force);
                        push.linear_drag = linear_drag * share;
                        push.angular_drag = angular_drag * share;
                    }
                    _ => continue,
                }
                pushes.push(push);
            }
        }
        for push in pushes {
            let Some(body) = self.bodies.get_mut(push.body.slot()) else {
                continue;
            };
            body.force += push.force;
            body.torque += push.torque;
            body.velocity = body.velocity / (1.0 + push.linear_drag * seconds);
            body.angular_velocity = body.angular_velocity / (1.0 + push.angular_drag * seconds);
        }
    }
}
