//! Connects `scene` physics to the engine: entity links, level data and
//! collision shapes built from render geometry.

use alloc::{collections::BTreeMap, string::String, vec::Vec};

use scene::{BodyId, ColliderId, Hull, Mat4, Mesh, ModelData, PhysicsWorld, Shape, TriMesh, Vec3};

use crate::{level, world::Entity};

mod build;
#[cfg(test)]
mod tests;

/// The `user_data` value standing for an entity. Never zero.
pub fn user_data(entity: Entity) -> u64 {
    u64::from(entity.generation()) << 32 | u64::from(entity.index())
}

/// The entity stored in `user_data`, or `None` if it does not hold one. The
/// entity may since have been despawned.
pub fn entity(user_data: u64) -> Option<Entity> {
    let generation = (user_data >> 32) as u32;
    (generation != 0).then(|| Entity::from_parts(user_data as u32, generation))
}

/// Triangles used to build a mesh or hull shape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Geometry {
    pub positions: Vec<Vec3>,
    pub indices: Vec<u32>,
}

impl Geometry {
    pub fn from_mesh(mesh: &Mesh) -> Self {
        Self {
            positions: mesh.positions().collect(),
            indices: mesh.indices().to_vec(),
        }
    }

    /// Every part of a model in its rest pose. Skinning and morph targets are
    /// ignored.
    pub fn from_model(model: &ModelData) -> Self {
        let mut result = Self::default();
        for part in &model.parts {
            let mut matrix = Mat4::IDENTITY;
            let mut node = Some(part.node);
            // Bounded so a parent cycle cannot hang.
            for _ in 0..model.nodes.len() {
                let Some(found) = node.and_then(|i| model.nodes.get(i)) else {
                    break;
                };
                matrix = found.local().matrix() * matrix;
                node = found.parent;
            }
            let base = result.positions.len() as u32;
            result.positions.extend(
                part.positions
                    .iter()
                    .map(|&p| matrix.transform_point(p.into())),
            );
            result
                .indices
                .extend(part.indices.iter().map(|&i| base + i));
        }
        result
    }

    /// A concave collision mesh for static or kinematic colliders.
    pub fn mesh_shape(&self) -> Option<Shape> {
        TriMesh::new(&self.positions, &self.indices).map(|mesh| Shape::Mesh(mesh.into()))
    }

    /// The convex hull of the points, usable by dynamic bodies.
    pub fn hull_shape(&self) -> Option<Shape> {
        Hull::new(&self.positions).map(|hull| Shape::Hull(hull.into()))
    }
}

/// A physics world built from the `physics` properties of a level scene.
#[derive(Clone)]
pub struct LevelPhysics {
    pub world: PhysicsWorld,
    bodies: BTreeMap<String, BodyId>,
    colliders: BTreeMap<String, ColliderId>,
}

impl core::fmt::Debug for LevelPhysics {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LevelPhysics")
            .field("bodies", &self.bodies)
            .field("colliders", &self.colliders)
            .finish_non_exhaustive()
    }
}

impl LevelPhysics {
    /// Builds one body and collider per object with a `physics` property, in
    /// file order. `geometry` supplies triangles for `mesh` shapes and for
    /// `hull` shapes without points. All problems are reported together.
    pub fn build(
        scene: &level::Scene,
        geometry: impl FnMut(&level::Object) -> Option<Geometry>,
    ) -> Result<Self, Vec<level::Diagnostic>> {
        build::level(scene, geometry)
    }

    /// The body of an object ID.
    pub fn body(&self, object: &str) -> Option<BodyId> {
        self.bodies.get(object).copied()
    }

    /// The collider of an object ID.
    pub fn collider(&self, object: &str) -> Option<ColliderId> {
        self.colliders.get(object).copied()
    }

    /// The object ID that owns a collider.
    pub fn object_of(&self, collider: ColliderId) -> Option<&str> {
        self.colliders
            .iter()
            .find(|(_, &id)| id == collider)
            .map(|(name, _)| name.as_str())
    }

    /// Objects and their bodies, sorted by object ID.
    pub fn bodies(&self) -> impl Iterator<Item = (&str, BodyId)> {
        self.bodies.iter().map(|(name, &id)| (name.as_str(), id))
    }

    /// Stores each entity in the `user_data` of its object's body and collider.
    /// Takes the map returned by `Scene::spawn_into`.
    pub fn link(&mut self, entities: &BTreeMap<String, Entity>) {
        for (name, &entity) in entities {
            if let Some(&id) = self.bodies.get(name) {
                self.world.set_body_user_data(id, user_data(entity));
            }
            if let Some(&id) = self.colliders.get(name) {
                self.world.set_collider_user_data(id, user_data(entity));
            }
        }
    }
}
