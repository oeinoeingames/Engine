//! Wireframe lines describing the world, for any renderer.

use core::f32::consts::PI;

use super::{Aabb, BodyKind, ColliderKind, PhysicsWorld, Pose, Shape};
use crate::Vec3;

/// Linear RGB of a debug line.
pub type LineColor = [f32; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DebugOptions {
    pub shapes: bool,
    pub contacts: bool,
    pub joints: bool,
    pub bounds: bool,
}

impl Default for DebugOptions {
    fn default() -> Self {
        Self {
            shapes: true,
            contacts: true,
            joints: true,
            bounds: false,
        }
    }
}

const STATIC: LineColor = [0.55, 0.55, 0.55];
const KINEMATIC: LineColor = [0.2, 0.45, 1.0];
const AWAKE: LineColor = [0.2, 1.0, 0.35];
const ASLEEP: LineColor = [0.1, 0.35, 0.2];
const TRIGGER: LineColor = [1.0, 0.85, 0.1];
const CONTACT: LineColor = [1.0, 0.15, 0.1];
const NORMAL: LineColor = [1.0, 1.0, 1.0];
const JOINT: LineColor = [1.0, 0.2, 0.9];
const BOUNDS: LineColor = [0.35, 0.2, 0.55];

type Sink<'a> = dyn FnMut(Vec3, Vec3, LineColor) + 'a;

const BOX_LINES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

fn cuboid(corners: [Vec3; 8], color: LineColor, line: &mut Sink<'_>) {
    for (a, b) in BOX_LINES {
        line(corners[a], corners[b], color);
    }
}

/// An arc from `u` toward `v` around `center`.
fn arc(center: Vec3, u: Vec3, v: Vec3, turns: f32, color: LineColor, line: &mut Sink<'_>) {
    let segments = (turns * 16.0) as usize;
    let at = |i: usize| {
        let angle = i as f32 / segments as f32 * turns * 2.0 * PI;
        center + u * libm::cosf(angle) + v * libm::sinf(angle)
    };
    for i in 0..segments {
        line(at(i), at(i + 1), color);
    }
}

fn shape_lines(shape: &Shape, pose: Pose, bounds: Aabb, color: LineColor, line: &mut Sink<'_>) {
    let axis = |v: Vec3| pose.rotation.rotate(v);
    let (x, y, z) = (axis(Vec3::X), axis(Vec3::Y), axis(Vec3::Z));
    let center = pose.position;
    match shape {
        Shape::Sphere { radius } => {
            let r = *radius;
            arc(center, x * r, y * r, 1.0, color, line);
            arc(center, y * r, z * r, 1.0, color, line);
            arc(center, z * r, x * r, 1.0, color, line);
        }
        Shape::Capsule {
            radius,
            half_height,
        } => {
            let r = *radius;
            let (top, bottom) = (center + y * *half_height, center - y * *half_height);
            for end in [top, bottom] {
                arc(end, x * r, z * r, 1.0, color, line);
            }
            for side in [x, -x, z, -z] {
                line(top + side * r, bottom + side * r, color);
            }
            for side in [x, z] {
                arc(top, side * r, y * r, 0.5, color, line);
                arc(bottom, side * r, -y * r, 0.5, color, line);
            }
        }
        Shape::Box { half } => {
            let corners = Aabb::new(-*half, *half)
                .corners()
                .map(|p| pose.transform_point(p));
            cuboid(corners, color, line);
        }
        Shape::Hull(hull) => {
            for &[a, b] in hull.edges() {
                let point = |i: u16| pose.transform_point(hull.vertices()[usize::from(i)]);
                line(point(a), point(b), color);
            }
        }
        Shape::Mesh(_) | Shape::HeightField(_) => {
            super::contact::world_triangles(shape, pose, bounds, |_, [a, b, c], _| {
                for (from, to) in [(a, b), (b, c), (c, a)] {
                    line(from, to, color);
                }
            });
        }
    }
}

impl PhysicsWorld {
    /// Passes world-space line segments to `line` as `(from, to, color)`.
    pub fn debug_lines(&self, options: DebugOptions, mut line: impl FnMut(Vec3, Vec3, LineColor)) {
        let line: &mut Sink<'_> = &mut line;
        for (_, collider) in self.colliders() {
            if collider.disabled {
                continue;
            }
            if options.shapes {
                let color = if collider.kind == ColliderKind::Trigger {
                    TRIGGER
                } else {
                    match collider.body().and_then(|id| self.body(id)) {
                        None => STATIC,
                        Some(body) => match body.kind() {
                            BodyKind::Static => STATIC,
                            BodyKind::Kinematic => KINEMATIC,
                            BodyKind::Dynamic if body.is_sleeping() => ASLEEP,
                            BodyKind::Dynamic => AWAKE,
                        },
                    }
                };
                shape_lines(
                    &collider.shape,
                    collider.world,
                    collider.bounds,
                    color,
                    line,
                );
            }
            if options.bounds {
                cuboid(collider.bounds.corners(), BOUNDS, line);
            }
        }
        if options.contacts {
            for contact in &self.contacts {
                for point in contact.manifold.points() {
                    let p = point.position;
                    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                        line(p - axis * 0.03, p + axis * 0.03, CONTACT);
                    }
                    line(p, p + contact.manifold.normal * 0.2, NORMAL);
                }
            }
        }
        if options.joints {
            for (id, joint) in self.joints() {
                let Some((a, b)) = self.joint_anchors(id) else {
                    continue;
                };
                let (first, second) = joint.bodies();
                for (body, anchor) in [(first, a), (second, b)] {
                    if let Some(body) = self.body(body) {
                        line(body.center_of_mass(), anchor, JOINT);
                    }
                }
                line(a, b, JOINT);
            }
        }
    }
}
