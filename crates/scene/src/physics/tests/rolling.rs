//! Rolling resistance and piles coming to rest.

use alloc::{sync::Arc, vec::Vec};

use super::dynamics::{floor, run, spawn, STEP};
use super::Random;
use crate::*;

#[test]
fn rolling_resistance_stops_balls_and_can_be_turned_off() {
    for shape in [Shape::sphere(0.3), Shape::capsule(0.3, 0.4)] {
        let travel = |resistance: f32| {
            let mut world = PhysicsWorld::default();
            floor(&mut world);
            let lying = Quat::from_axis_angle(Vec3::X, core::f32::consts::FRAC_PI_2);
            let ball = spawn(
                &mut world,
                Vec3(0.0, 0.3, 0.0),
                ColliderDesc::new(shape.clone())
                    .rotated(lying)
                    .rolling_resistance(resistance),
            );
            world.set_velocity(ball, Vec3(0.6, 0.0, 0.0), Vec3(0.0, 0.0, -2.0));
            run(&mut world, 1200);
            let body = world.body(ball).unwrap();
            (body.position().0, body.is_sleeping())
        };
        let (stopped, asleep) = travel(0.01);
        assert!(asleep && stopped > 1.0 && stopped < 5.0, "{stopped}");
        // Only the slight angular damping slows it then.
        let (free, asleep) = travel(0.0);
        assert!(!asleep && free > 9.0, "{free}");
    }
}

#[test]
fn a_mixed_pile_on_uneven_ground_falls_asleep() {
    let cells: u32 = 12;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for z in 0..=cells {
        for x in 0..=cells {
            let height = 0.5 * (libm::sinf(x as f32 * 0.7) + libm::cosf(z as f32 * 0.6));
            vertices.push(Vec3(x as f32 - 6.0, height, z as f32 - 6.0));
        }
    }
    for z in 0..cells {
        for x in 0..cells {
            let a = z * (cells + 1) + x;
            let b = a + cells + 1;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    for seed in [3, 11, 29] {
        let mut world = PhysicsWorld::default();
        let ground = TriMesh::new(&vertices, &indices).unwrap();
        world
            .insert_collider(ColliderDesc::new(Shape::Mesh(Arc::new(ground))), None)
            .unwrap();
        for (x, z, half) in [
            (-6.5, 0.0, Vec3(0.5, 10.0, 7.0)),
            (6.5, 0.0, Vec3(0.5, 10.0, 7.0)),
            (0.0, -6.5, Vec3(7.0, 10.0, 0.5)),
            (0.0, 6.5, Vec3(7.0, 10.0, 0.5)),
        ] {
            world
                .insert_collider(
                    ColliderDesc::new(Shape::cuboid(half)).at(Vec3(x, 5.0, z)),
                    None,
                )
                .unwrap();
        }
        let mut random = Random::new(seed);
        let mut bodies = Vec::new();
        for i in 0..60 {
            let shape = match i % 4 {
                0 => Shape::sphere(random.range(0.2, 0.5)),
                1 => Shape::capsule(0.25, random.range(0.1, 0.6)),
                2 => Shape::cuboid(Vec3(
                    random.range(0.15, 0.6),
                    random.range(0.15, 0.6),
                    random.range(0.15, 0.6),
                )),
                _ => Shape::cylinder(0.3, 0.4).unwrap(),
            };
            let at = Vec3(
                random.range(-4.5, 4.5),
                2.0 + i as f32 * 0.2,
                random.range(-4.5, 4.5),
            );
            bodies.push(spawn(&mut world, at, ColliderDesc::new(shape)));
        }
        for _ in 0..1800 {
            world.simulate(STEP);
        }
        let awake = bodies
            .iter()
            .filter(|&&id| !world.body(id).unwrap().is_sleeping())
            .count();
        assert_eq!(awake, 0, "seed {seed}");
    }
}
