//! Rigid bodies, their mass and the forces applied to them.

use alloc::vec::Vec;

use super::{shape::bounded, ColliderId, MassProperties, PhysicsError, PhysicsWorld, Pose};
use crate::{Mat3, Quat, Vec3};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BodyKind {
    /// Never moves on its own.
    Static,
    /// Moves along its velocity and ignores forces and contacts.
    Kinematic,
    #[default]
    Dynamic,
}

/// Initial state of a rigid body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BodyDesc {
    pub kind: BodyKind,
    pub pose: Pose,
    pub linear_velocity: Vec3,
    pub angular_velocity: Vec3,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub gravity_scale: f32,
    /// World axes along which the body cannot translate.
    pub lock_translation: [bool; 3],
    /// World axes about which the body cannot rotate.
    pub lock_rotation: [bool; 3],
    pub can_sleep: bool,
    /// Also sweep against dynamic bodies when moving fast.
    pub bullet: bool,
    pub user_data: u64,
    /// Replaces the mass computed from collider densities.
    pub mass: Option<MassProperties>,
}

impl Default for BodyDesc {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            pose: Pose::IDENTITY,
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            linear_damping: 0.0,
            angular_damping: 0.05,
            gravity_scale: 1.0,
            lock_translation: [false; 3],
            lock_rotation: [false; 3],
            can_sleep: true,
            bullet: false,
            user_data: 0,
            mass: None,
        }
    }
}

impl BodyDesc {
    pub fn dynamic(position: Vec3) -> Self {
        Self {
            pose: Pose::at(position),
            ..Self::default()
        }
    }

    pub fn fixed(position: Vec3) -> Self {
        Self {
            kind: BodyKind::Static,
            ..Self::dynamic(position)
        }
    }

    pub fn kinematic(position: Vec3) -> Self {
        Self {
            kind: BodyKind::Kinematic,
            ..Self::dynamic(position)
        }
    }

    /// Restricts motion to the XY plane for 2D games.
    pub fn planar(mut self) -> Self {
        self.lock_translation = [false, false, true];
        self.lock_rotation = [true, true, false];
        self
    }

    fn is_valid(&self) -> bool {
        let damping = |v: f32| v.is_finite() && v >= 0.0;
        self.pose.is_valid()
            && bounded(self.linear_velocity)
            && bounded(self.angular_velocity)
            && damping(self.linear_damping)
            && damping(self.angular_damping)
            && self.gravity_scale.is_finite()
            && self.mass.is_none_or(|m| {
                m.mass.is_finite()
                    && m.mass > 0.0
                    && bounded(m.center)
                    && bounded(m.inertia.x)
                    && bounded(m.inertia.y)
                    && bounded(m.inertia.z)
            })
    }
}

#[derive(Clone)]
pub struct RigidBody {
    pub(super) desc: BodyDesc,
    pub(super) pose: Pose,
    pub(super) previous: Pose,
    pub(super) velocity: Vec3,
    pub(super) angular_velocity: Vec3,
    pub(super) local_center: Vec3,
    pub(super) mass: f32,
    pub(super) inertia: Mat3,
    pub(super) inverse_mass: f32,
    pub(super) inverse_inertia: Mat3,
    pub(super) force: Vec3,
    pub(super) torque: Vec3,
    pub(super) sleeping: bool,
    pub(super) sleep_time: f32,
    pub(super) target: Option<Pose>,
    /// Velocity came from `move_kinematic` and expires next tick.
    pub(super) driven: bool,
    pub(super) colliders: Vec<ColliderId>,
}

impl RigidBody {
    pub fn kind(&self) -> BodyKind {
        self.desc.kind
    }

    /// Pose of the body origin.
    pub fn pose(&self) -> Pose {
        self.pose
    }

    pub fn position(&self) -> Vec3 {
        self.pose.position
    }

    pub fn rotation(&self) -> Quat {
        self.pose.rotation
    }

    /// Velocity of the center of mass.
    pub fn linear_velocity(&self) -> Vec3 {
        self.velocity
    }

    pub fn angular_velocity(&self) -> Vec3 {
        self.angular_velocity
    }

    pub fn mass(&self) -> f32 {
        self.mass
    }

    /// Local inertia tensor about the center of mass.
    pub fn inertia(&self) -> Mat3 {
        self.inertia
    }

    /// World position of the center of mass.
    pub fn center_of_mass(&self) -> Vec3 {
        self.pose.transform_point(self.local_center)
    }

    /// Velocity of the material at a world point.
    pub fn velocity_at(&self, point: Vec3) -> Vec3 {
        self.velocity + self.angular_velocity.cross(point - self.center_of_mass())
    }

    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }

    pub fn is_bullet(&self) -> bool {
        self.desc.bullet
    }

    pub fn user_data(&self) -> u64 {
        self.desc.user_data
    }

    pub fn colliders(&self) -> &[ColliderId] {
        &self.colliders
    }

    pub(super) fn is_dynamic(&self) -> bool {
        self.desc.kind == BodyKind::Dynamic
    }

    /// Per-axis inverse mass with locked translation removed.
    pub(super) fn linear_factor(&self) -> Vec3 {
        let axis = |i: usize| {
            if self.desc.lock_translation[i] {
                0.0
            } else {
                self.inverse_mass
            }
        };
        Vec3(axis(0), axis(1), axis(2))
    }

    pub(super) fn world_inverse_inertia(&self) -> Mat3 {
        if !self.is_dynamic() {
            return Mat3::ZERO;
        }
        let rotation = Mat3::from_quat(self.pose.rotation);
        let world = rotation * self.inverse_inertia * rotation.transpose();
        let [x, y, z] = self
            .desc
            .lock_rotation
            .map(|locked| if locked { 0.0 } else { 1.0 });
        let keep = Vec3(x, y, z);
        Mat3::from_cols(world.x * keep * x, world.y * keep * y, world.z * keep * z)
    }

    pub(super) fn locked_velocity(&self, velocity: Vec3, angular: Vec3) -> (Vec3, Vec3) {
        let pick = |v: Vec3, locks: [bool; 3]| {
            Vec3(
                if locks[0] { 0.0 } else { v.0 },
                if locks[1] { 0.0 } else { v.1 },
                if locks[2] { 0.0 } else { v.2 },
            )
        };
        (
            pick(velocity, self.desc.lock_translation),
            pick(angular, self.desc.lock_rotation),
        )
    }

    pub(super) fn wake(&mut self) {
        self.sleeping = false;
        self.sleep_time = 0.0;
    }
}

impl PhysicsWorld {
    /// Fails on non-finite state or a non-positive mass override.
    pub fn add_body(&mut self, desc: BodyDesc) -> Result<super::BodyId, PhysicsError> {
        if !desc.is_valid() {
            return Err(PhysicsError::InvalidValue);
        }
        let pose = desc.pose.normalized();
        let mut body = RigidBody {
            desc,
            pose,
            previous: pose,
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            local_center: Vec3::ZERO,
            mass: 0.0,
            inertia: Mat3::ZERO,
            inverse_mass: 0.0,
            inverse_inertia: Mat3::ZERO,
            force: Vec3::ZERO,
            torque: Vec3::ZERO,
            sleeping: false,
            sleep_time: 0.0,
            target: None,
            driven: false,
            colliders: Vec::new(),
        };
        if desc.kind != BodyKind::Static {
            let (velocity, angular) =
                body.locked_velocity(desc.linear_velocity, desc.angular_velocity);
            body.velocity = velocity;
            body.angular_velocity = angular;
        }
        let id = super::BodyId::from_slot(self.bodies.insert(body));
        self.update_mass(id);
        Ok(id)
    }

    /// Removes a body together with its colliders and joints.
    pub fn remove_body(&mut self, id: super::BodyId) -> bool {
        let Some(body) = self.bodies.get(id.slot()) else {
            return false;
        };
        for collider in body.colliders.clone() {
            self.remove_collider(collider);
        }
        self.remove_body_joints(id);
        self.bodies.remove(id.slot());
        true
    }

    pub fn body(&self, id: super::BodyId) -> Option<&RigidBody> {
        self.bodies.get(id.slot())
    }

    /// Live bodies in slot order.
    pub fn bodies(&self) -> impl Iterator<Item = (super::BodyId, &RigidBody)> {
        self.bodies
            .iter()
            .map(|(slot, body)| (super::BodyId::from_slot(slot), body))
    }

    pub(super) fn update_mass(&mut self, id: super::BodyId) {
        let Some(body) = self.bodies.get(id.slot()) else {
            return;
        };
        let mass = body.desc.mass.unwrap_or_else(|| {
            let parts: Vec<MassProperties> = body
                .colliders
                .iter()
                .filter_map(|&c| self.colliders.get(c.slot()))
                .filter(|c| c.kind == super::ColliderKind::Solid)
                .map(|c| {
                    let part = c.shape.mass_properties(c.density);
                    let rotation = Mat3::from_quat(c.local.rotation);
                    MassProperties {
                        mass: part.mass,
                        center: c.local.transform_point(part.center),
                        inertia: rotation * part.inertia * rotation.transpose(),
                    }
                })
                .collect();
            combine(&parts)
        });
        let Some(body) = self.bodies.get_mut(id.slot()) else {
            return;
        };
        let old_center = body.center_of_mass();
        body.local_center = mass.center;
        // A point-like dynamic body still needs a finite response.
        let dynamic = body.is_dynamic();
        let value = if mass.mass > 1.0e-12 { mass.mass } else { 1.0 };
        let mut inertia = mass.inertia;
        let trace = inertia.x.0 + inertia.y.1 + inertia.z.2;
        if trace.is_nan() || trace <= 1.0e-12 {
            inertia = Mat3::diagonal(Vec3::ONE * (value * 0.1));
        }
        // Flat shapes have no thickness along one axis.
        let floor = (inertia.x.0 + inertia.y.1 + inertia.z.2) * 1.0e-4;
        inertia.x.0 = inertia.x.0.max(floor);
        inertia.y.1 = inertia.y.1.max(floor);
        inertia.z.2 = inertia.z.2.max(floor);
        body.mass = if dynamic { value } else { 0.0 };
        body.inertia = if dynamic { inertia } else { Mat3::ZERO };
        body.inverse_mass = if dynamic { 1.0 / value } else { 0.0 };
        body.inverse_inertia = body.inertia.inverse();
        let shift = body.center_of_mass() - old_center;
        if dynamic {
            body.velocity += body.angular_velocity.cross(shift);
        }
    }

    fn dynamic_mut(&mut self, id: super::BodyId, vector: Vec3) -> Option<&mut RigidBody> {
        if !bounded(vector) {
            return None;
        }
        let body = self.bodies.get_mut(id.slot())?;
        if !body.is_dynamic() {
            return None;
        }
        body.wake();
        Some(body)
    }

    /// Accumulates a force at the center of mass until the next `simulate`.
    pub fn apply_force(&mut self, id: super::BodyId, force: Vec3) -> bool {
        self.dynamic_mut(id, force)
            .map(|b| b.force += force)
            .is_some()
    }

    pub fn apply_force_at(&mut self, id: super::BodyId, force: Vec3, point: Vec3) -> bool {
        if !bounded(point) {
            return false;
        }
        self.dynamic_mut(id, force)
            .map(|b| {
                b.force += force;
                b.torque += (point - b.center_of_mass()).cross(force);
            })
            .is_some()
    }

    pub fn apply_torque(&mut self, id: super::BodyId, torque: Vec3) -> bool {
        self.dynamic_mut(id, torque)
            .map(|b| b.torque += torque)
            .is_some()
    }

    pub fn apply_impulse(&mut self, id: super::BodyId, impulse: Vec3) -> bool {
        self.dynamic_mut(id, impulse)
            .map(|b| b.velocity += impulse * b.linear_factor())
            .is_some()
    }

    pub fn apply_impulse_at(&mut self, id: super::BodyId, impulse: Vec3, point: Vec3) -> bool {
        if !bounded(point) {
            return false;
        }
        self.dynamic_mut(id, impulse)
            .map(|b| {
                let arm = point - b.center_of_mass();
                b.velocity += impulse * b.linear_factor();
                b.angular_velocity += b.world_inverse_inertia() * arm.cross(impulse);
            })
            .is_some()
    }

    pub fn apply_angular_impulse(&mut self, id: super::BodyId, impulse: Vec3) -> bool {
        self.dynamic_mut(id, impulse)
            .map(|b| b.angular_velocity += b.world_inverse_inertia() * impulse)
            .is_some()
    }

    /// Replaces the caller value stored with a body.
    pub fn set_body_user_data(&mut self, id: super::BodyId, user_data: u64) -> bool {
        self.bodies
            .get_mut(id.slot())
            .map(|body| body.desc.user_data = user_data)
            .is_some()
    }

    /// Sets the velocities of a dynamic or kinematic body and wakes it.
    pub fn set_velocity(&mut self, id: super::BodyId, linear: Vec3, angular: Vec3) -> bool {
        if !bounded(linear) || !bounded(angular) {
            return false;
        }
        let Some(body) = self.bodies.get_mut(id.slot()) else {
            return false;
        };
        if body.desc.kind == BodyKind::Static {
            return false;
        }
        let (linear, angular) = body.locked_velocity(linear, angular);
        body.velocity = linear;
        body.angular_velocity = angular;
        body.driven = false;
        body.target = None;
        body.wake();
        true
    }

    /// Teleports a body. Interpolation does not sweep through the jump.
    pub fn set_pose(&mut self, id: super::BodyId, pose: Pose) -> bool {
        if !pose.is_valid() {
            return false;
        }
        let Some(body) = self.bodies.get_mut(id.slot()) else {
            return false;
        };
        let pose = pose.normalized();
        body.pose = pose;
        body.previous = pose;
        body.target = None;
        body.wake();
        self.wake_touching(id);
        self.refresh_colliders(id);
        self.wake_touching(id);
        true
    }

    /// Drives a kinematic body to a pose during the next `simulate`. Its
    /// velocity is derived from the motion so it carries what rests on it.
    pub fn move_kinematic(&mut self, id: super::BodyId, pose: Pose) -> bool {
        if !pose.is_valid() {
            return false;
        }
        let Some(body) = self.bodies.get_mut(id.slot()) else {
            return false;
        };
        if body.desc.kind != BodyKind::Kinematic {
            return false;
        }
        body.target = Some(pose.normalized());
        body.wake();
        true
    }

    pub fn wake(&mut self, id: super::BodyId) -> bool {
        self.bodies
            .get_mut(id.slot())
            .map(RigidBody::wake)
            .is_some()
    }

    /// The pose between the previous and current tick. Teleports are not blended.
    pub fn interpolated_pose(&self, id: super::BodyId, alpha: f32) -> Option<Pose> {
        let body = self.body(id)?;
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        Some(body.previous.lerp(body.pose, alpha))
    }
}

fn combine(parts: &[MassProperties]) -> MassProperties {
    let mass: f32 = parts.iter().map(|p| p.mass).sum();
    if !(mass > 0.0 && mass.is_finite()) {
        let count = parts.len().max(1) as f32;
        return MassProperties {
            center: parts.iter().fold(Vec3::ZERO, |sum, p| sum + p.center) / count,
            ..MassProperties::ZERO
        };
    }
    let center = parts
        .iter()
        .fold(Vec3::ZERO, |sum, p| sum + p.center * p.mass)
        / mass;
    let inertia = parts.iter().fold(Mat3::ZERO, |sum, p| {
        let d = p.center - center;
        let shift = Mat3::diagonal(Vec3::ONE * d.dot(d)) - Mat3::outer(d, d);
        sum + p.inertia + Mat3::from_cols(shift.x * p.mass, shift.y * p.mass, shift.z * p.mass)
    });
    MassProperties {
        mass,
        center,
        inertia,
    }
}
