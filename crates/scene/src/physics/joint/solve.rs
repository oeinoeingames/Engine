//! The per-substep joint solver.

use super::*;

pub(in crate::physics) struct Prepared {
    pub(super) id: JointId,
    pub(super) joint: Joint,
    pub(super) a: usize,
    pub(super) b: usize,
    /// Center of mass and orientation of each body at the start of the tick.
    pub(super) base: [(Vec3, Quat); 2],
    pub(super) arms: [Vec3; 2],
    pub(super) soft: Softness,
    pub(super) total: f32,
}

/// Solves `k x = rhs`, ignoring directions nothing can move along.
pub(in crate::physics) fn solve3(mut k: Mat3, rhs: Vec3) -> Vec3 {
    if k.x.0 <= 1.0e-12 {
        k.x.0 = 1.0;
    }
    if k.y.1 <= 1.0e-12 {
        k.y.1 = 1.0;
    }
    if k.z.2 <= 1.0e-12 {
        k.z.2 = 1.0;
    }
    k.inverse() * rhs
}

pub(in crate::physics) fn invert(value: f32) -> f32 {
    if value > 1.0e-12 {
        1.0 / value
    } else {
        0.0
    }
}

pub(in crate::physics) fn twist_apply(a: &mut SolverBody, b: &mut SolverBody, impulse: Vec3) {
    a.angular -= a.inverse_inertia * impulse;
    b.angular += b.inverse_inertia * impulse;
}

pub(in crate::physics) fn linear_apply(
    a: &mut SolverBody,
    b: &mut SolverBody,
    impulse: Vec3,
    arms: [Vec3; 2],
) {
    a.apply(-impulse, arms[0]);
    b.apply(impulse, arms[1]);
}

/// A one-sided limit: `error >= 0` is satisfied. `speed` is its derivative.
#[allow(clippy::too_many_arguments)]
pub(in crate::physics) fn limit_impulse(
    error: f32,
    speed: f32,
    mass: f32,
    accumulated: &mut f32,
    soft: Softness,
    step: f32,
    bias: bool,
) -> f32 {
    let (push, mass_scale, impulse_scale) = if error > 0.0 {
        (error / step, 1.0, 0.0)
    } else if bias {
        (soft.bias * error, soft.mass, soft.impulse)
    } else {
        (0.0, 1.0, 0.0)
    };
    let delta = -mass * mass_scale * (speed + push) - impulse_scale * *accumulated;
    let total = (*accumulated + delta).max(0.0);
    let applied = total - *accumulated;
    *accumulated = total;
    applied
}

pub(in crate::physics) struct Frame {
    rotation_a: Quat,
    rotation_b: Quat,
    arm_a: Vec3,
    arm_b: Vec3,
    /// From anchor A to anchor B.
    gap: Vec3,
    axis: Vec3,
}

impl Prepared {
    pub(in crate::physics) fn frame(&self, a: &SolverBody, b: &SolverBody) -> Frame {
        let [(center_a, rotation_a), (center_b, rotation_b)] = self.base;
        let arm_a = a.turned.rotate(self.arms[0]);
        let arm_b = b.turned.rotate(self.arms[1]);
        let gap = (center_b - center_a) + (b.moved - a.moved) + arm_b - arm_a;
        let rotation_a = a.turned * rotation_a;
        Frame {
            rotation_a,
            rotation_b: b.turned * rotation_b,
            arm_a,
            arm_b,
            gap,
            axis: rotation_a.rotate(self.joint.axis_a),
        }
    }

    pub fn warm_start(&mut self, bodies: &mut [SolverBody]) {
        let (mut a, mut b) = (bodies[self.a], bodies[self.b]);
        let f = self.frame(&a, &b);
        let acc = self.joint.accumulated;
        match self.joint.desc.kind {
            JointKind::Fixed => {
                linear_apply(&mut a, &mut b, acc.point, [f.arm_a, f.arm_b]);
                twist_apply(&mut a, &mut b, acc.angular);
            }
            JointKind::Ball { .. } => {
                linear_apply(&mut a, &mut b, acc.point, [f.arm_a, f.arm_b]);
                let axis_b = f.rotation_b.rotate(self.joint.axis_b);
                let swing = f.axis.cross(axis_b).normalize_or(Vec3::ZERO);
                let twist = (f.axis + axis_b).normalize_or(f.axis);
                twist_apply(
                    &mut a,
                    &mut b,
                    swing * -acc.cone + twist * (acc.low - acc.high),
                );
            }
            JointKind::Hinge { .. } => {
                linear_apply(&mut a, &mut b, acc.point, [f.arm_a, f.arm_b]);
                let along = f.axis * (acc.low - acc.high + acc.motor);
                twist_apply(&mut a, &mut b, acc.angular + along);
            }
            JointKind::Slider { .. } => {
                let along = f.axis * (acc.low - acc.high + acc.motor);
                linear_apply(
                    &mut a,
                    &mut b,
                    acc.point + along,
                    [f.arm_a + f.gap, f.arm_b],
                );
                twist_apply(&mut a, &mut b, acc.angular);
            }
            JointKind::Distance { .. } => {
                let n = f.gap.normalize_or(Vec3::Y);
                let impulse = n * (acc.motor + acc.low - acc.high);
                linear_apply(&mut a, &mut b, impulse, [f.arm_a, f.arm_b]);
            }
        }
        bodies[self.a] = a;
        bodies[self.b] = b;
    }

    pub fn solve(&mut self, bodies: &mut [SolverBody], step: f32, bias: bool) {
        let (mut a, mut b) = (bodies[self.a], bodies[self.b]);
        let soft = self.soft;
        let kind = self.joint.desc.kind;
        match kind {
            JointKind::Fixed => {
                self.solve_orientation(&mut a, &mut b, bias);
                self.solve_point(&mut a, &mut b, bias);
            }
            JointKind::Ball { cone, twist } => {
                let f = self.frame(&a, &b);
                let axis_b = f.rotation_b.rotate(self.joint.axis_b);
                let inertia = a.inverse_inertia + b.inverse_inertia;
                let mass = |axis: Vec3| invert(axis.dot(inertia * axis));
                if let Some(cone) = cone {
                    let cross = f.axis.cross(axis_b);
                    let angle = libm::atan2f(cross.length(), f.axis.dot(axis_b));
                    let swing = cross.normalize_or(Vec3::ZERO);
                    if swing != Vec3::ZERO {
                        let speed = -(b.angular - a.angular).dot(swing);
                        let impulse = limit_impulse(
                            cone - angle,
                            speed,
                            mass(swing),
                            &mut self.joint.accumulated.cone,
                            soft,
                            step,
                            bias,
                        );
                        twist_apply(&mut a, &mut b, swing * -impulse);
                    }
                }
                if let Some(range) = twist {
                    // Remove the swing, then measure what is left around A's axis.
                    let unswung = Quat::from_arc(axis_b, f.axis) * f.rotation_b;
                    let angle = angle_about(
                        f.rotation_a.rotate(self.joint.side_a),
                        unswung.rotate(self.joint.side_b),
                        f.axis,
                    );
                    let axis = (f.axis + axis_b).normalize_or(f.axis);
                    self.solve_angle(&mut a, &mut b, axis, angle, range, step, bias);
                }
                self.solve_point(&mut a, &mut b, bias);
            }
            JointKind::Hinge { limit, motor } => {
                let f = self.frame(&a, &b);
                let axis_b = f.rotation_b.rotate(self.joint.axis_b);
                if let Some(motor) = motor {
                    let inertia = a.inverse_inertia + b.inverse_inertia;
                    let mass = invert(f.axis.dot(inertia * f.axis));
                    let angle = angle_about(
                        f.rotation_a.rotate(self.joint.side_a),
                        f.rotation_b.rotate(self.joint.side_b),
                        f.axis,
                    );
                    let speed =
                        (b.angular - a.angular).dot(f.axis) - reachable(motor, angle, limit, step);
                    let old = self.joint.accumulated.motor;
                    let strength = motor.max_force * step;
                    let total = (old - mass * speed).clamp(-strength, strength);
                    self.joint.accumulated.motor = total;
                    twist_apply(&mut a, &mut b, f.axis * (total - old));
                }
                if let Some(range) = limit {
                    let angle = angle_about(
                        f.rotation_a.rotate(self.joint.side_a),
                        f.rotation_b.rotate(self.joint.side_b),
                        f.axis,
                    );
                    self.solve_angle(&mut a, &mut b, f.axis, angle, range, step, bias);
                }
                // Keep the two axes aligned.
                let (p, q) = perpendiculars(f.axis);
                let error = f.axis.cross(axis_b);
                let inertia = a.inverse_inertia + b.inverse_inertia;
                let relative = b.angular - a.angular;
                let (scale, keep, gain) = if bias {
                    (soft.mass, soft.impulse, soft.bias)
                } else {
                    (1.0, 0.0, 0.0)
                };
                let rhs = [p, q].map(|n| n.dot(relative) + gain * n.dot(error));
                let [x, y] = solve2(
                    [p.dot(inertia * p), p.dot(inertia * q), q.dot(inertia * q)],
                    rhs,
                );
                let old = self.joint.accumulated.angular;
                let delta = (p * x + q * y) * -scale - (old - f.axis * f.axis.dot(old)) * keep;
                self.joint.accumulated.angular += delta;
                twist_apply(&mut a, &mut b, delta);
                self.solve_point(&mut a, &mut b, bias);
            }
            JointKind::Slider { limit, motor } => {
                self.solve_orientation(&mut a, &mut b, bias);
                let f = self.frame(&a, &b);
                let arms = [f.arm_a + f.gap, f.arm_b];
                let along = |a: &SolverBody, b: &SolverBody, n: Vec3| {
                    (b.velocity_at(arms[1]) - a.velocity_at(arms[0])).dot(n)
                };
                let mass = invert(a.compliance(arms[0], f.axis) + b.compliance(arms[1], f.axis));
                if let Some(motor) = motor {
                    let target = reachable(motor, f.gap.dot(f.axis), limit, step);
                    let speed = along(&a, &b, f.axis) - target;
                    let old = self.joint.accumulated.motor;
                    let strength = motor.max_force * step;
                    let total = (old - mass * speed).clamp(-strength, strength);
                    self.joint.accumulated.motor = total;
                    linear_apply(&mut a, &mut b, f.axis * (total - old), arms);
                }
                if let Some((low, high)) = limit {
                    let position = f.gap.dot(f.axis);
                    let speed = along(&a, &b, f.axis);
                    let impulse = limit_impulse(
                        position - low,
                        speed,
                        mass,
                        &mut self.joint.accumulated.low,
                        soft,
                        step,
                        bias,
                    );
                    linear_apply(&mut a, &mut b, f.axis * impulse, arms);
                    let speed = -along(&a, &b, f.axis);
                    let impulse = limit_impulse(
                        high - position,
                        speed,
                        mass,
                        &mut self.joint.accumulated.high,
                        soft,
                        step,
                        bias,
                    );
                    linear_apply(&mut a, &mut b, f.axis * -impulse, arms);
                }
                let (p, q) = perpendiculars(f.axis);
                let coupling = |m: Vec3, n: Vec3| {
                    (m * (a.inverse_mass + b.inverse_mass)).dot(n)
                        + arms[0].cross(m).dot(a.inverse_inertia * arms[0].cross(n))
                        + arms[1].cross(m).dot(b.inverse_inertia * arms[1].cross(n))
                };
                let (scale, keep, gain) = if bias {
                    (soft.mass, soft.impulse, soft.bias)
                } else {
                    (1.0, 0.0, 0.0)
                };
                let rhs = [p, q].map(|n| along(&a, &b, n) + gain * f.gap.dot(n));
                let [x, y] = solve2([coupling(p, p), coupling(p, q), coupling(q, q)], rhs);
                let old = self.joint.accumulated.point;
                let delta = (p * x + q * y) * -scale - (old - f.axis * f.axis.dot(old)) * keep;
                self.joint.accumulated.point += delta;
                linear_apply(&mut a, &mut b, delta, arms);
            }
            JointKind::Distance { min, max, spring } => {
                let f = self.frame(&a, &b);
                let arms = [f.arm_a, f.arm_b];
                let length = f.gap.length();
                let n = f.gap.normalize_or(Vec3::Y);
                let speed = |a: &SolverBody, b: &SolverBody| {
                    (b.velocity_at(arms[1]) - a.velocity_at(arms[0])).dot(n)
                };
                let mass = invert(a.compliance(arms[0], n) + b.compliance(arms[1], n));
                if let Some(spring) = spring {
                    if spring.hertz > 0.0 {
                        let s = Softness::new(spring.hertz, spring.damping_ratio, step);
                        let old = self.joint.accumulated.motor;
                        let delta = -s.mass
                            * mass
                            * (speed(&a, &b) + s.bias * (length - spring.rest_length))
                            - s.impulse * old;
                        self.joint.accumulated.motor += delta;
                        linear_apply(&mut a, &mut b, n * delta, arms);
                    }
                }
                if min == max {
                    let (scale, keep, gain) = if bias {
                        (soft.mass, soft.impulse, soft.bias)
                    } else {
                        (1.0, 0.0, 0.0)
                    };
                    let old = self.joint.accumulated.low;
                    let delta =
                        -scale * mass * (speed(&a, &b) + gain * (length - min)) - keep * old;
                    self.joint.accumulated.low += delta;
                    linear_apply(&mut a, &mut b, n * delta, arms);
                } else {
                    if min > 0.0 {
                        let impulse = limit_impulse(
                            length - min,
                            speed(&a, &b),
                            mass,
                            &mut self.joint.accumulated.low,
                            soft,
                            step,
                            bias,
                        );
                        linear_apply(&mut a, &mut b, n * impulse, arms);
                    }
                    if max < f32::MAX {
                        let impulse = limit_impulse(
                            max - length,
                            -speed(&a, &b),
                            mass,
                            &mut self.joint.accumulated.high,
                            soft,
                            step,
                            bias,
                        );
                        linear_apply(&mut a, &mut b, n * -impulse, arms);
                    }
                }
            }
        }
        bodies[self.a] = a;
        bodies[self.b] = b;
    }

    pub(in crate::physics) fn solve_point(
        &mut self,
        a: &mut SolverBody,
        b: &mut SolverBody,
        bias: bool,
    ) {
        let f = self.frame(a, b);
        let (ra, rb) = (Mat3::skew(f.arm_a), Mat3::skew(f.arm_b));
        // skew(r) is antisymmetric, so the angular terms subtract.
        let k = Mat3::diagonal(a.inverse_mass + b.inverse_mass)
            - ra * a.inverse_inertia * ra
            - rb * b.inverse_inertia * rb;
        let (scale, keep, gain) = if bias {
            (self.soft.mass, self.soft.impulse, self.soft.bias)
        } else {
            (1.0, 0.0, 0.0)
        };
        let speed = b.velocity_at(f.arm_b) - a.velocity_at(f.arm_a);
        let delta = solve3(k, speed + f.gap * gain) * -scale - self.joint.accumulated.point * keep;
        self.joint.accumulated.point += delta;
        linear_apply(a, b, delta, [f.arm_a, f.arm_b]);
    }

    pub(in crate::physics) fn solve_orientation(
        &mut self,
        a: &mut SolverBody,
        b: &mut SolverBody,
        bias: bool,
    ) {
        let f = self.frame(a, b);
        let target = f.rotation_a * self.joint.relative;
        let error = f.rotation_b * target.conjugate();
        let sign = if error.3 < 0.0 { -2.0 } else { 2.0 };
        let error = Vec3(error.0, error.1, error.2) * sign;
        let (scale, keep, gain) = if bias {
            (self.soft.mass, self.soft.impulse, self.soft.bias)
        } else {
            (1.0, 0.0, 0.0)
        };
        let speed = b.angular - a.angular;
        let delta = solve3(a.inverse_inertia + b.inverse_inertia, speed + error * gain) * -scale
            - self.joint.accumulated.angular * keep;
        self.joint.accumulated.angular += delta;
        twist_apply(a, b, delta);
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::physics) fn solve_angle(
        &mut self,
        a: &mut SolverBody,
        b: &mut SolverBody,
        axis: Vec3,
        angle: f32,
        (low, high): (f32, f32),
        step: f32,
        bias: bool,
    ) {
        let inertia = a.inverse_inertia + b.inverse_inertia;
        let mass = invert(axis.dot(inertia * axis));
        let speed = (b.angular - a.angular).dot(axis);
        let impulse = limit_impulse(
            angle - low,
            speed,
            mass,
            &mut self.joint.accumulated.low,
            self.soft,
            step,
            bias,
        );
        twist_apply(a, b, axis * impulse);
        let speed = -(b.angular - a.angular).dot(axis);
        let impulse = limit_impulse(
            high - angle,
            speed,
            mass,
            &mut self.joint.accumulated.high,
            self.soft,
            step,
            bias,
        );
        twist_apply(a, b, axis * -impulse);
    }

    pub fn record(&mut self) {
        let acc = self.joint.accumulated;
        let along = match self.joint.desc.kind {
            JointKind::Distance { .. } => (acc.motor + acc.low - acc.high).abs(),
            _ => acc.point.length(),
        };
        self.total += along;
    }
}

pub(in crate::physics) fn solve2([a, b, c]: [f32; 3], rhs: [f32; 2]) -> [f32; 2] {
    let determinant = a * c - b * b;
    if determinant.abs() <= 1.0e-12 {
        return [rhs[0] * invert(a), rhs[1] * invert(c)];
    }
    [
        (c * rhs[0] - b * rhs[1]) / determinant,
        (a * rhs[1] - b * rhs[0]) / determinant,
    ]
}

pub(in crate::physics) fn perpendiculars(axis: Vec3) -> (Vec3, Vec3) {
    let helper = if axis.0.abs() < 0.6 { Vec3::X } else { Vec3::Y };
    let p = axis.cross(helper).normalize_or(Vec3::Z);
    (p, axis.cross(p))
}

/// The motor speed, reduced so it does not drive past a limit.
pub(in crate::physics) fn reachable(
    motor: Motor,
    position: f32,
    limit: Option<(f32, f32)>,
    step: f32,
) -> f32 {
    match limit {
        // Braking over a few substeps keeps the approach gentle.
        Some((low, high)) => motor
            .speed
            .min(((high - position) / (step * 4.0)).max(0.0))
            .max(((low - position) / (step * 4.0)).min(0.0)),
        None => motor.speed,
    }
}

/// Signed angle from `from` to `to` around `axis`.
pub(in crate::physics) fn angle_about(from: Vec3, to: Vec3, axis: Vec3) -> f32 {
    let flat = |v: Vec3| v - axis * axis.dot(v);
    let (from, to) = (flat(from), flat(to));
    libm::atan2f(from.cross(to).dot(axis), from.dot(to))
}
