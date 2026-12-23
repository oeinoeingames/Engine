//! Game-thread spatialization. Resolve world geometry before publishing the
//! small scalar command consumed by the real-time mixer.
use crate::{
    audio::Spatial,
    scene::{PhysicsWorld, Vec3},
};
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    pub position: Vec3,
    pub right: Vec3,
    /// Distance in world units at which an unobstructed signal has half gain.
    pub reference_distance: f32,
}
impl Listener {
    pub fn parameters(&self, position: Vec3, occlusion: f32) -> Spatial {
        let delta = position - self.position;
        let distance = delta.length();
        Spatial {
            distance: distance / self.reference_distance.max(0.0001),
            pan: self
                .right
                .normalize_or(Vec3::X)
                .dot(delta.normalize_or(Vec3::ZERO))
                .clamp(-1., 1.),
            occlusion: occlusion.clamp(0., 1.),
        }
    }
    /// Test a finite segment, so geometry behind a source cannot mute it.
    pub fn trace(&self, position: Vec3, world: &PhysicsWorld) -> Spatial {
        self.parameters(
            position,
            if world.raycast(self.position, position).is_some() {
                1.
            } else {
                0.
            },
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Aabb;
    #[test]
    fn finite_rays_do_not_occlude_the_nearer_source_or_the_other_channel() {
        let l = Listener {
            position: Vec3::ZERO,
            right: Vec3::X,
            reference_distance: 3.,
        };
        let mut w = PhysicsWorld::default();
        w.add_collider(Aabb::from_center_half_size(
            Vec3(-2., 0., 0.),
            Vec3(0.1, 1., 1.),
        ));
        assert_eq!(
            l.trace(Vec3(-3., 0., 0.), &w),
            Spatial {
                pan: -1.,
                distance: 1.,
                occlusion: 1.
            }
        );
        assert_eq!(l.trace(Vec3(-1., 0., 0.), &w).occlusion, 0.);
        assert_eq!(
            l.trace(Vec3(3., 0., 0.), &w),
            Spatial {
                pan: 1.,
                distance: 1.,
                occlusion: 0.
            }
        );
        assert_eq!(l.trace(Vec3::ZERO, &w), Spatial::default());
    }
}
