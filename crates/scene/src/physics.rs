//! Collision queries, rigid bodies and character movement over one world.

mod aabb;
mod agents;
mod arena;
mod body;
mod chain;
mod character;
mod combat;
mod contact;
mod debug;
mod events;
mod filter;
mod gjk;
mod hull;
mod joint;
mod mesh;
mod pipeline;
mod query;
mod ragdoll;
mod shape;
mod solver;
mod tree;
mod volume;
mod world;

pub use aabb::Aabb;
pub use agents::{separate_agents, Agent};
pub use arena::{BodyId, ColliderId, JointId};
pub use body::{BodyDesc, BodyKind, RigidBody};
pub use chain::{Chain, ChainCapsule};
pub use character::{
    CapsuleController, CharacterConfig, CharacterController, CharacterInput, CharacterState,
};
pub use combat::{
    launch_velocity, BlastHit, HitTracker, Homing, Projectile, ProjectileHit, ProjectileOutcome,
};
pub use debug::{DebugOptions, LineColor};
pub use events::{
    ContactEvent, ContactPhase, JointEvent, OverlapEvent, TriggerEvent, TriggerPhase,
    TriggerTracker,
};
pub use filter::{ColliderKind, CollisionFilter};
pub use hull::{Hull, MAX_HULL_VERTICES};
pub use joint::{Joint, JointDesc, JointKind, Motor, Spring};
pub use mesh::{HeightField, TriMesh};
pub use pipeline::SimulationSettings;
use pipeline::{Contact, Touch};
pub use query::{PointHit, QueryFilter, QueryPredicate, RayHit};
pub use ragdoll::{BoneDesc, Ragdoll};
pub use shape::{MassProperties, Pose, Shape};
pub use volume::ForceVolume;
pub use world::{Collider, ColliderDesc, PhysicsError, PhysicsWorld};

/// A box moved by `PhysicsWorld::move_body`, outside the rigid body solver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhysicsBody {
    pub center: Vec3,
    pub half_size: Vec3,
    pub velocity: Vec3,
}

use crate::Vec3;

impl PhysicsBody {
    pub fn bounds(self) -> Aabb {
        Aabb::from_center_half_size(self.center, self.half_size)
    }
}

#[cfg(test)]
mod tests;
