//! Generational storage and the collider interface of `PhysicsWorld`.

use alloc::vec::Vec;

use super::{
    arena::Arena,
    shape::{bounded, LIMIT},
    tree::{Tree, NONE},
    Aabb, BodyId, BodyKind, ColliderId, ColliderKind, CollisionFilter, Contact, ContactEvent,
    ForceVolume, Joint, JointEvent, OverlapEvent, Pose, RigidBody, Shape, SimulationSettings,
    Touch,
};
use crate::{Quat, Vec3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicsError {
    /// A shape dimension is not positive and finite.
    InvalidShape,
    /// A pose is not finite or its rotation is zero.
    InvalidPose,
    /// A number is non-finite or out of range.
    InvalidValue,
    /// The body or collider handle is stale.
    UnknownHandle,
    /// Meshes and height fields cannot move under dynamics.
    ConcaveDynamic,
}

impl core::fmt::Display for PhysicsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::InvalidShape => "invalid shape dimensions",
            Self::InvalidPose => "invalid pose",
            Self::InvalidValue => "invalid numeric value",
            Self::UnknownHandle => "unknown or removed handle",
            Self::ConcaveDynamic => "dynamic bodies require convex shapes",
        })
    }
}

impl core::error::Error for PhysicsError {}

/// Everything needed to create a collider.
#[derive(Clone, Debug)]
pub struct ColliderDesc {
    pub shape: Shape,
    /// Relative to the body, or the world pose without one.
    pub pose: Pose,
    pub density: f32,
    pub friction: f32,
    pub restitution: f32,
    pub filter: CollisionFilter,
    pub kind: ColliderKind,
    pub user_data: u64,
    /// Blocks only what approaches from this local direction.
    pub one_way: Option<Vec3>,
    rolling: f32,
}

impl ColliderDesc {
    pub fn new(shape: Shape) -> Self {
        Self {
            shape,
            pose: Pose::IDENTITY,
            density: 1.0,
            friction: 0.6,
            restitution: 0.0,
            filter: CollisionFilter::ALL,
            kind: ColliderKind::Solid,
            user_data: 0,
            one_way: None,
            rolling: DEFAULT_ROLLING_RESISTANCE,
        }
    }

    pub fn at(mut self, position: Vec3) -> Self {
        self.pose.position = position;
        self
    }

    pub fn rotated(mut self, rotation: Quat) -> Self {
        self.pose.rotation = rotation;
        self
    }

    pub fn density(mut self, density: f32) -> Self {
        self.density = density;
        self
    }

    /// Resistance to rolling of spheres, capsules and cylinders, about the slope tangent
    /// below which a ball stays put. Contacts use the geometric mean of both
    /// colliders, so zero on either one turns it off.
    pub fn rolling_resistance(mut self, value: f32) -> Self {
        self.rolling = value;
        self
    }

    pub fn material(mut self, friction: f32, restitution: f32) -> Self {
        self.friction = friction;
        self.restitution = restitution;
        self
    }

    pub fn filter(mut self, filter: CollisionFilter) -> Self {
        self.filter = filter;
        self
    }

    pub fn trigger(mut self) -> Self {
        self.kind = ColliderKind::Trigger;
        self
    }

    pub fn user_data(mut self, value: u64) -> Self {
        self.user_data = value;
        self
    }

    pub fn one_way(mut self, direction: Vec3) -> Self {
        self.one_way = Some(direction);
        self
    }

    fn check(&self) -> Result<(), PhysicsError> {
        let amount = |v: f32| v.is_finite() && v >= 0.0;
        if !self.shape.is_valid() {
            Err(PhysicsError::InvalidShape)
        } else if !self.pose.is_valid() {
            Err(PhysicsError::InvalidPose)
        } else if !(amount(self.density)
            && amount(self.friction)
            && amount(self.restitution)
            && amount(self.rolling)
            && self.one_way.is_none_or(|v| bounded(v) && v != Vec3::ZERO))
        {
            Err(PhysicsError::InvalidValue)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone)]
pub struct Collider {
    pub(super) shape: Shape,
    pub(super) local: Pose,
    pub(super) world: Pose,
    pub(super) bounds: Aabb,
    /// An unrotated box without a body. `bounds` is then exact.
    pub(super) aligned: bool,
    /// Legacy colliders built from non-numbers never match anything.
    pub(super) disabled: bool,
    pub(super) proxy: u32,
    /// Insertion order, which legacy queries follow.
    pub(super) order: u64,
    pub(super) body: Option<BodyId>,
    pub(super) filter: CollisionFilter,
    pub(super) kind: ColliderKind,
    pub(super) density: f32,
    pub(super) friction: f32,
    pub(super) restitution: f32,
    pub(super) user_data: u64,
    pub(super) one_way: Option<Vec3>,
    pub(super) rolling: f32,
    pub(super) volume: Option<ForceVolume>,
}

impl Collider {
    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// World pose.
    pub fn pose(&self) -> Pose {
        self.world
    }

    pub fn local_pose(&self) -> Pose {
        self.local
    }

    /// World-space bounds.
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }

    pub fn body(&self) -> Option<BodyId> {
        self.body
    }

    pub fn filter(&self) -> CollisionFilter {
        self.filter
    }

    pub fn kind(&self) -> ColliderKind {
        self.kind
    }

    pub fn density(&self) -> f32 {
        self.density
    }

    pub fn friction(&self) -> f32 {
        self.friction
    }

    pub fn rolling_resistance(&self) -> f32 {
        self.rolling
    }

    pub fn restitution(&self) -> f32 {
        self.restitution
    }

    pub fn user_data(&self) -> u64 {
        self.user_data
    }

    /// The solid side of a one-way surface in world space.
    pub fn one_way(&self) -> Option<Vec3> {
        self.one_way
            .map(|v| self.world.rotation.rotate(v).normalize_or(Vec3::Y))
    }

    fn place(&mut self, parent: Pose) {
        self.world = if self.body.is_some() {
            parent.compose(self.local)
        } else {
            self.local
        };
        self.aligned = self.body.is_none()
            && matches!(self.shape, Shape::Box { .. })
            && self.world.rotation == Quat::IDENTITY;
        self.bounds = self.shape.aabb(self.world);
    }
}

/// Extra room around tree leaves, in world units.
const DEFAULT_ROLLING_RESISTANCE: f32 = 0.02;

pub(super) const TREE_MARGIN: f32 = 0.1;

/// Static colliders, rigid bodies and joints in one world. Queries see all of
/// them. Cloning snapshots the simulation exactly.
#[derive(Clone)]
pub struct PhysicsWorld {
    pub gravity: Vec3,
    pub(super) colliders: Arena<Collider>,
    pub(super) bodies: Arena<RigidBody>,
    /// Collider slots in insertion order, each with its sequence number.
    /// Removed ones stay as `NONE` until they are half of the list.
    pub(super) order: Vec<(u64, u32)>,
    pub(super) removed: usize,
    pub(super) next_order: u64,
    pub(super) tree: Tree,
    pub settings: SimulationSettings,
    pub(super) joints: Arena<Joint>,
    pub(super) contacts: Vec<Contact>,
    pub(super) touching: Vec<Touch>,
    pub(super) overlapping: Vec<(ColliderId, ColliderId)>,
    pub(super) contact_events: Vec<ContactEvent>,
    pub(super) trigger_events: Vec<OverlapEvent>,
    pub(super) joint_events: Vec<JointEvent>,
    pub(super) pending_contacts: Vec<ContactEvent>,
    pub(super) pending_triggers: Vec<OverlapEvent>,
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self {
            gravity: Vec3(0.0, -9.81, 0.0),
            colliders: Arena::default(),
            bodies: Arena::default(),
            order: Vec::new(),
            removed: 0,
            next_order: 0,
            tree: Tree::default(),
            settings: SimulationSettings::default(),
            joints: Arena::default(),
            contacts: Vec::new(),
            touching: Vec::new(),
            overlapping: Vec::new(),
            contact_events: Vec::new(),
            trigger_events: Vec::new(),
            joint_events: Vec::new(),
            pending_contacts: Vec::new(),
            pending_triggers: Vec::new(),
        }
    }
}

/// Center and half extents of possibly huge legacy bounds.
fn box_parts(bounds: Aabb) -> (Vec3, Vec3) {
    let clamp = |v: Vec3| v.max(Vec3::ONE * -LIMIT).min(Vec3::ONE * LIMIT);
    let (min, max) = (clamp(bounds.min), clamp(bounds.max));
    (min * 0.5 + max * 0.5, max * 0.5 - min * 0.5)
}

fn has_nan(bounds: Aabb) -> bool {
    bounds
        .min
        .to_array()
        .into_iter()
        .chain(bounds.max.to_array())
        .any(f32::is_nan)
}

impl PhysicsWorld {
    pub fn add_collider(&mut self, bounds: Aabb) -> ColliderId {
        self.add_filtered_collider(bounds, CollisionFilter::ALL, ColliderKind::Solid)
    }

    /// Adds a static axis-aligned box. Bounds containing NaN are stored inert.
    pub fn add_filtered_collider(
        &mut self,
        bounds: Aabb,
        filter: CollisionFilter,
        kind: ColliderKind,
    ) -> ColliderId {
        let disabled = has_nan(bounds);
        let bounds = if disabled {
            Aabb::new(Vec3::ZERO, Vec3::ZERO)
        } else {
            bounds
        };
        let (center, half) = box_parts(bounds);
        let desc = ColliderDesc::new(Shape::Box { half })
            .at(center)
            .filter(filter)
            .material(0.6, 0.0);
        let id = self.store(ColliderDesc { kind, ..desc }, None, disabled);
        if let Some(collider) = self.colliders.get_mut(id.slot()) {
            collider.bounds = bounds;
            let proxy = collider.proxy;
            self.tree.update(proxy, bounds, TREE_MARGIN, Vec3::ZERO);
        }
        id
    }

    /// Adds a shape, optionally attached to a body.
    pub fn insert_collider(
        &mut self,
        desc: ColliderDesc,
        body: Option<BodyId>,
    ) -> Result<ColliderId, PhysicsError> {
        desc.check()?;
        if let Some(id) = body {
            let owner = self.body(id).ok_or(PhysicsError::UnknownHandle)?;
            if owner.kind() == BodyKind::Dynamic && !desc.shape.is_convex() {
                return Err(PhysicsError::ConcaveDynamic);
            }
        }
        let desc = ColliderDesc {
            pose: desc.pose.normalized(),
            ..desc
        };
        let id = self.store(desc, body, false);
        if let Some(body) = body {
            if let Some(owner) = self.bodies.get_mut(body.slot()) {
                owner.colliders.push(id);
                owner.wake();
            }
            self.update_mass(body);
        }
        let bounds = self.colliders.get(id.slot()).map(|c| c.bounds);
        if let Some(bounds) = bounds {
            self.wake_area(bounds);
        }
        Ok(id)
    }

    fn store(&mut self, desc: ColliderDesc, body: Option<BodyId>, disabled: bool) -> ColliderId {
        let parent = body
            .and_then(|id| self.body(id))
            .map_or(Pose::IDENTITY, |b| b.pose);
        let mut collider = Collider {
            shape: desc.shape,
            local: desc.pose,
            world: desc.pose,
            bounds: Aabb::new(Vec3::ZERO, Vec3::ZERO),
            aligned: false,
            disabled,
            proxy: NONE,
            order: self.next_order,
            body,
            filter: desc.filter,
            kind: desc.kind,
            density: desc.density,
            friction: desc.friction,
            restitution: desc.restitution,
            user_data: desc.user_data,
            one_way: desc.one_way,
            volume: None,
            rolling: desc.rolling,
        };
        self.next_order += 1;
        collider.place(parent);
        let bounds = collider.bounds;
        let id = ColliderId::from_slot(self.colliders.insert(collider));
        let proxy = self.tree.insert(bounds, TREE_MARGIN, id.slot().0);
        if let Some(collider) = self.colliders.get_mut(id.slot()) {
            collider.proxy = proxy;
        }
        self.order.push((self.next_order - 1, id.slot().0));
        id
    }

    /// Removes a collider. Contacts and overlaps end on the next `simulate`.
    pub fn remove_collider(&mut self, id: ColliderId) -> bool {
        let Some(collider) = self.colliders.remove(id.slot()) else {
            return false;
        };
        self.forget_collider(id);
        self.tree.remove(collider.proxy);
        if let Ok(at) = self
            .order
            .binary_search_by_key(&collider.order, |&(order, _)| order)
        {
            self.order[at].1 = NONE;
            self.removed += 1;
        }
        if self.removed * 2 > self.order.len() {
            self.order.retain(|&(_, index)| index != NONE);
            self.removed = 0;
        }
        self.wake_area(collider.bounds);
        if let Some(body) = collider.body {
            if let Some(owner) = self.bodies.get_mut(body.slot()) {
                owner.colliders.retain(|&c| c != id);
                owner.wake();
            }
            self.update_mass(body);
        }
        true
    }

    pub fn collider(&self, id: ColliderId) -> Option<&Collider> {
        self.colliders.get(id.slot())
    }

    /// Live colliders in slot order.
    pub fn colliders(&self) -> impl Iterator<Item = (ColliderId, &Collider)> {
        self.colliders
            .iter()
            .map(|(slot, c)| (ColliderId::from_slot(slot), c))
    }

    /// Live colliders in insertion order.
    pub(super) fn ordered(&self) -> impl Iterator<Item = (ColliderId, &Collider)> + Clone {
        self.order.iter().filter_map(|&(_, index)| {
            let collider = self.colliders.at(index)?;
            let id = ColliderId::from_slot((index, self.colliders.generation(index)));
            Some((id, collider))
        })
    }

    fn edit(&mut self, id: ColliderId, change: impl FnOnce(&mut Collider)) -> bool {
        let Some(body) = self.colliders.get(id.slot()).map(|c| c.body) else {
            return false;
        };
        let parent = body
            .and_then(|b| self.body(b))
            .map_or(Pose::IDENTITY, |b| b.pose);
        let Some(collider) = self.colliders.get_mut(id.slot()) else {
            return false;
        };
        let before = collider.bounds;
        // A trigger has no mass, and without a force volume it cannot push.
        let trigger = collider.kind == ColliderKind::Trigger;
        let inert = trigger && collider.volume.is_none();
        change(collider);
        collider.place(parent);
        let (proxy, after) = (collider.proxy, collider.bounds);
        self.tree.update(proxy, after, TREE_MARGIN, Vec3::ZERO);
        if !inert {
            self.wake_area(before);
            self.wake_area(after);
        }
        if let Some(body) = body {
            if !trigger {
                self.update_mass(body);
            }
            self.wake(body);
        }
        true
    }

    /// Replaces a collider that has no body with an axis-aligned box.
    pub fn set_collider(&mut self, id: ColliderId, bounds: Aabb) -> bool {
        if has_nan(bounds) || self.collider(id).is_none_or(|c| c.body.is_some()) {
            return false;
        }
        let (center, half) = box_parts(bounds);
        self.edit(id, |c| {
            c.shape = Shape::Box { half };
            c.local = Pose::at(center);
            c.disabled = false;
        });
        // `place` rounds through center and half. Keep the caller's corners.
        if let Some(collider) = self.colliders.get_mut(id.slot()) {
            collider.bounds = bounds;
            let proxy = collider.proxy;
            self.tree.update(proxy, bounds, TREE_MARGIN, Vec3::ZERO);
        }
        true
    }

    /// Sets the local pose, which is the world pose without a body.
    pub fn set_collider_pose(&mut self, id: ColliderId, pose: Pose) -> bool {
        pose.is_valid() && self.edit(id, |c| c.local = pose.normalized())
    }

    pub fn set_collider_shape(&mut self, id: ColliderId, shape: Shape) -> bool {
        let dynamic = self
            .collider(id)
            .and_then(|c| c.body)
            .and_then(|b| self.body(b))
            .is_some_and(|b| b.kind() == BodyKind::Dynamic);
        shape.is_valid() && (shape.is_convex() || !dynamic) && self.edit(id, |c| c.shape = shape)
    }

    pub fn set_collider_filter(&mut self, id: ColliderId, filter: CollisionFilter) -> bool {
        self.edit(id, |c| c.filter = filter)
    }

    pub fn set_collider_material(
        &mut self,
        id: ColliderId,
        friction: f32,
        restitution: f32,
    ) -> bool {
        let valid = |v: f32| v.is_finite() && v >= 0.0;
        valid(friction)
            && valid(restitution)
            && self.edit(id, |c| {
                c.friction = friction;
                c.restitution = restitution;
            })
    }

    pub fn set_collider_density(&mut self, id: ColliderId, density: f32) -> bool {
        density.is_finite() && density >= 0.0 && self.edit(id, |c| c.density = density)
    }

    pub fn set_collider_user_data(&mut self, id: ColliderId, user_data: u64) -> bool {
        self.colliders
            .get_mut(id.slot())
            .map(|c| c.user_data = user_data)
            .is_some()
    }

    /// Moves a body's colliders to its current pose.
    pub(super) fn refresh_colliders(&mut self, id: BodyId) {
        let Some(body) = self.bodies.get(id.slot()) else {
            return;
        };
        let pose = body.pose;
        for &collider in &body.colliders {
            if let Some(c) = self.colliders.get_mut(collider.slot()) {
                c.place(pose);
                self.tree.update(c.proxy, c.bounds, TREE_MARGIN, Vec3::ZERO);
            }
        }
    }

    /// Wakes sleeping bodies whose colliders come near `area`.
    pub(super) fn wake_area(&mut self, area: Aabb) {
        let area = area.inflated(TREE_MARGIN);
        let (colliders, bodies) = (&self.colliders, &mut self.bodies);
        self.tree.query(area, |index| {
            if let Some(body) = colliders.at(index).and_then(|c| c.body) {
                if let Some(body) = bodies.get_mut(body.slot()) {
                    if body.sleeping {
                        body.wake();
                    }
                }
            }
        });
    }

    pub(super) fn wake_touching(&mut self, id: BodyId) {
        let areas: Vec<Aabb> = self
            .body(id)
            .map(|b| {
                b.colliders
                    .iter()
                    .filter_map(|&c| self.collider(c).map(|c| c.bounds))
                    .collect()
            })
            .unwrap_or_default();
        for area in areas {
            self.wake_area(area);
        }
    }
}
