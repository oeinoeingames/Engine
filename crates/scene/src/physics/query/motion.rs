//! Kinematic box movement and the older trigger queries.

use super::*;

impl PhysicsWorld {
    /// Lists matching collider handles in insertion order, including touch.
    pub fn overlaps(
        &self,
        bounds: Aabb,
        filter: CollisionFilter,
        kind: ColliderKind,
    ) -> impl Iterator<Item = ColliderId> + '_ {
        let mut scratch = Vec::new();
        let core = bounds.corners();
        self.ordered()
            .filter(move |(_, c)| {
                !c.disabled
                    && c.kind == kind
                    && filter.matches(c.filter)
                    && bounds.overlaps(c.bounds)
                    && (c.aligned || core_overlaps(&core, 0.0, c, &mut scratch))
            })
            .map(|(id, _)| id)
    }

    /// Lists matching trigger handles whose interior is crossed by a
    /// translated box. Stationary movement and grazing contacts are excluded.
    pub fn swept_trigger_overlaps(
        &self,
        start: Aabb,
        end_center: Vec3,
        filter: CollisionFilter,
    ) -> impl Iterator<Item = ColliderId> + '_ {
        let start_center = start.center();
        let half_size = start.size() * 0.5;
        let delta = end_center - start_center;
        let core = start.corners();
        let mut scratch = Vec::new();
        self.ordered()
            .filter(move |(_, c)| {
                c.kind == ColliderKind::Trigger
                    && !c.disabled
                    && filter.matches(c.filter)
                    && if c.aligned {
                        c.bounds
                            .expanded(half_size)
                            .crosses_interior(start_center, end_center)
                    } else {
                        delta != Vec3::ZERO
                            && delta.is_finite()
                            && cast_collider(&core, 0.0, c, delta, 0.0, &mut scratch).is_some()
                    }
            })
            .map(|(id, _)| id)
    }

    pub fn step(&self, body: &mut PhysicsBody, seconds: f32) {
        self.step_filtered(body, seconds, CollisionFilter::ALL);
    }

    /// Applies gravity and sweeps the body against matching solids.
    pub fn step_filtered(&self, body: &mut PhysicsBody, seconds: f32, filter: CollisionFilter) {
        if Self::valid_motion(body, seconds) {
            let velocity = body.velocity + self.gravity * seconds;
            if velocity.is_finite() {
                body.velocity = velocity;
                self.move_body(body, seconds, filter);
            }
        }
    }

    pub(in crate::physics) fn valid_motion(body: &PhysicsBody, seconds: f32) -> bool {
        seconds.is_finite()
            && seconds > 0.0
            && body.center.is_finite()
            && body.half_size.is_finite()
            && body.velocity.is_finite()
            && (body.velocity * seconds).is_finite()
    }

    /// Sweeps with the body's current velocity and leaves gravity untouched.
    pub fn move_body(&self, body: &mut PhysicsBody, seconds: f32, filter: CollisionFilter) {
        if !Self::valid_motion(body, seconds) {
            return;
        }
        let half_size = body.half_size.max(-body.half_size);
        let solids = self
            .ordered()
            .map(|(_, c)| c)
            .filter(|c| c.kind == ColliderKind::Solid && !c.disabled && filter.matches(c.filter));
        let boxes = solids
            .clone()
            .filter(|c| c.aligned)
            .map(|c| c.bounds.expanded(half_size));
        let shapes = solids.filter(|c| !c.aligned);
        let shaped = shapes.clone().next().is_some();
        // Resolve shallow pre-existing overlaps before initiating the sweep.
        for bounds in boxes.clone() {
            if let Some(offset) = bounds.depenetration(body.center) {
                body.center += offset;
                Self::stop_inward(body, offset.normalize_or(Vec3::ZERO));
            }
        }
        if shaped {
            self.depenetrate_body(body, half_size, shapes.clone());
        }

        let mut scratch = Vec::new();
        let mut remaining = seconds;
        for _ in 0..3 {
            let delta = body.velocity * remaining;
            let mut contact = boxes
                .clone()
                .filter_map(|bounds| bounds.segment_entry(body.center, delta))
                .filter(|(_, normal)| delta.dot(*normal) < 0.0)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if shaped && delta != Vec3::ZERO {
                let core = body.bounds().corners();
                for collider in shapes.clone() {
                    if let Some(hit) = cast_collider(&core, 0.0, collider, delta, 0.0, &mut scratch)
                    {
                        if contact.is_none_or(|c| hit.t < c.0) {
                            contact = Some((hit.t, hit.normal));
                        }
                    }
                }
            }
            let Some((time, normal)) = contact else {
                body.center += delta;
                break;
            };
            body.center += delta * time + normal * 0.0001;
            Self::stop_inward(body, normal);
            remaining *= 1.0 - time;
        }
    }

    pub(in crate::physics) fn depenetrate_body<'a>(
        &self,
        body: &mut PhysicsBody,
        half: Vec3,
        shapes: impl Iterator<Item = &'a Collider>,
    ) {
        let mut scratch = Scratch::default();
        let mut manifolds = Vec::new();
        let own = Shape::Box { half };
        for collider in shapes {
            if !own.aabb(Pose::at(body.center)).overlaps(collider.bounds) {
                continue;
            }
            manifolds.clear();
            contact::collide(
                (&own, Pose::at(body.center)),
                (&collider.shape, collider.world),
                0.0,
                &mut scratch,
                &mut manifolds,
            );
            let deepest = manifolds
                .iter()
                .map(|m| (m.deepest().separation, m.normal))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((separation, normal)) = deepest.filter(|d| d.0 < 0.0) {
                body.center += normal * (separation - 0.0001);
                Self::stop_inward(body, -normal);
            }
        }
    }

    pub(in crate::physics) fn stop_inward(body: &mut PhysicsBody, normal: Vec3) {
        let speed = body.velocity.dot(normal).min(0.0);
        body.velocity -= normal * speed;
    }
}
