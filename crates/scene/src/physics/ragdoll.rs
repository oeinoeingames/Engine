//! Assembles capsule bodies connected by limited ball joints.

use alloc::vec::Vec;

use super::{
    BodyDesc, BodyId, ColliderDesc, CollisionFilter, JointDesc, JointId, PhysicsError,
    PhysicsWorld, Pose, Shape,
};
use crate::Vec3;

/// One capsule of a ragdoll, placed in world space along its local Y axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoneDesc {
    /// Index of an earlier bone.
    pub parent: Option<usize>,
    pub pose: Pose,
    pub radius: f32,
    pub half_height: f32,
    /// World position of the joint with the parent.
    pub anchor: Vec3,
    /// Greatest swing away from the initial direction, in radians.
    pub cone: f32,
    pub twist: (f32, f32),
    pub density: f32,
}

/// Handles of an assembled ragdoll, in bone order.
#[derive(Clone, Debug, Default)]
pub struct Ragdoll {
    pub bodies: Vec<BodyId>,
    /// One per bone with a parent.
    pub joints: Vec<JointId>,
}

impl Ragdoll {
    /// Creates every bone or nothing.
    pub fn build(
        world: &mut PhysicsWorld,
        bones: &[BoneDesc],
        filter: CollisionFilter,
    ) -> Result<Self, PhysicsError> {
        let mut ragdoll = Self::default();
        match ragdoll.assemble(world, bones, filter) {
            Ok(()) => Ok(ragdoll),
            Err(error) => {
                ragdoll.remove(world);
                Err(error)
            }
        }
    }

    fn assemble(
        &mut self,
        world: &mut PhysicsWorld,
        bones: &[BoneDesc],
        filter: CollisionFilter,
    ) -> Result<(), PhysicsError> {
        for (index, bone) in bones.iter().enumerate() {
            if bone.parent.is_some_and(|p| p >= index) {
                return Err(PhysicsError::InvalidValue);
            }
            let body = world.add_body(BodyDesc {
                pose: bone.pose,
                angular_damping: 1.0,
                linear_damping: 0.05,
                ..BodyDesc::default()
            })?;
            self.bodies.push(body);
            let shape = Shape::capsule(bone.radius, bone.half_height);
            world.insert_collider(
                ColliderDesc::new(shape)
                    .density(bone.density)
                    .filter(filter),
                Some(body),
            )?;
            if let Some(parent) = bone.parent {
                let axis = bone.pose.rotation.rotate(Vec3::Y);
                let joint = JointDesc::ball(self.bodies[parent], body, bone.anchor, axis)
                    .cone(bone.cone)
                    .limit(bone.twist.0, bone.twist.1);
                self.joints.push(world.add_joint(joint)?);
            }
        }
        Ok(())
    }

    /// World pose of each bone. Removed bones are identity.
    pub fn poses(&self, world: &PhysicsWorld) -> Vec<Pose> {
        self.bodies
            .iter()
            .map(|&id| world.body(id).map_or(Pose::IDENTITY, |b| b.pose()))
            .collect()
    }

    pub fn remove(&self, world: &mut PhysicsWorld) {
        for &body in &self.bodies {
            world.remove_body(body);
        }
    }
}
