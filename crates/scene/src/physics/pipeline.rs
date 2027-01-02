//! One fixed tick: broad phase, contacts, islands, solving and events.

mod finish;

mod manifolds;

use manifolds::{carry, Origin};
pub(super) use manifolds::{Contact, Touch};

use alloc::vec::Vec;

use super::{
    contact::{self, Manifold, Scratch},
    query::{cast_collider, core_overlaps},
    solver::{ContactConstraint, Impulses, Islands, Softness, SolverBody},
    tree,
    Aabb, BodyId, BodyKind, Collider, ColliderId, ColliderKind, ContactEvent, ContactPhase,
    OverlapEvent, PhysicsWorld, Pose, Shape, TriggerPhase,
};
use crate::Vec3;

/// Tuning of the rigid body solver. Distances assume meters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimulationSettings {
    pub substeps: u32,
    /// Contacts are created this far before surfaces touch.
    pub contact_margin: f32,
    pub contact_hertz: f32,
    pub contact_damping: f32,
    /// Fastest speed at which overlaps are pushed apart.
    pub max_push_speed: f32,
    /// Slower impacts do not bounce.
    pub restitution_threshold: f32,
    pub sleep_linear_speed: f32,
    pub sleep_angular_speed: f32,
    pub sleep_delay: f32,
}

impl Default for SimulationSettings {
    fn default() -> Self {
        Self {
            substeps: 4,
            contact_margin: 0.02,
            contact_hertz: 30.0,
            contact_damping: 10.0,
            max_push_speed: 3.0,
            restitution_threshold: 1.0,
            sleep_linear_speed: 0.05,
            sleep_angular_speed: 0.05,
            sleep_delay: 0.5,
        }
    }
}

const MAX_SPEED: f32 = 1.0e4;
const MAX_TURN_PER_SUBSTEP: f32 = 0.8;

impl PhysicsWorld {
    /// Advances rigid bodies by one fixed step and refreshes events.
    /// Non-positive or non-finite steps do nothing.
    pub fn simulate(&mut self, seconds: f32) {
        if !(seconds.is_finite() && seconds > 0.0 && (seconds * MAX_SPEED).is_finite()) {
            return;
        }
        self.contact_events = core::mem::take(&mut self.pending_contacts);
        self.trigger_events = core::mem::take(&mut self.pending_triggers);
        self.joint_events.clear();
        self.begin_tick(seconds);
        self.apply_volumes(seconds);
        let contacts = self.find_contacts(seconds);
        self.contacts = contacts;
        self.wake_islands();
        self.solve(seconds);
        self.report_contacts();
        self.report_triggers();
    }

    /// Solid contacts that started, continued or ended in the last step,
    /// in handle order after any caused by removals.
    pub fn contact_events(&self) -> &[ContactEvent] {
        &self.contact_events
    }

    /// Trigger overlaps with moving bodies found by the last step.
    pub fn trigger_events(&self) -> &[OverlapEvent] {
        &self.trigger_events
    }

    fn begin_tick(&mut self, seconds: f32) {
        let mut moved = Vec::new();
        for (slot, body) in self.bodies.iter_mut() {
            body.previous = body.pose;
            if body.desc.kind != BodyKind::Kinematic {
                continue;
            }
            if let Some(target) = body.target {
                let delta = target.rotation * body.pose.rotation.conjugate();
                let sign = if delta.3 < 0.0 { -1.0 } else { 1.0 };
                let axis = Vec3(delta.0, delta.1, delta.2) * sign;
                let sine = axis.length();
                let angle = 2.0 * libm::atan2f(sine, delta.3 * sign);
                body.angular_velocity = axis.normalize_or(Vec3::ZERO) * (angle / seconds);
                let start = body.center_of_mass();
                let end = target.transform_point(body.local_center);
                body.velocity = (end - start) / seconds;
                body.driven = true;
                body.wake();
            } else if body.driven {
                body.velocity = Vec3::ZERO;
                body.angular_velocity = Vec3::ZERO;
                body.driven = false;
                moved.push(BodyId::from_slot(slot));
            }
        }
        // Whatever rode a platform that just stopped needs to settle.
        for id in moved {
            self.wake_touching(id);
        }
    }

    /// Awake dynamic bodies and moving kinematic ones.
    fn is_active(&self, id: Option<BodyId>) -> bool {
        id.and_then(|id| self.body(id))
            .is_some_and(|b| match b.desc.kind {
                BodyKind::Static => false,
                BodyKind::Kinematic => b.velocity != Vec3::ZERO || b.angular_velocity != Vec3::ZERO,
                BodyKind::Dynamic => !b.sleeping,
            })
    }

    fn is_dynamic(&self, id: Option<BodyId>) -> bool {
        id.and_then(|id| self.body(id))
            .is_some_and(|b| b.is_dynamic())
    }

    /// How far any point of the collider can travel in one step.
    fn reach(&self, c: &Collider, seconds: f32) -> f32 {
        let Some(body) = c.body.and_then(|id| self.body(id)) else {
            return 0.0;
        };
        if body.sleeping {
            return 0.0;
        }
        let size = c.bounds.size();
        let spin = body.angular_velocity.length() * size.length() * 0.5;
        let fall = if body.is_dynamic() {
            self.gravity.length() * body.desc.gravity_scale.abs() * seconds
        } else {
            0.0
        };
        ((body.velocity.length() + spin + fall) * seconds).min(MAX_SPEED * seconds)
    }

    fn candidate_pairs(&mut self, seconds: f32) -> Vec<(ColliderId, ColliderId)> {
        let margin = self.settings.contact_margin;
        let mut active = Vec::new();
        for (id, c) in self.colliders() {
            if c.kind == ColliderKind::Solid && !c.disabled && self.is_active(c.body) {
                active.push((id, self.reach(c, seconds)));
            }
        }
        let mut pairs = Vec::new();
        for &(id, reach) in &active {
            let Some(c) = self.collider(id) else {
                continue;
            };
            // Other bodies may approach too, so the area covers their motion.
            let area = c.bounds.inflated(margin + reach);
            self.tree.query(area, |index| {
                let other = ColliderId::from_slot((index, self.colliders.generation(index)));
                let Some(o) = self.collider(other) else {
                    return;
                };
                let movable = self.is_dynamic(c.body) || self.is_dynamic(o.body);
                if other == id
                    || o.kind != ColliderKind::Solid
                    || o.disabled
                    || !movable
                    || (c.body.is_some() && c.body == o.body)
                    || !c.filter.matches(o.filter)
                    || self.joint_blocks(c.body, o.body)
                {
                    return;
                }
                pairs.push((id.min(other), id.max(other)));
            });
        }
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    }

    fn find_contacts(&mut self, seconds: f32) -> Vec<Contact> {
        let pairs = self.candidate_pairs(seconds);
        let mut previous = core::mem::take(&mut self.contacts);
        let mut result: Vec<Contact> = Vec::new();
        let mut scratch = Scratch::default();
        let mut manifolds = Vec::new();
        for (a, b) in pairs {
            let (Some(ca), Some(cb)) = (self.collider(a), self.collider(b)) else {
                continue;
            };
            let margin =
                self.settings.contact_margin + self.reach(ca, seconds) + self.reach(cb, seconds);
            if !ca.bounds.inflated(margin).overlaps(cb.bounds) {
                continue;
            }
            if !self.closing(ca, cb, seconds) {
                continue;
            }
            let first = previous.partition_point(|c| c.key < (a, b, 0));
            let existed = previous
                .get(first)
                .is_some_and(|c| (c.key.0, c.key.1) == (a, b));
            let faceted = |s: &Shape| matches!(s, Shape::Box { .. } | Shape::Hull(_));
            let keeps = faceted(&ca.shape) && faceted(&cb.shape);
            let mut origin = previous
                .get(first)
                .filter(|_| existed && keeps)
                .and_then(|c| c.origin);
            manifolds.clear();
            match origin.and_then(|o| o.follow(ca.world, cb.world)) {
                Some(kept) => manifolds.push(kept),
                None => {
                    contact::collide(
                        (&ca.shape, ca.world),
                        (&cb.shape, cb.world),
                        margin,
                        &mut scratch,
                        &mut manifolds,
                    );
                    origin = manifolds.first().filter(|_| keeps).map(|&manifold| Origin {
                        manifold,
                        a: ca.world,
                        b: cb.world,
                    });
                }
            }
            for manifold in &manifolds {
                if !self.passes_one_way(ca, cb, manifold, existed, seconds) {
                    continue;
                }
                let key = (a, b, manifold.sub);
                let impulses = previous
                    .binary_search_by_key(&key, |c| c.key)
                    .map_or_else(|_| Impulses::default(), |i| carry(&previous[i], manifold));
                result.push(Contact {
                    key,
                    manifold: *manifold,
                    impulses,
                    origin,
                });
            }
        }
        // Pairs at rest keep their manifolds, without being copied. Both lists
        // are in key order, which the stable sort merges in one pass.
        previous.retain(|contact| {
            let (a, b, _) = contact.key;
            match (self.collider(a), self.collider(b)) {
                (Some(a), Some(b)) => !self.is_active(a.body) && !self.is_active(b.body),
                _ => false,
            }
        });
        if result.is_empty() {
            return previous;
        }
        previous.append(&mut result);
        previous.sort_by_key(|c| c.key);
        previous
    }

    /// Whether the motion of two colliders can bring them together this step.
    /// A reach alone is a distance in every direction, which gives fast bodies
    /// contacts with everything around them, behind them included.
    fn closing(&self, a: &Collider, b: &Collider, seconds: f32) -> bool {
        // Turning, gravity and the margin can still close any side.
        let spare = |c: &Collider| {
            let Some(body) = c.body.and_then(|id| self.body(id)) else {
                return 0.0;
            };
            if body.sleeping {
                return 0.0;
            }
            let spin = body.angular_velocity.length() * c.bounds.size().length() * 0.5;
            let fall = if body.is_dynamic() {
                self.gravity.length() * body.desc.gravity_scale.abs() * seconds
            } else {
                0.0
            };
            (spin + fall) * seconds
        };
        let velocity = |c: &Collider| {
            c.body
                .and_then(|id| self.body(id))
                .filter(|body| !body.sleeping)
                .map_or(Vec3::ZERO, |body| body.velocity)
        };
        if !self.is_dynamic(a.body) || !self.is_dynamic(b.body) {
            return true;
        }
        let travel = (velocity(a) - velocity(b)) * seconds;
        let slack = self.settings.contact_margin + spare(a) + spare(b);
        // Slow pairs are not worth narrowing down.
        if travel.length() <= slack * 4.0 {
            return true;
        }
        // The box of `a`, moving relative to `b`, against the box of `b`.
        let half = a.bounds.size() * 0.5;
        let target = b.bounds.expanded(half).inflated(slack);
        tree::entry(target, a.bounds.center(), travel, 1.0).is_some()
    }

    /// A one-way surface only holds what arrives from its solid side.
    fn passes_one_way(
        &self,
        a: &Collider,
        b: &Collider,
        manifold: &Manifold,
        existed: bool,
        seconds: f32,
    ) -> bool {
        let velocity = |c: &Collider| {
            c.body
                .and_then(|id| self.body(id))
                .map_or(Vec3::ZERO, |b| b.velocity)
        };
        let allows = |platform: &Collider, other: &Collider, normal: Vec3| {
            let Some(up) = platform.one_way() else {
                return true;
            };
            if normal.dot(up) < 0.7 {
                return false;
            }
            let approach = (velocity(other) - velocity(platform)).dot(up);
            let depth = (approach.abs() * seconds * 1.5).max(0.05);
            existed || (approach <= 0.5 && manifold.deepest().separation >= -depth)
        };
        allows(a, b, manifold.normal) && allows(b, a, -manifold.normal)
    }

    /// Wakes every island that has an awake member or is being moved.
    fn wake_islands(&mut self) {
        let mut islands = Islands::new(self.bodies.capacity());
        let mut stirred = Vec::new();
        let mut link = |world: &Self, a: Option<BodyId>, b: Option<BodyId>| {
            let dynamic = |id: Option<BodyId>| world.is_dynamic(id).then_some(id).flatten();
            match (dynamic(a), dynamic(b)) {
                (Some(a), Some(b)) => islands.join(a.index(), b.index()),
                (Some(only), None) if world.is_active(b) => stirred.push(only.index()),
                (None, Some(only)) if world.is_active(a) => stirred.push(only.index()),
                _ => {}
            }
        };
        for contact in &self.contacts {
            let (a, b, _) = contact.key;
            let body = |id| self.collider(id).and_then(|c| c.body);
            link(self, body(a), body(b));
        }
        for (a, b) in self.joint_pairs() {
            link(self, Some(a), Some(b));
        }
        let mut awake = alloc::vec![false; self.bodies.capacity()];
        for (slot, body) in self.bodies.iter() {
            if body.is_dynamic() && !body.sleeping {
                awake[islands.root(slot.0 as usize)] = true;
            }
        }
        for index in stirred {
            awake[islands.root(index)] = true;
        }
        for (slot, body) in self.bodies.iter_mut() {
            if body.is_dynamic() && body.sleeping && awake[islands.root(slot.0 as usize)] {
                body.wake();
            }
        }
    }

    fn solve(&mut self, seconds: f32) {
        let settings = self.settings;
        let substeps = settings.substeps.clamp(1, 64);
        let step = seconds / substeps as f32;

        // Body 0 is the immovable world.
        let mut bodies = alloc::vec![SolverBody::FIXED];
        let mut index = alloc::vec![0usize; self.bodies.capacity()];
        let mut owners = Vec::new();
        let mut accelerations = Vec::new();
        for (slot, body) in self.bodies.iter() {
            let dynamic = body.is_dynamic();
            if !self.is_active(Some(BodyId::from_slot(slot))) {
                continue;
            }
            index[slot.0 as usize] = bodies.len();
            owners.push(BodyId::from_slot(slot));
            let inverse_inertia = body.world_inverse_inertia();
            let acceleration = if dynamic {
                let linear =
                    self.gravity * body.desc.gravity_scale + body.force * body.inverse_mass;
                body.locked_velocity(linear, inverse_inertia * body.torque)
            } else {
                (Vec3::ZERO, Vec3::ZERO)
            };
            accelerations.push((
                acceleration,
                if dynamic {
                    1.0 / (1.0 + step * body.desc.linear_damping)
                } else {
                    1.0
                },
                if dynamic {
                    1.0 / (1.0 + step * body.desc.angular_damping)
                } else {
                    1.0
                },
            ));
            bodies.push(SolverBody {
                velocity: body.velocity,
                angular: body.angular_velocity,
                inverse_mass: body.linear_factor(),
                inverse_inertia,
                center: body.center_of_mass(),
                rotation: body.pose.rotation,
                ..SolverBody::FIXED
            });
        }

        let solver_index = |world: &Self, id: ColliderId| {
            world
                .collider(id)
                .and_then(|c| c.body)
                .map_or(0, |b| index[b.index()])
        };
        let mut constraints = Vec::with_capacity(self.contacts.len());
        for (i, contact) in self.contacts.iter().enumerate() {
            let (a, b, _) = contact.key;
            let (ia, ib) = (solver_index(self, a), solver_index(self, b));
            let immovable = |i: usize| {
                bodies[i].inverse_mass == Vec3::ZERO
                    && bodies[i].inverse_inertia == crate::Mat3::ZERO
            };
            if immovable(ia) && immovable(ib) {
                continue;
            }
            let (Some(ca), Some(cb)) = (self.collider(a), self.collider(b)) else {
                continue;
            };
            constraints.push(ContactConstraint::new(
                &bodies,
                (ia, ib),
                i,
                &contact.manifold,
                libm::sqrtf(ca.friction * cb.friction),
                ca.restitution.max(cb.restitution),
                rolling(ca, cb),
                &contact.impulses,
            ));
        }
        let mut joints = self.prepare_joints(&bodies, &index, step);

        let hertz = settings.contact_hertz.min(0.25 / step);
        let soft = Softness::new(hertz, settings.contact_damping, step);
        let stiff = Softness::new(hertz * 2.0, settings.contact_damping, step);
        let turn_limit = MAX_TURN_PER_SUBSTEP / step;
        for _ in 0..substeps {
            for (body, (acceleration, linear, angular)) in
                bodies[1..].iter_mut().zip(&accelerations)
            {
                body.velocity = (body.velocity + acceleration.0 * step) * *linear;
                body.angular = (body.angular + acceleration.1 * step) * *angular;
            }
            for joint in &mut joints {
                joint.warm_start(&mut bodies);
            }
            for constraint in &constraints {
                constraint.warm_start(&mut bodies);
            }
            for joint in &mut joints {
                joint.solve(&mut bodies, step, true);
            }
            for constraint in &mut constraints {
                constraint.solve(
                    &mut bodies,
                    step,
                    Some((soft, stiff)),
                    settings.max_push_speed,
                );
            }
            for body in &mut bodies[1..] {
                let speed = body.velocity.length();
                if speed > MAX_SPEED {
                    body.velocity = body.velocity * (MAX_SPEED / speed);
                }
                let spin = body.angular.length();
                if spin > turn_limit {
                    body.angular = body.angular * (turn_limit / spin);
                }
                body.moved += body.velocity * step;
                body.turned = body.turned.integrate(body.angular, step);
            }
            for joint in &mut joints {
                joint.solve(&mut bodies, step, false);
                joint.record();
            }
            for constraint in &mut constraints {
                constraint.solve(&mut bodies, step, None, settings.max_push_speed);
                constraint.record();
            }
        }
        for constraint in &mut constraints {
            constraint.restitute(&mut bodies, settings.restitution_threshold);
        }
        for contact in &mut self.contacts {
            contact.impulses.total = 0.0;
            contact.impulses.peak = 0.0;
        }
        for constraint in &constraints {
            self.contacts[constraint.contact].impulses = constraint.impulses();
        }
        self.finish_joints(joints);
        self.write_back(&owners, &bodies, seconds);
        self.sweep_fast_bodies(&owners);
        for &id in &owners {
            self.refresh_colliders(id);
        }
        self.update_sleep(seconds);
    }

    fn write_back(&mut self, owners: &[BodyId], bodies: &[SolverBody], seconds: f32) {
        for (&id, solved) in owners.iter().zip(&bodies[1..]) {
            let Some(body) = self.bodies.get_mut(id.slot()) else {
                continue;
            };
            body.force = Vec3::ZERO;
            body.torque = Vec3::ZERO;
            if let Some(target) = body.target.take() {
                body.pose = target;
                continue;
            }
            let rotation = (solved.turned * solved.rotation).normalized();
            let center = solved.center + solved.moved;
            let pose = Pose::new(center - rotation.rotate(body.local_center), rotation);
            let (velocity, angular) = if body.is_dynamic() {
                body.locked_velocity(solved.velocity, solved.angular)
            } else {
                // Constant-velocity kinematic bodies keep what they were given.
                (body.velocity, body.angular_velocity)
            };
            let pose = if body.is_dynamic() {
                pose
            } else {
                let rotation = body.pose.rotation.integrate(angular, seconds);
                Pose::new(
                    solved.center + velocity * seconds - rotation.rotate(body.local_center),
                    rotation,
                )
            };
            if pose.is_valid() && velocity.is_finite() && angular.is_finite() {
                body.pose = pose;
                body.velocity = velocity;
                body.angular_velocity = angular;
            } else {
                body.velocity = Vec3::ZERO;
                body.angular_velocity = Vec3::ZERO;
            }
        }
    }
}

/// Resisting torque per unit of normal force for a contact of round shapes,
/// with the only axis it acts about when a single long shape is involved.
fn rolling(a: &Collider, b: &Collider) -> (f32, Option<Vec3>) {
    let round = |c: &Collider| {
        let axis = || Some(c.world.rotation.rotate(Vec3::Y));
        match &c.shape {
            Shape::Sphere { radius } => Some((*radius, None)),
            Shape::Capsule { radius, .. } => Some((*radius, axis())),
            Shape::Hull(hull) => hull.roll_radius.map(|radius| (radius, axis())),
            _ => None,
        }
    };
    let (radius, axis) = match (round(a), round(b)) {
        (Some(a), Some(b)) => (a.0.min(b.0), None),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => return (0.0, None),
    };
    (libm::sqrtf(a.rolling * b.rolling) * radius, axis)
}
