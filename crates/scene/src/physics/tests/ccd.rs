//! Fast bodies against fixed walls.

use super::dynamics::{floor, run, spawn, STEP};
use super::Random;
use crate::*;

fn shapes() -> [(&'static str, Shape); 5] {
    let corners = Aabb::new(Vec3(-0.15, -0.25, -0.1), Vec3(0.15, 0.25, 0.1)).corners();
    let mut points = corners;
    points[7] = Vec3(0.05, 0.1, 0.02);
    [
        ("sphere", Shape::sphere(0.1)),
        ("capsule", Shape::capsule(0.1, 0.3)),
        ("box", Shape::cuboid(Vec3(0.1, 0.3, 0.2))),
        ("cylinder", Shape::cylinder(0.1, 0.3).unwrap()),
        ("hull", Shape::hull(&points).unwrap()),
    ]
}

/// A wall around the plane `x == 0`.
fn wall(world: &mut PhysicsWorld, thickness: Option<f32>) {
    let shape = match thickness {
        Some(t) => Shape::cuboid(Vec3(t * 0.5, 20.0, 20.0)),
        None => {
            let corners = [
                Vec3(0.0, -20.0, -20.0),
                Vec3(0.0, 20.0, -20.0),
                Vec3(0.0, 20.0, 20.0),
                Vec3(0.0, -20.0, 20.0),
            ];
            let mesh = TriMesh::new(&corners, &[0, 2, 1, 0, 3, 2]).unwrap();
            Shape::Mesh(alloc::sync::Arc::new(mesh))
        }
    };
    world
        .insert_collider(ColliderDesc::new(shape), None)
        .unwrap();
}

#[test]
fn spinning_shapes_never_cross_walls() {
    for thickness in [Some(0.02), Some(0.04), Some(0.6), None] {
        for (name, shape) in shapes() {
            for spin in [0.0, 30.0] {
                let mut random = Random::new(77);
                for shot in 0..300 {
                    let mut world = PhysicsWorld {
                        gravity: Vec3::ZERO,
                        ..PhysicsWorld::default()
                    };
                    wall(&mut world, thickness);
                    let start = Vec3(
                        -random.range(2.0, 6.0),
                        random.range(-3.0, 3.0),
                        random.range(-3.0, 3.0),
                    );
                    let body = spawn(&mut world, start, ColliderDesc::new(shape.clone()));
                    let velocity = Vec3(
                        random.range(20.0, 400.0),
                        random.range(-20.0, 20.0),
                        random.range(-20.0, 20.0),
                    );
                    let angular = random.vector(1.0) * spin;
                    world.set_velocity(body, velocity, angular);
                    for tick in 0..45 {
                        world.simulate(STEP);
                        let x = world.body(body).unwrap().position().0;
                        assert!(
                            x < 0.0,
                            "{name} wall {thickness:?} spin {spin} shot {shot} tick {tick}: {x}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn fast_bodies_keep_sliding_and_can_leave_surfaces() {
    for (name, shape) in shapes() {
        let mut world = PhysicsWorld::default();
        floor(&mut world);
        let height = -shape.aabb(Pose::IDENTITY).min.1;
        let body = world
            .add_body(BodyDesc {
                pose: Pose::at(Vec3(0.0, height, 0.0)),
                linear_velocity: Vec3(60.0, 0.0, 0.0),
                angular_damping: 0.0,
                lock_rotation: [true; 3],
                ..BodyDesc::default()
            })
            .unwrap();
        world
            .insert_collider(ColliderDesc::new(shape).material(0.0, 0.0), Some(body))
            .unwrap();
        run(&mut world, 60);
        let state = world.body(body).unwrap();
        assert!(
            state.position().0 > 59.0 && state.linear_velocity().0 > 59.0,
            "{name}: {:?}",
            state.position()
        );
        // Leaving the floor it rests on is not held back.
        world.set_velocity(body, Vec3(0.0, 40.0, 0.0), Vec3::ZERO);
        let before = world.body(body).unwrap().position().1;
        run(&mut world, 6);
        let risen = world.body(body).unwrap().position().1 - before;
        assert!(risen > 3.5, "{name}: rose {risen}");
    }
}

#[test]
fn a_spinning_capsule_slides_along_a_floor() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let body = spawn(
        &mut world,
        Vec3(0.0, 0.11, 0.0),
        ColliderDesc::new(Shape::capsule(0.1, 0.3))
            .rotated(Quat::from_axis_angle(Vec3::Z, core::f32::consts::FRAC_PI_2))
            .material(0.0, 0.0),
    );
    // Rolling about its own long axis.
    world.set_velocity(body, Vec3(0.0, 0.0, 30.0), Vec3(40.0, 0.0, 0.0));
    run(&mut world, 60);
    let state = world.body(body).unwrap();
    assert!(state.position().2 > 29.0, "{:?}", state.position());
}
