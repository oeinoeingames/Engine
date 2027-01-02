//! Rays, shape casts, overlap tests and the box sweeps of kinematic bodies.

mod motion;

mod ray;

use ray::ray_shape;

use alloc::vec::Vec;

use super::{
    contact::{self, Scratch},
    gjk, Aabb, BodyId, Collider, ColliderId, ColliderKind, CollisionFilter, PhysicsBody,
    PhysicsWorld, Pose, Shape,
};
use crate::Vec3;

/// The nearest point where a ray or cast meets a collider. The normal points
/// from the surface back toward the query.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub distance: f32,
    pub position: Vec3,
    /// Zero when a ray starts inside.
    pub normal: Vec3,
    pub collider: Option<ColliderId>,
    pub body: Option<BodyId>,
}

/// The closest surface point of a collider to a query point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointHit {
    pub collider: ColliderId,
    pub body: Option<BodyId>,
    pub position: Vec3,
    /// From the surface toward the query point, or outward when inside.
    pub normal: Vec3,
    pub distance: f32,
    pub inside: bool,
}

/// `closest_point` searches up to this far by overlap alone.
const NEARBY: f32 = 4.0;

/// A caller-supplied condition on query candidates.
pub type QueryPredicate<'a> = &'a dyn Fn(ColliderId, &Collider) -> bool;

/// Which colliders a query considers.
#[derive(Clone, Copy)]
pub struct QueryFilter<'a> {
    pub collision: CollisionFilter,
    pub triggers: bool,
    pub exclude_body: Option<BodyId>,
    pub exclude_collider: Option<ColliderId>,
    pub predicate: Option<QueryPredicate<'a>>,
}

impl Default for QueryFilter<'_> {
    fn default() -> Self {
        Self::new(CollisionFilter::ALL)
    }
}

impl<'a> QueryFilter<'a> {
    pub fn new(collision: CollisionFilter) -> Self {
        Self {
            collision,
            triggers: false,
            exclude_body: None,
            exclude_collider: None,
            predicate: None,
        }
    }

    pub fn with_triggers(mut self) -> Self {
        self.triggers = true;
        self
    }

    pub fn excluding_body(mut self, body: BodyId) -> Self {
        self.exclude_body = Some(body);
        self
    }

    pub fn excluding(mut self, collider: ColliderId) -> Self {
        self.exclude_collider = Some(collider);
        self
    }

    pub fn matching(mut self, predicate: QueryPredicate<'a>) -> Self {
        self.predicate = Some(predicate);
        self
    }

    pub(super) fn accepts(&self, id: ColliderId, c: &Collider) -> bool {
        !c.disabled
            && (self.triggers || c.kind == ColliderKind::Solid)
            && self.collision.matches(c.filter)
            && self.exclude_collider != Some(id)
            && (self.exclude_body.is_none() || c.body != self.exclude_body)
            && self.predicate.is_none_or(|accept| accept(id, c))
    }
}

/// Sweeps a convex core against one collider.
pub(super) fn cast_collider(
    core: &[Vec3],
    radius: f32,
    collider: &Collider,
    delta: Vec3,
    target: f32,
    scratch: &mut Vec<Vec3>,
) -> Option<gjk::CastHit> {
    if collider.shape.is_convex() {
        let other = contact::core_points(&collider.shape, collider.world, scratch);
        return gjk::cast(core, radius, scratch, other, delta, target);
    }
    // The box around the core, moving through the shape's own space.
    let pose = collider.world;
    let local = Aabb::from_points(core.iter().map(|&p| pose.inverse_transform_point(p)))?
        .inflated(radius + target + 0.01);
    let segment = (
        local.center(),
        pose.rotation.inverse_rotate(delta),
        local.size() * 0.5,
    );
    let middle = core.iter().fold(Vec3::ZERO, |sum, &p| sum + p) / core.len() as f32;
    let mut best: Option<gjk::CastHit> = None;
    contact::local_segment(&collider.shape, segment, 1.0, &mut |_, triangle| {
        let corners = triangle.map(|v| pose.transform_point(v));
        let [a, b, c] = corners;
        // Triangles collide from their front side only.
        if (middle - a).dot((b - a).cross(c - a)) >= 0.0 {
            if let Some(hit) = gjk::cast(core, radius, &corners, 0.0, delta, target) {
                if best.is_none_or(|b| hit.t < b.t) {
                    best = Some(hit);
                }
            }
        }
        best.map_or(1.0, |b| b.t)
    });
    best
}

/// Whether a convex core touches a collider.
pub(super) fn core_overlaps(
    core: &[Vec3],
    radius: f32,
    collider: &Collider,
    scratch: &mut Vec<Vec3>,
) -> bool {
    let touching = |other: &[Vec3], extra: f32| {
        gjk::distance(core, other, Vec3::ZERO).is_none_or(|c| c.distance <= radius + extra + 1.0e-5)
    };
    if collider.shape.is_convex() {
        let extra = contact::core_points(&collider.shape, collider.world, scratch);
        return touching(scratch, extra);
    }
    let Some(area) = Aabb::from_points(core.iter().copied()) else {
        return false;
    };
    let mut found = false;
    contact::world_triangles(
        &collider.shape,
        collider.world,
        area.inflated(radius + 1.0e-4),
        |_, corners, _| found |= touching(&corners, 0.0),
    );
    found
}

impl PhysicsWorld {
    pub fn raycast(&self, from: Vec3, to: Vec3) -> Option<RayHit> {
        self.raycast_filtered(from, to, CollisionFilter::ALL)
    }

    /// Returns the nearest matching solid along the segment.
    pub fn raycast_filtered(
        &self,
        from: Vec3,
        to: Vec3,
        filter: CollisionFilter,
    ) -> Option<RayHit> {
        self.raycast_with(from, to, &QueryFilter::new(filter))
    }

    fn ray_hit(&self, id: ColliderId, c: &Collider, from: Vec3, to: Vec3) -> Option<RayHit> {
        let delta = to - from;
        let (t, normal) = if c.aligned {
            c.bounds.segment_entry(from, delta)?
        } else {
            ray_shape(&c.shape, c.world, from, delta)?
        };
        Some(RayHit {
            distance: delta.length() * t,
            position: from + delta * t,
            normal,
            collider: Some(id),
            body: c.body,
        })
    }

    fn id_at(&self, index: u32) -> ColliderId {
        ColliderId::from_slot((index, self.colliders.generation(index)))
    }

    /// The nearest hit along a finite segment.
    pub fn raycast_with(&self, from: Vec3, to: Vec3, filter: &QueryFilter<'_>) -> Option<RayHit> {
        let delta = to - from;
        if !from.is_finite() || !delta.is_finite() {
            return None;
        }
        let length = delta.length();
        let mut best: Option<(RayHit, u64)> = None;
        self.tree.sweep(from, delta, Vec3::ZERO, |index, limit| {
            let id = self.id_at(index);
            let Some(c) = self.collider(id).filter(|c| filter.accepts(id, c)) else {
                return limit;
            };
            let Some(hit) = self.ray_hit(id, c, from, to) else {
                return limit;
            };
            // Equal distances go to the earlier collider.
            if best.as_ref().is_none_or(|(b, order)| {
                hit.distance < b.distance || (hit.distance == b.distance && c.order < *order)
            }) {
                best = Some((hit, c.order));
                if length > 0.0 {
                    return (hit.distance / length * 1.000_001).min(1.0);
                }
            }
            limit
        });
        best.map(|b| b.0)
    }

    /// Every hit along the segment, nearest first.
    pub fn raycast_all(&self, from: Vec3, to: Vec3, filter: &QueryFilter<'_>) -> Vec<RayHit> {
        let mut hits = Vec::new();
        self.tree
            .sweep(from, to - from, Vec3::ZERO, |index, limit| {
                let id = self.id_at(index);
                if let Some(c) = self.collider(id).filter(|c| filter.accepts(id, c)) {
                    hits.extend(self.ray_hit(id, c, from, to).map(|h| (h, c.order)));
                }
                limit
            });
        sorted(hits)
    }

    fn cast_each(
        &self,
        shape: &Shape,
        pose: Pose,
        delta: Vec3,
        gap: f32,
        filter: &QueryFilter<'_>,
        mut found: impl FnMut(RayHit, u64),
    ) {
        if !shape.is_convex() || !shape.is_valid() || !pose.is_valid() || !delta.is_finite() {
            return;
        }
        let pose = pose.normalized();
        let start = shape.aabb(pose);
        let area = start.union(Aabb {
            min: start.min + delta,
            max: start.max + delta,
        });
        let mut core = Vec::new();
        let radius = contact::core_points(shape, pose, &mut core);
        let mut scratch = Vec::new();
        let length = delta.length();
        self.tree.query(area.inflated(gap + 0.01), |index| {
            let id = self.id_at(index);
            let Some(c) = self.collider(id).filter(|c| filter.accepts(id, c)) else {
                return;
            };
            let hit = if delta == Vec3::ZERO {
                core_overlaps(&core, radius, c, &mut scratch).then_some(gjk::CastHit {
                    t: 0.0,
                    normal: Vec3::ZERO,
                    point: pose.position,
                })
            } else {
                cast_collider(&core, radius, c, delta, gap, &mut scratch)
            };
            if let Some(hit) = hit {
                found(
                    RayHit {
                        distance: length * hit.t,
                        position: hit.point,
                        normal: hit.normal,
                        collider: Some(id),
                        body: c.body,
                    },
                    c.order,
                );
            }
        });
    }

    /// Sweeps a convex shape along `delta`. `position` is the contact point.
    /// Surfaces already touched count only when the motion goes into them.
    pub fn cast_shape(
        &self,
        shape: &Shape,
        pose: Pose,
        delta: Vec3,
        filter: &QueryFilter<'_>,
    ) -> Option<RayHit> {
        self.cast_shape_within(shape, pose, delta, 0.0, filter)
    }

    /// Stops the sweep `gap` away from surfaces.
    pub(super) fn cast_shape_within(
        &self,
        shape: &Shape,
        pose: Pose,
        delta: Vec3,
        gap: f32,
        filter: &QueryFilter<'_>,
    ) -> Option<RayHit> {
        let mut best: Option<(RayHit, u64)> = None;
        self.cast_each(shape, pose, delta, gap, filter, |hit, order| {
            if best
                .as_ref()
                .is_none_or(|b| (hit.distance, order) < (b.0.distance, b.1))
            {
                best = Some((hit, order));
            }
        });
        best.map(|b| b.0)
    }

    /// Every collider met by the sweep, nearest first.
    pub fn cast_shape_all(
        &self,
        shape: &Shape,
        pose: Pose,
        delta: Vec3,
        filter: &QueryFilter<'_>,
    ) -> Vec<RayHit> {
        let mut hits = Vec::new();
        self.cast_each(shape, pose, delta, 0.0, filter, |hit, order| {
            hits.push((hit, order));
        });
        sorted(hits)
    }

    /// Colliders touching a convex shape, sorted by handle.
    pub fn overlap_shape(
        &self,
        shape: &Shape,
        pose: Pose,
        filter: &QueryFilter<'_>,
    ) -> Vec<ColliderId> {
        let mut found = Vec::new();
        if !shape.is_convex() || !shape.is_valid() || !pose.is_valid() {
            return found;
        }
        let pose = pose.normalized();
        let mut core = Vec::new();
        let radius = contact::core_points(shape, pose, &mut core);
        let mut scratch = Vec::new();
        self.tree.query(shape.aabb(pose).inflated(0.01), |index| {
            let id = self.id_at(index);
            if let Some(c) = self.collider(id).filter(|c| filter.accepts(id, c)) {
                if core_overlaps(&core, radius, c, &mut scratch) {
                    found.push(id);
                }
            }
        });
        found.sort_unstable();
        found
    }

    /// Colliders containing a point, sorted by handle. Meshes have no inside.
    pub fn contains_point(&self, point: Vec3, filter: &QueryFilter<'_>) -> Vec<ColliderId> {
        let mut found = Vec::new();
        if !point.is_finite() {
            return found;
        }
        let mut scratch = Vec::new();
        self.tree.query(Aabb::new(point, point), |index| {
            let id = self.id_at(index);
            if let Some(c) = self.collider(id).filter(|c| filter.accepts(id, c)) {
                let inside = if c.aligned {
                    c.bounds.contains(point)
                } else {
                    c.shape.is_convex() && core_overlaps(&[point], 0.0, c, &mut scratch)
                };
                if inside {
                    found.push(id);
                }
            }
        });
        found.sort_unstable();
        found
    }

    /// [`Self::closest_point`] for one known collider, without searching.
    pub(super) fn closest_on_collider(
        &self,
        id: ColliderId,
        point: Vec3,
        max_distance: f32,
        filter: &QueryFilter<'_>,
    ) -> Option<PointHit> {
        let c = self.collider(id).filter(|c| filter.accepts(id, c))?;
        let (position, normal, inside) = closest_on(c, point)?;
        let distance = (position - point).length();
        (distance <= max_distance).then_some(PointHit {
            collider: id,
            body: c.body,
            position,
            normal,
            distance,
            inside,
        })
    }

    /// The nearest collider surface within `max_distance`.
    pub fn closest_point(
        &self,
        point: Vec3,
        max_distance: f32,
        filter: &QueryFilter<'_>,
    ) -> Option<PointHit> {
        if !point.is_finite() || max_distance.is_nan() || max_distance < 0.0 {
            return None;
        }
        let reach = max_distance.min(1.0e18);
        let mut best: Option<PointHit> = None;
        let mut consider = |index: u32, limit: f32| {
            let id = self.id_at(index);
            let Some(c) = self.collider(id).filter(|c| filter.accepts(id, c)) else {
                return limit;
            };
            if (c.bounds.closest_point(point) - point).length() > limit && !c.bounds.contains(point)
            {
                return limit;
            }
            let Some((position, normal, inside)) = closest_on(c, point) else {
                return limit;
            };
            let distance = (position - point).length();
            // Equal distances go to the lower handle.
            if distance <= reach
                && best.is_none_or(|b| {
                    distance < b.distance || (distance == b.distance && id < b.collider)
                })
            {
                best = Some(PointHit {
                    collider: id,
                    body: c.body,
                    position,
                    normal,
                    distance,
                    inside,
                });
                return distance;
            }
            limit
        };
        if reach <= NEARBY {
            // A box overlap is cheaper than ordering the nodes by distance.
            let mut found = Vec::new();
            self.tree
                .query(Aabb::new(point, point).inflated(reach), |index| {
                    found.push(index);
                });
            let mut limit = reach;
            for index in found {
                limit = consider(index, limit);
            }
        } else {
            // Nearest boxes first, so the search stops once nothing can be closer.
            self.tree.nearest(point, reach, consider);
        }
        best
    }
}

fn sorted(mut hits: Vec<(RayHit, u64)>) -> Vec<RayHit> {
    hits.sort_by(|a, b| a.0.distance.total_cmp(&b.0.distance).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|h| h.0).collect()
}

/// Surface point, outward-facing normal and containment.
fn closest_on(c: &Collider, point: Vec3) -> Option<(Vec3, Vec3, bool)> {
    let pose = c.world;
    let local = pose.inverse_transform_point(point);
    let world = |p: Vec3, n: Vec3, inside: bool| {
        Some((pose.transform_point(p), pose.rotation.rotate(n), inside))
    };
    let round = |center: Vec3, radius: f32| {
        let offset = local - center;
        let n = offset.normalize_or(Vec3::Y);
        world(center + n * radius, n, offset.length() <= radius)
    };
    match &c.shape {
        Shape::Sphere { radius } => round(Vec3::ZERO, *radius),
        Shape::Capsule {
            radius,
            half_height,
        } => round(
            Vec3(0.0, local.1.clamp(-*half_height, *half_height), 0.0),
            *radius,
        ),
        Shape::Box { half } => {
            let clamped = local.max(-*half).min(*half);
            if clamped != local {
                return world(clamped, (local - clamped).normalize_or(Vec3::Y), false);
            }
            let gaps = [
                half.0 - local.0.abs(),
                half.1 - local.1.abs(),
                half.2 - local.2.abs(),
            ];
            let axis = (0..3)
                .min_by(|&a, &b| gaps[a].total_cmp(&gaps[b]))
                .unwrap_or(0);
            let unit = [Vec3::X, Vec3::Y, Vec3::Z][axis];
            let sign = if local.component(axis) < 0.0 {
                -1.0
            } else {
                1.0
            };
            world(local + unit * (gaps[axis] * sign), unit * sign, true)
        }
        Shape::Hull(hull) => {
            let data = &hull.data;
            let mut shallowest = (f32::MIN, Vec3::Y);
            for (face, &n) in data.normals.iter().enumerate() {
                let distance = n.dot(local - data.vertices[usize::from(data.face(face)[0])]);
                if distance > shallowest.0 {
                    shallowest = (distance, n);
                }
            }
            let (distance, n) = shallowest;
            if distance <= 0.0 {
                return world(local - n * distance, n, true);
            }
            match gjk::distance(&[local], &data.vertices, Vec3::ZERO) {
                Some(found) => world(found.b, (local - found.b).normalize_or(n), false),
                None => world(local, n, true),
            }
        }
        Shape::Mesh(_) | Shape::HeightField(_) => {
            let mut best: Option<(f32, Vec3, Vec3)> = None;
            contact::world_triangles(&c.shape, pose, c.bounds.inflated(0.01), |_, t, _| {
                let normal = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Y);
                let found = gjk::distance(&[point], &t, Vec3::ZERO)
                    .map_or((0.0, point), |h| (h.distance, h.b));
                if best.is_none_or(|b| found.0 < b.0) {
                    best = Some((found.0, found.1, normal));
                }
            });
            best.map(|(_, p, n)| (p, (point - p).normalize_or(n), false))
        }
    }
}
