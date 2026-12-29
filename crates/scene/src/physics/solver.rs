//! Soft contacts solved over substeps, after Catto's "soft step". Body 0 of
//! the solver set stands for everything immovable.

use alloc::vec::Vec;
use core::f32::consts::PI;

use super::contact::Manifold;
use crate::{Mat3, Quat, Vec3};

#[derive(Clone, Copy)]
pub(super) struct SolverBody {
    pub velocity: Vec3,
    pub angular: Vec3,
    /// Motion of the center of mass since the start of the tick.
    pub moved: Vec3,
    pub turned: Quat,
    pub inverse_mass: Vec3,
    pub inverse_inertia: Mat3,
    /// Center of mass and orientation at the start of the tick.
    pub center: Vec3,
    pub rotation: Quat,
}

impl SolverBody {
    pub const FIXED: Self = Self {
        velocity: Vec3::ZERO,
        angular: Vec3::ZERO,
        moved: Vec3::ZERO,
        turned: Quat::IDENTITY,
        inverse_mass: Vec3::ZERO,
        inverse_inertia: Mat3::ZERO,
        center: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };

    pub fn velocity_at(&self, arm: Vec3) -> Vec3 {
        self.velocity + self.angular.cross(arm)
    }

    pub fn apply(&mut self, impulse: Vec3, arm: Vec3) {
        self.velocity += impulse * self.inverse_mass;
        self.angular += self.inverse_inertia * arm.cross(impulse);
    }

    /// Inverse effective mass along `direction` at `arm`.
    pub fn compliance(&self, arm: Vec3, direction: Vec3) -> f32 {
        let turn = arm.cross(direction);
        (direction * self.inverse_mass).dot(direction) + turn.dot(self.inverse_inertia * turn)
    }
}

/// Bias, mass scale and impulse scale of a soft constraint.
#[derive(Clone, Copy)]
pub(super) struct Softness {
    pub bias: f32,
    pub mass: f32,
    pub impulse: f32,
}

impl Softness {
    pub fn new(hertz: f32, damping: f32, step: f32) -> Self {
        let omega = 2.0 * PI * hertz;
        let a1 = 2.0 * damping + step * omega;
        let a2 = step * omega * a1;
        let a3 = 1.0 / (1.0 + a2);
        Self {
            bias: omega / a1,
            mass: a2 * a3,
            impulse: a3,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Point {
    arm_a: Vec3,
    arm_b: Vec3,
    /// Separation with the anchor offset removed.
    base: f32,
    normal_mass: f32,
    tangent_mass: [f32; 2],
    approach: f32,
    normal: f32,
    tangent: [f32; 2],
    total: f32,
    peak: f32,
}

pub(super) struct ContactConstraint {
    pub a: usize,
    pub b: usize,
    /// Index into the world's contact list.
    pub contact: usize,
    normal: Vec3,
    tangents: [Vec3; 2],
    friction: f32,
    restitution: f32,
    /// Rolling resistance times the radius of the round shape.
    rolling: f32,
    /// A lone capsule or cylinder only rolls about its length, so tipping
    /// over is free.
    rolling_axis: Option<Vec3>,
    /// Accumulated rolling resistance impulse of this substep sequence.
    roll: Vec3,
    stiff: bool,
    points: [Point; 4],
    count: usize,
}

/// Impulses carried between ticks for one manifold.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Impulses {
    pub normal: [f32; 4],
    /// World-space friction impulse, reprojected onto the new tangent plane.
    pub friction: [Vec3; 4],
    /// Normal impulse delivered over the whole tick.
    pub total: f32,
    pub peak: f32,
}

impl ContactConstraint {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        bodies: &[SolverBody],
        (a, b): (usize, usize),
        contact: usize,
        manifold: &Manifold,
        friction: f32,
        restitution: f32,
        (rolling, rolling_axis): (f32, Option<Vec3>),
        previous: &Impulses,
    ) -> Self {
        let normal = manifold.normal;
        let side = if normal.0.abs() < 0.6 {
            Vec3::X
        } else {
            Vec3::Z
        };
        let first = (side - normal * normal.dot(side)).normalize_or(Vec3::Y);
        let tangents = [first, normal.cross(first)];
        let (body_a, body_b) = (&bodies[a], &bodies[b]);
        let mut points = [Point::default(); 4];
        for (i, source) in manifold.points().iter().enumerate() {
            let arm_a = source.position - body_a.center;
            let arm_b = source.position - body_b.center;
            let mass = |direction: Vec3| {
                let k = body_a.compliance(arm_a, direction) + body_b.compliance(arm_b, direction);
                if k > 0.0 {
                    1.0 / k
                } else {
                    0.0
                }
            };
            let relative = body_b.velocity_at(arm_b) - body_a.velocity_at(arm_a);
            points[i] = Point {
                arm_a,
                arm_b,
                base: source.separation - (arm_b - arm_a).dot(normal),
                normal_mass: mass(normal),
                tangent_mass: tangents.map(mass),
                approach: relative.dot(normal),
                normal: previous.normal[i],
                tangent: tangents.map(|t| previous.friction[i].dot(t)),
                total: 0.0,
                peak: 0.0,
            };
        }
        Self {
            a,
            b,
            contact,
            normal,
            tangents,
            friction,
            restitution,
            rolling,
            rolling_axis,
            roll: Vec3::ZERO,
            stiff: a == 0 || b == 0,
            points,
            count: manifold.count,
        }
    }

    pub fn warm_start(&self, bodies: &mut [SolverBody]) {
        let mut a = bodies[self.a];
        let mut b = bodies[self.b];
        for point in &self.points[..self.count] {
            let impulse = self.normal * point.normal
                + self.tangents[0] * point.tangent[0]
                + self.tangents[1] * point.tangent[1];
            a.apply(-impulse, point.arm_a);
            b.apply(impulse, point.arm_b);
        }
        a.angular -= a.inverse_inertia * self.roll;
        b.angular += b.inverse_inertia * self.roll;
        bodies[self.a] = a;
        bodies[self.b] = b;
    }

    /// `soft` and `stiff` apply between moving bodies and against fixed ones.
    /// Without them the pass relaxes velocities with no position correction.
    pub fn solve(
        &mut self,
        bodies: &mut [SolverBody],
        step: f32,
        softness: Option<(Softness, Softness)>,
        max_push: f32,
    ) {
        let mut a = bodies[self.a];
        let mut b = bodies[self.b];
        let normal = self.normal;
        for point in &mut self.points[..self.count] {
            let offset =
                b.moved - a.moved + b.turned.rotate(point.arm_b) - a.turned.rotate(point.arm_a);
            let separation = point.base + offset.dot(normal);
            let (bias, mass_scale, impulse_scale) = if separation > 0.0 {
                (separation / step, 1.0, 0.0)
            } else if let Some((soft, stiff)) = softness {
                let s = if self.stiff { stiff } else { soft };
                ((s.bias * separation).max(-max_push), s.mass, s.impulse)
            } else {
                (0.0, 1.0, 0.0)
            };
            let speed = (b.velocity_at(point.arm_b) - a.velocity_at(point.arm_a)).dot(normal);
            let delta =
                -point.normal_mass * mass_scale * (speed + bias) - impulse_scale * point.normal;
            let total = (point.normal + delta).max(0.0);
            let impulse = normal * (total - point.normal);
            point.normal = total;
            a.apply(-impulse, point.arm_a);
            b.apply(impulse, point.arm_b);
        }
        if self.rolling > 0.0 {
            self.resist_rolling(&mut a, &mut b);
        }
        for point in &mut self.points[..self.count] {
            // An unloaded point has no friction to apply or take back.
            if point.normal == 0.0 && point.tangent == [0.0; 2] {
                continue;
            }
            let relative = b.velocity_at(point.arm_b) - a.velocity_at(point.arm_a);
            let mut next: [f32; 2] = core::array::from_fn(|i| {
                point.tangent[i] - point.tangent_mass[i] * relative.dot(self.tangents[i])
            });
            let limit = self.friction * point.normal;
            let length = libm::sqrtf(next[0] * next[0] + next[1] * next[1]);
            if length > limit {
                let scale = if length > 0.0 { limit / length } else { 0.0 };
                next = next.map(|v| v * scale);
            }
            let impulse = self.tangents[0] * (next[0] - point.tangent[0])
                + self.tangents[1] * (next[1] - point.tangent[1]);
            point.tangent = next;
            a.apply(-impulse, point.arm_a);
            b.apply(impulse, point.arm_b);
        }
        bodies[self.a] = a;
        bodies[self.b] = b;
    }

    /// A friction-like torque against rolling, bounded by the load.
    fn resist_rolling(&mut self, a: &mut SolverBody, b: &mut SolverBody) {
        let allowed = |v: Vec3| {
            let v = match self.rolling_axis {
                Some(axis) => axis * v.dot(axis),
                None => v,
            };
            v - self.normal * v.dot(self.normal)
        };
        let spin = allowed(b.angular - a.angular);
        let along = spin.dot(a.inverse_inertia * spin + b.inverse_inertia * spin);
        let mut next = self.roll;
        if along > 0.0 {
            next -= spin * (spin.dot(spin) / along);
        }
        let load: f32 = self.points[..self.count].iter().map(|p| p.normal).sum();
        let limit = self.rolling * load;
        let length = next.length();
        if length > limit {
            next = next * (limit / length);
        }
        let impulse = next - self.roll;
        self.roll = next;
        a.angular -= a.inverse_inertia * impulse;
        b.angular += b.inverse_inertia * impulse;
    }

    /// Accumulates the impulse of a finished substep.
    pub fn record(&mut self) {
        for point in &mut self.points[..self.count] {
            point.total += point.normal;
            point.peak = point.peak.max(point.normal);
        }
    }

    pub fn restitute(&mut self, bodies: &mut [SolverBody], threshold: f32) {
        if self.restitution == 0.0 {
            return;
        }
        let mut a = bodies[self.a];
        let mut b = bodies[self.b];
        // Sweep twice so a flat face bounces evenly.
        for _ in 0..2 {
            for point in &mut self.points[..self.count] {
                if point.approach > -threshold || point.peak == 0.0 {
                    continue;
                }
                let speed =
                    (b.velocity_at(point.arm_b) - a.velocity_at(point.arm_a)).dot(self.normal);
                let delta = -point.normal_mass * (speed + self.restitution * point.approach);
                let total = (point.normal + delta).max(0.0);
                let impulse = self.normal * (total - point.normal);
                point.total += total - point.normal;
                point.normal = total;
                point.peak = point.peak.max(total);
                a.apply(-impulse, point.arm_a);
                b.apply(impulse, point.arm_b);
            }
        }
        bodies[self.a] = a;
        bodies[self.b] = b;
    }

    pub fn impulses(&self) -> Impulses {
        let mut result = Impulses::default();
        for (i, point) in self.points[..self.count].iter().enumerate() {
            result.normal[i] = point.normal;
            result.friction[i] =
                self.tangents[0] * point.tangent[0] + self.tangents[1] * point.tangent[1];
            result.total += point.total;
            result.peak = result.peak.max(point.peak);
        }
        result
    }
}

/// Union-find over solver bodies for island sleeping.
pub(super) struct Islands(Vec<u32>);

impl Islands {
    pub fn new(count: usize) -> Self {
        Self((0..count as u32).collect())
    }

    pub fn root(&mut self, mut index: usize) -> usize {
        while self.0[index] as usize != index {
            self.0[index] = self.0[self.0[index] as usize];
            index = self.0[index] as usize;
        }
        index
    }

    pub fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a.max(b)] = a.min(b) as u32;
    }
}
