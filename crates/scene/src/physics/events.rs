//! Trigger sampling for moving boxes and the events produced by `simulate`.

use alloc::vec::Vec;

use super::{Aabb, BodyId, ColliderId, ColliderKind, CollisionFilter, JointId, PhysicsWorld};
use crate::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerPhase {
    Enter,
    Stay,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TriggerEvent {
    pub collider: ColliderId,
    pub phase: TriggerPhase,
}

/// Tracks one body's trigger contacts in a single world. Create a fresh
/// tracker when replacing that world or resetting the body's history.
#[derive(Clone, Default)]
pub struct TriggerTracker {
    previous: Vec<ColliderId>,
    current: Vec<ColliderId>,
    events: Vec<TriggerEvent>,
}

impl TriggerTracker {
    /// Samples the final bounds once per fixed tick. Events are sorted by
    /// collider index. A trigger crossed entirely within one tick is not sampled.
    pub fn update(
        &mut self,
        world: &PhysicsWorld,
        bounds: Aabb,
        filter: CollisionFilter,
    ) -> &[TriggerEvent] {
        self.sample(world, bounds, filter);
        &self.events
    }

    /// Samples a fixed-size box translated along a straight path this tick.
    /// A trigger crossed in between samples emits Enter followed by Exit.
    /// Pass the box at the start of the tick and its actual final center.
    pub fn update_swept(
        &mut self,
        world: &PhysicsWorld,
        start: Aabb,
        end_center: Vec3,
        filter: CollisionFilter,
    ) -> &[TriggerEvent] {
        let half_size = start.size() * 0.5;
        let end = Aabb::from_center_half_size(end_center, half_size);
        self.sample(world, end, filter);
        // After sampling, current holds the previous tick's indices.
        for collider in world.swept_trigger_overlaps(start, end_center, filter) {
            if self.previous.binary_search(&collider).is_err()
                && self.current.binary_search(&collider).is_err()
            {
                self.events.push(TriggerEvent {
                    collider,
                    phase: TriggerPhase::Enter,
                });
                self.events.push(TriggerEvent {
                    collider,
                    phase: TriggerPhase::Exit,
                });
            }
        }
        self.events
            .sort_unstable_by_key(|event| (event.collider, event.phase == TriggerPhase::Exit));
        &self.events
    }

    fn sample(&mut self, world: &PhysicsWorld, bounds: Aabb, filter: CollisionFilter) {
        self.current.clear();
        self.current
            .extend(world.overlaps(bounds, filter, ColliderKind::Trigger));
        // Reused slots can put a newer collider ahead of an older one.
        self.current.sort_unstable();
        self.events.clear();
        let mut previous = self.previous.iter().copied().peekable();
        for collider in self.current.iter().copied() {
            while previous.peek().is_some_and(|&index| index < collider) {
                self.events.push(TriggerEvent {
                    collider: previous.next().expect("peeked collider"),
                    phase: TriggerPhase::Exit,
                });
            }
            let phase = if previous.next_if_eq(&collider).is_some() {
                TriggerPhase::Stay
            } else {
                TriggerPhase::Enter
            };
            self.events.push(TriggerEvent { collider, phase });
        }
        self.events.extend(previous.map(|collider| TriggerEvent {
            collider,
            phase: TriggerPhase::Exit,
        }));
        core::mem::swap(&mut self.previous, &mut self.current);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactPhase {
    Started,
    Persisted,
    Ended,
}

/// A solid contact between two colliders over one `simulate` call.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactEvent {
    pub phase: ContactPhase,
    pub a: ColliderId,
    pub b: ColliderId,
    pub position: Vec3,
    /// From `a` toward `b`.
    pub normal: Vec3,
    /// Total normal impulse delivered during the tick.
    pub impulse: f32,
    /// Largest impulse of a single point, useful for hit sounds.
    pub max_impulse: f32,
}

/// A trigger overlapping a collider attached to a moving body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlapEvent {
    pub trigger: ColliderId,
    pub other: ColliderId,
    pub phase: TriggerPhase,
}

/// A joint removed because it exceeded its breaking impulse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointEvent {
    pub joint: JointId,
    pub a: BodyId,
    pub b: BodyId,
    pub impulse: f32,
}
