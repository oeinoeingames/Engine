//! Manifolds remembered between ticks.

use super::*;

/// How far a shape may move and turn before its manifold is recomputed.
pub(in crate::physics) const KEEP_DISTANCE: f32 = 0.001;

pub(in crate::physics) const KEEP_COSINE: f32 = 0.999_999_5;

pub(in crate::physics) type ContactKey = (ColliderId, ColliderId, u32);

/// A manifold kept across ticks. `a` sorts before `b`.
#[derive(Clone)]
pub(in crate::physics) struct Contact {
    pub key: ContactKey,
    pub manifold: Manifold,
    pub impulses: Impulses,
    /// Set for box and hull pairs, whose manifolds are worth keeping.
    pub(in crate::physics) origin: Option<Origin>,
}

/// A computed manifold and where the shapes were at the time.
#[derive(Clone, Copy)]
pub(in crate::physics) struct Origin {
    pub(in crate::physics) manifold: Manifold,
    pub(in crate::physics) a: Pose,
    pub(in crate::physics) b: Pose,
}

impl Origin {
    /// The manifold carried along with the shapes, while one has barely moved
    /// against the other since it was computed.
    pub(in crate::physics) fn follow(&self, a: Pose, b: Pose) -> Option<Manifold> {
        let near = |then: Pose, now: Pose| {
            let dot: f32 = then
                .rotation
                .conjugate()
                .rotate(Vec3::X)
                .dot(now.rotation.conjugate().rotate(Vec3::X));
            (now.position - then.position).length() < KEEP_DISTANCE && dot > KEEP_COSINE && {
                let up = then.rotation.conjugate().rotate(Vec3::Y);
                up.dot(now.rotation.conjugate().rotate(Vec3::Y)) > KEEP_COSINE
            }
        };
        if !(near(self.a, a) && near(self.b, b)) {
            return None;
        }
        let mut result = self.manifold;
        result.normal = a
            .rotation
            .rotate(self.a.rotation.inverse_rotate(self.manifold.normal));
        for point in &mut result.points[..self.manifold.count] {
            let on_a = a.transform_point(self.a.inverse_transform_point(point.position));
            let on_b = b.transform_point(self.b.inverse_transform_point(point.position));
            point.separation += (on_b - on_a).dot(result.normal);
            point.position = (on_a + on_b) * 0.5;
        }
        Some(result)
    }
}

impl Contact {
    pub(in crate::physics) fn touching(&self) -> bool {
        self.impulses.total > 0.0 || self.manifold.deepest().separation <= 0.005
    }
}

/// A touching pair as last reported.
#[derive(Clone, Copy)]
pub(in crate::physics) struct Touch {
    pub a: ColliderId,
    pub b: ColliderId,
    pub position: Vec3,
    pub normal: Vec3,
}

/// Carries impulses to the points with matching features, or nearby ones.
pub(in crate::physics) fn carry(old: &Contact, new: &Manifold) -> Impulses {
    let mut result = Impulses::default();
    if old.manifold.normal.dot(new.normal) < 0.7 {
        return result;
    }
    let mut used = [false; 4];
    for (i, point) in new.points().iter().enumerate() {
        let points = old.manifold.points();
        let matched = points
            .iter()
            .enumerate()
            .find(|(j, p)| !used[*j] && p.id == point.id)
            .or_else(|| {
                points
                    .iter()
                    .enumerate()
                    .find(|(j, p)| !used[*j] && (p.position - point.position).length() < 0.02)
            });
        if let Some((j, _)) = matched {
            used[j] = true;
            result.normal[i] = old.impulses.normal[j];
            result.friction[i] = old.impulses.friction[j];
        }
    }
    result
}
