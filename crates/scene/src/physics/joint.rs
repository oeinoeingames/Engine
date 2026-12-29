//! Joints between two bodies, solved with the contacts in every substep.

mod solve;

pub(super) use solve::Prepared;
use solve::{angle_about, perpendiculars};

use alloc::vec::Vec;

use super::{
    shape::bounded,
    solver::{Softness, SolverBody},
    BodyId, JointEvent, JointId, PhysicsError, PhysicsWorld,
};
use crate::{Mat3, Quat, Vec3};

/// Drives a hinge (radians per second, torque) or a slider (units per second,
/// force) toward a speed with limited strength.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motor {
    pub speed: f32,
    pub max_force: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub rest_length: f32,
    pub hertz: f32,
    pub damping_ratio: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JointKind {
    /// Holds the relative position and orientation.
    Fixed,
    /// Rotates freely about a shared point, within an optional swing cone and
    /// twist range around the axis. Angles are radians.
    Ball {
        cone: Option<f32>,
        twist: Option<(f32, f32)>,
    },
    /// Rotates about the axis. The angle is zero at creation.
    Hinge {
        limit: Option<(f32, f32)>,
        motor: Option<Motor>,
    },
    /// Translates along the axis. The position is zero at creation.
    Slider {
        limit: Option<(f32, f32)>,
        motor: Option<Motor>,
    },
    /// Keeps the anchors between two distances, optionally with a spring.
    Distance {
        min: f32,
        max: f32,
        spring: Option<Spring>,
    },
}

/// A joint described in world space at the moment it is added.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointDesc {
    pub kind: JointKind,
    pub a: BodyId,
    pub b: BodyId,
    pub anchor_a: Vec3,
    pub anchor_b: Vec3,
    pub axis: Vec3,
    /// Whether the two bodies still collide with each other.
    pub collide_connected: bool,
    /// The joint breaks when one tick's linear impulse exceeds this.
    pub break_impulse: Option<f32>,
}

impl JointDesc {
    fn new(kind: JointKind, a: BodyId, b: BodyId, anchor: Vec3, axis: Vec3) -> Self {
        Self {
            kind,
            a,
            b,
            anchor_a: anchor,
            anchor_b: anchor,
            axis,
            collide_connected: false,
            break_impulse: None,
        }
    }

    pub fn fixed(a: BodyId, b: BodyId, anchor: Vec3) -> Self {
        Self::new(JointKind::Fixed, a, b, anchor, Vec3::Y)
    }

    pub fn ball(a: BodyId, b: BodyId, anchor: Vec3, axis: Vec3) -> Self {
        let kind = JointKind::Ball {
            cone: None,
            twist: None,
        };
        Self::new(kind, a, b, anchor, axis)
    }

    pub fn hinge(a: BodyId, b: BodyId, anchor: Vec3, axis: Vec3) -> Self {
        let kind = JointKind::Hinge {
            limit: None,
            motor: None,
        };
        Self::new(kind, a, b, anchor, axis)
    }

    pub fn slider(a: BodyId, b: BodyId, anchor: Vec3, axis: Vec3) -> Self {
        let kind = JointKind::Slider {
            limit: None,
            motor: None,
        };
        Self::new(kind, a, b, anchor, axis)
    }

    /// A rigid rod at the current length. Change `kind` for ropes and springs.
    pub fn distance(a: BodyId, b: BodyId, anchor_a: Vec3, anchor_b: Vec3) -> Self {
        let length = (anchor_b - anchor_a).length();
        let kind = JointKind::Distance {
            min: length,
            max: length,
            spring: None,
        };
        Self {
            anchor_b,
            ..Self::new(kind, a, b, anchor_a, Vec3::Y)
        }
    }

    /// Sets the angle or translation range of a hinge or slider, the twist
    /// range of a ball, or the length range of a distance joint.
    pub fn limit(mut self, low: f32, high: f32) -> Self {
        match &mut self.kind {
            JointKind::Hinge { limit, .. } | JointKind::Slider { limit, .. } => {
                *limit = Some((low, high));
            }
            JointKind::Ball { twist, .. } => *twist = Some((low, high)),
            JointKind::Distance { min, max, .. } => (*min, *max) = (low, high),
            JointKind::Fixed => {}
        }
        self
    }

    pub fn cone(mut self, angle: f32) -> Self {
        if let JointKind::Ball { cone, .. } = &mut self.kind {
            *cone = Some(angle);
        }
        self
    }

    pub fn motor(mut self, speed: f32, max_force: f32) -> Self {
        if let JointKind::Hinge { motor, .. } | JointKind::Slider { motor, .. } = &mut self.kind {
            *motor = Some(Motor { speed, max_force });
        }
        self
    }

    pub fn spring(mut self, rest_length: f32, hertz: f32, damping_ratio: f32) -> Self {
        if let JointKind::Distance { min, max, spring } = &mut self.kind {
            (*min, *max) = (0.0, f32::MAX);
            *spring = Some(Spring {
                rest_length,
                hertz,
                damping_ratio,
            });
        }
        self
    }

    pub fn breaking(mut self, impulse: f32) -> Self {
        self.break_impulse = Some(impulse);
        self
    }

    pub fn colliding(mut self) -> Self {
        self.collide_connected = true;
        self
    }

    fn is_valid(&self) -> bool {
        let range = |(low, high): (f32, f32)| low.is_finite() && high.is_finite() && low <= high;
        let motor = |m: Motor| m.speed.is_finite() && m.max_force.is_finite() && m.max_force >= 0.0;
        let kind = match self.kind {
            JointKind::Fixed => true,
            JointKind::Ball { cone, twist } => {
                cone.is_none_or(|c| c.is_finite() && c >= 0.0) && twist.is_none_or(range)
            }
            JointKind::Hinge { limit, motor: m } | JointKind::Slider { limit, motor: m } => {
                limit.is_none_or(range) && m.is_none_or(motor)
            }
            JointKind::Distance { min, max, spring } => {
                range((min, max))
                    && min >= 0.0
                    && spring.is_none_or(|s| {
                        range((0.0, s.rest_length))
                            && range((0.0, s.hertz))
                            && range((0.0, s.damping_ratio))
                    })
            }
        };
        kind && bounded(self.anchor_a)
            && bounded(self.anchor_b)
            && bounded(self.axis)
            && self.axis != Vec3::ZERO
            && self.break_impulse.is_none_or(|i| i.is_finite() && i >= 0.0)
    }
}

/// Impulses of one substep, kept for warm starting.
#[derive(Clone, Copy, Default)]
struct Accumulated {
    point: Vec3,
    angular: Vec3,
    low: f32,
    high: f32,
    motor: f32,
    cone: f32,
}

#[derive(Clone)]
pub struct Joint {
    desc: JointDesc,
    /// Anchors and axes in each body's space.
    anchor_a: Vec3,
    anchor_b: Vec3,
    axis_a: Vec3,
    axis_b: Vec3,
    side_a: Vec3,
    side_b: Vec3,
    /// Orientation of `b` relative to `a` at creation.
    relative: Quat,
    accumulated: Accumulated,
}

impl Joint {
    pub fn kind(&self) -> JointKind {
        self.desc.kind
    }

    pub fn bodies(&self) -> (BodyId, BodyId) {
        (self.desc.a, self.desc.b)
    }
}

impl PhysicsWorld {
    /// Connects two different bodies, at least one of them dynamic.
    pub fn add_joint(&mut self, desc: JointDesc) -> Result<JointId, PhysicsError> {
        if !desc.is_valid() || desc.a == desc.b {
            return Err(PhysicsError::InvalidValue);
        }
        let (Some(a), Some(b)) = (self.body(desc.a), self.body(desc.b)) else {
            return Err(PhysicsError::UnknownHandle);
        };
        if !a.is_dynamic() && !b.is_dynamic() {
            return Err(PhysicsError::InvalidValue);
        }
        let (pose_a, pose_b) = (a.pose, b.pose);
        let axis = desc.axis.normalize_or(Vec3::Y);
        let side = perpendiculars(axis).0;
        let joint = Joint {
            desc,
            anchor_a: pose_a.inverse_transform_point(desc.anchor_a),
            anchor_b: pose_b.inverse_transform_point(desc.anchor_b),
            axis_a: pose_a.rotation.inverse_rotate(axis),
            axis_b: pose_b.rotation.inverse_rotate(axis),
            side_a: pose_a.rotation.inverse_rotate(side),
            side_b: pose_b.rotation.inverse_rotate(side),
            relative: pose_a.rotation.conjugate() * pose_b.rotation,
            accumulated: Accumulated::default(),
        };
        let id = JointId::from_slot(self.joints.insert(joint));
        self.wake(desc.a);
        self.wake(desc.b);
        Ok(id)
    }

    pub fn remove_joint(&mut self, id: JointId) -> bool {
        let Some(joint) = self.joints.remove(id.slot()) else {
            return false;
        };
        self.wake(joint.desc.a);
        self.wake(joint.desc.b);
        true
    }

    pub fn joint(&self, id: JointId) -> Option<&Joint> {
        self.joints.get(id.slot())
    }

    /// Live joints in slot order.
    pub fn joints(&self) -> impl Iterator<Item = (JointId, &Joint)> {
        self.joints
            .iter()
            .map(|(slot, joint)| (JointId::from_slot(slot), joint))
    }

    /// World positions of the two anchors. They coincide on a sound joint
    /// other than sliders and distance joints.
    pub fn joint_anchors(&self, id: JointId) -> Option<(Vec3, Vec3)> {
        let joint = self.joint(id)?;
        let a = self.body(joint.desc.a)?.pose;
        let b = self.body(joint.desc.b)?.pose;
        Some((
            a.transform_point(joint.anchor_a),
            b.transform_point(joint.anchor_b),
        ))
    }

    /// Hinge angle, ball twist, slider translation or anchor distance.
    pub fn joint_value(&self, id: JointId) -> Option<f32> {
        let joint = self.joint(id)?;
        let a = self.body(joint.desc.a)?.pose;
        let b = self.body(joint.desc.b)?.pose;
        let (from, to) = self.joint_anchors(id)?;
        let axis = a.rotation.rotate(joint.axis_a);
        Some(match joint.desc.kind {
            JointKind::Slider { .. } => (to - from).dot(axis),
            JointKind::Distance { .. } => (to - from).length(),
            _ => angle_about(
                a.rotation.rotate(joint.side_a),
                b.rotation.rotate(joint.side_b),
                axis,
            ),
        })
    }

    /// Replaces the motor of a hinge or slider and wakes its bodies.
    pub fn set_motor(&mut self, id: JointId, value: Option<Motor>) -> bool {
        if value.is_some_and(|m| {
            !(m.speed.is_finite() && m.max_force.is_finite() && m.max_force >= 0.0)
        }) {
            return false;
        }
        let Some(joint) = self.joints.get_mut(id.slot()) else {
            return false;
        };
        let (JointKind::Hinge { motor, .. } | JointKind::Slider { motor, .. }) =
            &mut joint.desc.kind
        else {
            return false;
        };
        *motor = value;
        if value.is_none() {
            joint.accumulated.motor = 0.0;
        }
        let (a, b) = joint.bodies();
        self.wake(a);
        self.wake(b);
        true
    }

    /// Joints broken by the last step.
    pub fn joint_events(&self) -> &[JointEvent] {
        &self.joint_events
    }

    pub(super) fn joint_blocks(&self, a: Option<BodyId>, b: Option<BodyId>) -> bool {
        let (Some(a), Some(b)) = (a, b) else {
            return false;
        };
        self.joints.iter().any(|(_, j)| {
            !j.desc.collide_connected && (j.bodies() == (a, b) || j.bodies() == (b, a))
        })
    }

    pub(super) fn joint_pairs(&self) -> Vec<(BodyId, BodyId)> {
        self.joints.iter().map(|(_, j)| j.bodies()).collect()
    }

    pub(super) fn prepare_joints(
        &self,
        bodies: &[SolverBody],
        index: &[usize],
        step: f32,
    ) -> Vec<Prepared> {
        let soft = Softness::new((0.25 / step).min(60.0), 2.0, step);
        self.joints()
            .filter_map(|(id, joint)| {
                let (a, b) = joint.bodies();
                let (first, second) = (self.body(a)?, self.body(b)?);
                let (ia, ib) = (index[a.index()], index[b.index()]);
                if bodies[ia].inverse_mass == Vec3::ZERO && bodies[ib].inverse_mass == Vec3::ZERO {
                    return None;
                }
                Some(Prepared {
                    id,
                    joint: joint.clone(),
                    a: ia,
                    b: ib,
                    base: [
                        (first.center_of_mass(), first.pose.rotation),
                        (second.center_of_mass(), second.pose.rotation),
                    ],
                    arms: [
                        first.pose.transform_point(joint.anchor_a) - first.center_of_mass(),
                        second.pose.transform_point(joint.anchor_b) - second.center_of_mass(),
                    ],
                    soft,
                    total: 0.0,
                })
            })
            .collect()
    }

    pub(super) fn finish_joints(&mut self, prepared: Vec<Prepared>) {
        for solved in prepared {
            let (a, b) = solved.joint.bodies();
            let broke = solved
                .joint
                .desc
                .break_impulse
                .is_some_and(|limit| solved.total > limit);
            if broke {
                self.remove_joint(solved.id);
                self.joint_events.push(JointEvent {
                    joint: solved.id,
                    a,
                    b,
                    impulse: solved.total,
                });
            } else if let Some(joint) = self.joints.get_mut(solved.id.slot()) {
                joint.accumulated = solved.joint.accumulated;
            }
        }
    }

    pub(super) fn hash_joints(&self, mix: &mut dyn FnMut(u64)) {
        for (id, joint) in self.joints() {
            mix(id.bits());
            let acc = joint.accumulated;
            for v in [acc.point, acc.angular] {
                for c in v.to_array() {
                    mix(u64::from(c.to_bits()));
                }
            }
            for c in [acc.low, acc.high, acc.motor, acc.cone] {
                mix(u64::from(c.to_bits()));
            }
        }
    }

    pub(super) fn remove_body_joints(&mut self, body: BodyId) {
        let attached: Vec<JointId> = self
            .joints()
            .filter(|(_, j)| j.desc.a == body || j.desc.b == body)
            .map(|(id, _)| id)
            .collect();
        for id in attached {
            self.remove_joint(id);
        }
    }
}
