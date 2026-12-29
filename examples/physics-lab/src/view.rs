//! Draws collision shapes directly, plus the optional debug lines.

use alloc::vec::Vec;

use crate::PhysicsLab;
use engine::{
    graphics::{rgb, Canvas},
    scene::{
        Camera, ColliderKind, DebugOptions, DirectionalLight, Mat4, Material, Mesh, MeshInstance,
        Quat, SceneBuilder, Shape, Vec3,
    },
};

const SEGMENTS: usize = 16;

/// Unit primitives scaled into place.
pub struct Meshes {
    cube: Mesh,
    sphere: Mesh,
    tube: Mesh,
}

impl Meshes {
    pub fn new() -> Self {
        Self {
            cube: cube(),
            sphere: sphere(),
            tube: tube(),
        }
    }
}

/// A cube spanning -0.5 to 0.5.
fn cube() -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for (normal, u, v) in [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (-Vec3::X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (-Vec3::Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (-Vec3::Z, Vec3::Y, Vec3::X),
    ] {
        let base = positions.len() as u32;
        for (a, b) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
            positions.push((normal * 0.5 + u * a + v * b).to_array());
            normals.push(normal.to_array());
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }
    Mesh::from_indexed(&positions, Some(&normals), None, &indices).expect("cube mesh")
}

fn ring(i: usize) -> (f32, f32) {
    let angle = i as f32 / SEGMENTS as f32 * core::f32::consts::TAU;
    (libm::cosf(angle), libm::sinf(angle))
}

/// A sphere of radius one.
fn sphere() -> Mesh {
    const STACKS: usize = 10;
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for stack in 0..=STACKS {
        let latitude = (stack as f32 / STACKS as f32 - 0.5) * core::f32::consts::PI;
        for i in 0..=SEGMENTS {
            let (cos, sin) = ring(i);
            positions.push([
                cos * libm::cosf(latitude),
                libm::sinf(latitude),
                sin * libm::cosf(latitude),
            ]);
        }
    }
    let row = SEGMENTS as u32 + 1;
    for stack in 0..STACKS as u32 {
        for i in 0..SEGMENTS as u32 {
            let a = stack * row + i;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    Mesh::from_indexed(&positions, Some(&positions.clone()), None, &indices).expect("sphere mesh")
}

/// An open cylinder of radius one from y = -1 to 1.
fn tube() -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    for i in 0..=SEGMENTS {
        let (cos, sin) = ring(i);
        for y in [-1.0, 1.0] {
            positions.push([cos, y, sin]);
            normals.push([cos, 0.0, sin]);
        }
    }
    for i in 0..SEGMENTS as u32 {
        let a = i * 2;
        indices.extend([a, a + 1, a + 2, a + 2, a + 1, a + 3]);
    }
    Mesh::from_indexed(&positions, Some(&normals), None, &indices).expect("tube mesh")
}

fn oriented(center: Vec3, rotation: Quat, size: Vec3) -> Mat4 {
    Mat4::from_axes(
        rotation.rotate(Vec3::X * size.0),
        rotation.rotate(Vec3::Y * size.1),
        rotation.rotate(Vec3::Z * size.2),
        center,
    )
}

fn paint(color: Vec3) -> Material {
    Material::new(color, 0.7, 0.0, 0.0)
}

fn capsule(
    scene: &mut SceneBuilder,
    meshes: &Meshes,
    center: Vec3,
    rotation: Quat,
    (radius, half): (f32, f32),
    material: Material,
) {
    let size = Vec3(radius, half, radius);
    scene.submit(MeshInstance::new(
        &meshes.tube,
        oriented(center, rotation, size),
        material,
    ));
    for end in [-half, half] {
        let at = center + rotation.rotate(Vec3::Y * end);
        scene.submit(MeshInstance::new(
            &meshes.sphere,
            oriented(at, rotation, Vec3::ONE * radius),
            material,
        ));
    }
}

/// A thin unlit bar between two points.
fn line(scene: &mut SceneBuilder, meshes: &Meshes, from: Vec3, to: Vec3, color: Vec3, width: f32) {
    let delta = to - from;
    let length = delta.length();
    if length < 1.0e-4 {
        return;
    }
    let rotation = Quat::from_arc(Vec3::Y, delta);
    let mut instance = MeshInstance::new(
        &meshes.cube,
        oriented((from + to) * 0.5, rotation, Vec3(width, length, width)),
        paint(Vec3::ZERO),
    );
    instance.emission = color;
    scene.submit(instance);
}

impl PhysicsLab {
    pub(crate) fn prepare_view(&mut self) {
        let room = &self.room;
        let feet = room.hero.feet();
        // Follow the character, biased toward the middle of the room.
        let target = Vec3(feet.0 * 0.5, 0.8, feet.2 * 0.5 - 0.5);
        let world = &room.physics.world;
        // Walls are on layer 2 and do not pull the camera in.
        let filter = engine::scene::CollisionFilter { layer: 1, mask: 1 };
        let base: Camera = self.camera.camera(target, world, filter);
        let camera = Camera { far: 80.0, ..base };
        let light = DirectionalLight {
            to_light: Vec3(-0.4, 1.0, 0.5),
            color: Vec3(1.0, 0.95, 0.88),
            intensity: 1.7,
            shadow_center: Vec3::ZERO,
            shadow_radius: 14.0,
            shadow_size: if cfg!(target_os = "none") { 512 } else { 1024 },
        };
        let scene = &mut self.scene;
        let meshes = &self.meshes;
        scene.begin(camera, light, 0.55, Vec3(0.05, 0.07, 0.1));
        let kind_of = |id| {
            room.physics
                .object_of(id)
                .and_then(|name| room.level.object(name))
                .map_or("ragdoll", |object| object.kind.as_str())
        };
        for (id, collider) in world.colliders() {
            if collider.kind() == ColliderKind::Trigger {
                continue;
            }
            // Alternate shades keep stacked crates apart.
            let shade = if id.index() % 2 == 0 { 1.0 } else { 0.7 };
            let color = match kind_of(id) {
                "floor" => Vec3(0.22, 0.24, 0.27),
                "wall" | "post" => Vec3(0.36, 0.39, 0.45),
                "ramp" | "stairs" => Vec3(0.55, 0.48, 0.38),
                "crate" => Vec3(0.85, 0.45, 0.12) * shade,
                "platform" => Vec3(0.15, 0.4, 0.9),
                "door" => Vec3(0.55, 0.2, 0.15),
                _ => Vec3(0.8, 0.7, 0.55),
            };
            let pose = collider.pose();
            match collider.shape() {
                Shape::Box { half } => scene.submit(MeshInstance::new(
                    &meshes.cube,
                    oriented(pose.position, pose.rotation, *half * 2.0),
                    paint(color),
                )),
                Shape::Sphere { radius } => scene.submit(MeshInstance::new(
                    &meshes.sphere,
                    oriented(pose.position, pose.rotation, Vec3::ONE * *radius),
                    paint(color),
                )),
                Shape::Capsule {
                    radius,
                    half_height,
                } => capsule(
                    scene,
                    meshes,
                    pose.position,
                    pose.rotation,
                    (*radius, *half_height),
                    paint(color),
                ),
                // Other shapes only appear as debug lines.
                _ => {}
            }
        }
        let radius = room.hero.config.radius;
        let (_, pose) = room.hero.capsule();
        capsule(
            scene,
            meshes,
            pose.position,
            pose.rotation,
            (radius, room.hero.height() * 0.5 - radius),
            paint(Vec3(0.2, 0.85, 0.45)),
        );
        for pair in room.banner.points().windows(2) {
            line(scene, meshes, pair[0], pair[1], Vec3(0.9, 0.2, 0.3), 0.08);
        }
        if let Some(pool) = room
            .physics
            .collider("pool")
            .and_then(|id| world.collider(id))
        {
            let bounds = pool.bounds();
            let (low, high) = (bounds.min, bounds.max);
            let corners = [
                Vec3(low.0, high.1, low.2),
                Vec3(high.0, high.1, low.2),
                Vec3(high.0, high.1, high.2),
                Vec3(low.0, high.1, high.2),
            ];
            for i in 0..4 {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                line(scene, meshes, a, b, Vec3(0.1, 0.55, 0.9), 0.07);
                let foot = Vec3(a.0, low.1, a.2);
                line(scene, meshes, a, foot, Vec3(0.1, 0.55, 0.9), 0.07);
            }
        }
        if self.debug {
            world.debug_lines(DebugOptions::default(), |from, to, color| {
                let color = Vec3(color[0], color[1], color[2]);
                line(scene, meshes, from, to, color, 0.02);
            });
        }
        self.frame = scene.frame();
    }

    pub(crate) fn draw_hud(&self, canvas: &mut Canvas) {
        canvas.clear(0);
        canvas.paint(|draw| {
            draw.fill(8, 318, 356, 34, rgb(0x0b1220));
            draw.text(
                16,
                324,
                1,
                "WASD move  Q/E turn  Space jump  C crouch",
                rgb(0xfff3e2),
            );
            draw.text(
                16,
                338,
                1,
                "F explode  G debug lines  R reset",
                rgb(0xadbbd0),
            );
        });
    }
}
