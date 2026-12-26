use crate::{Aabb, Camera, CollisionFilter, PhysicsWorld, Vec2, Vec3};

/// An XY camera with screen coordinates measured in pixels from the top left.
/// World and screen Y both increase downwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera2d {
    pub center: Vec2,
    pub viewport: Vec2,
    pub zoom: f32,
}

impl Camera2d {
    /// Centers the target and confines the view to the XY extent of the world.
    /// If the viewport exceeds an extent, that axis centers the world.
    pub fn follow(&mut self, target: Vec2, bounds: Option<Aabb>) {
        let Some(bounds) = bounds else {
            self.center = target;
            return;
        };
        let half_width = self.viewport.0.max(0.0) * 0.5 / self.valid_zoom();
        let half_height = self.viewport.1.max(0.0) * 0.5 / self.valid_zoom();
        self.center = Vec2(
            Self::constrain(target.0, bounds.min.0, bounds.max.0, half_width),
            Self::constrain(target.1, bounds.min.1, bounds.max.1, half_height),
        );
    }

    pub fn world_to_screen(self, point: Vec2) -> Vec2 {
        let offset = point - self.center;
        let zoom = self.valid_zoom();
        Vec2(
            offset.0 * zoom + self.viewport.0 * 0.5,
            offset.1 * zoom + self.viewport.1 * 0.5,
        )
    }

    pub fn screen_to_world(self, point: Vec2) -> Vec2 {
        let zoom = self.valid_zoom();
        Vec2(
            self.center.0 + (point.0 - self.viewport.0 * 0.5) / zoom,
            self.center.1 + (point.1 - self.viewport.1 * 0.5) / zoom,
        )
    }

    fn constrain(target: f32, min: f32, max: f32, half_view: f32) -> f32 {
        let low = min + half_view;
        let high = max - half_view;
        if low <= high {
            target.clamp(low, high)
        } else {
            min * 0.5 + max * 0.5
        }
    }

    fn valid_zoom(self) -> f32 {
        if self.zoom.is_finite() && self.zoom > 0.0 {
            self.zoom
        } else {
            1.0
        }
    }
}

/// An orbit camera in radians, looking towards negative Z at yaw zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

impl OrbitCamera {
    /// Converts right and forward input into horizontal world-space direction.
    pub fn movement(&self, right: f32, forward: f32) -> Vec3 {
        let (sin, cos) = self.heading();
        Vec3(cos, 0.0, -sin) * right - Vec3(sin, 0.0, cos) * forward
    }

    /// Builds a 16:9 camera and shortens its orbit when a matching solid blocks
    /// the target-to-eye segment. The caller can adjust projection on the result.
    pub fn camera(&self, target: Vec3, world: &PhysicsWorld, filter: CollisionFilter) -> Camera {
        let (sin, cos) = self.heading();
        let pitch = if self.pitch.is_finite() {
            self.pitch.clamp(-1.55, 1.55)
        } else {
            0.0
        };
        let horizontal = libm::cosf(pitch);
        let offset = Vec3(sin * horizontal, libm::sinf(pitch), cos * horizontal);
        let mut distance = if self.distance.is_finite() {
            self.distance.max(0.001)
        } else {
            1.0
        };
        if let Some(hit) = world.raycast_filtered(target, target + offset * distance, filter) {
            distance = (hit.distance - 0.08).clamp(0.001, distance);
        }
        Camera {
            eye: target + offset * distance,
            target,
            up: Vec3::Y,
            vertical_fov: core::f32::consts::FRAC_PI_3,
            aspect: 16.0 / 9.0,
            near: 0.05,
            far: 250.0,
        }
    }

    fn heading(&self) -> (f32, f32) {
        if self.yaw.is_finite() {
            (libm::sinf(self.yaw), libm::cosf(self.yaw))
        } else {
            (0.0, 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColliderKind;

    #[test]
    fn follow_clamps_large_and_small_view_axes() {
        let mut camera = Camera2d {
            center: Vec2::ZERO,
            viewport: Vec2(200.0, 100.0),
            zoom: 2.0,
        };
        let bounds = Aabb::new(Vec3::ZERO, Vec3(200.0, 30.0, 0.0));
        camera.follow(Vec2(0.0, 100.0), Some(bounds));
        assert_eq!(camera.center, Vec2(50.0, 15.0));
        let pixel = camera.world_to_screen(camera.center);
        assert_eq!(pixel, Vec2(100.0, 50.0));
        assert_eq!(camera.screen_to_world(pixel), camera.center);
    }

    #[test]
    fn orbit_shortens_against_a_matching_wall() {
        let mut world = PhysicsWorld::default();
        let bounds = |z| Aabb::from_center_half_size(Vec3(0.0, 0.0, z), Vec3(2.0, 2.0, 0.5));
        world.add_filtered_collider(bounds(1.0), CollisionFilter::ALL, ColliderKind::Trigger);
        world.add_filtered_collider(bounds(2.0), CollisionFilter::new(4, 1), ColliderKind::Solid);
        world.add_filtered_collider(bounds(4.0), CollisionFilter::new(2, 1), ColliderKind::Solid);
        let orbit = OrbitCamera {
            yaw: 0.0,
            pitch: 0.0,
            distance: 6.0,
        };
        let camera = orbit.camera(Vec3::ZERO, &world, CollisionFilter::new(1, 2));
        assert!((camera.eye.2 - 3.42).abs() < 0.001);
        assert_eq!(orbit.movement(1.0, 1.0), Vec3(1.0, 0.0, -1.0));
    }
}
