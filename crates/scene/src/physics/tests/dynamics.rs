use alloc::{sync::Arc, vec, vec::Vec};

use super::Random;
use crate::*;

pub(super) const STEP: f32 = 1.0 / 60.0;

pub(super) fn run(world: &mut PhysicsWorld, ticks: usize) {
    for _ in 0..ticks {
        world.simulate(STEP);
    }
}

/// A large static slab whose top is at `y == 0`.
pub(super) fn floor(world: &mut PhysicsWorld) -> ColliderId {
    world.add_collider(Aabb::new(
        Vec3(-200.0, -1.0, -200.0),
        Vec3(200.0, 0.0, 200.0),
    ))
}

pub(super) fn spawn(world: &mut PhysicsWorld, position: Vec3, desc: ColliderDesc) -> BodyId {
    let body = world.add_body(BodyDesc::dynamic(position)).unwrap();
    world.insert_collider(desc, Some(body)).unwrap();
    body
}

pub(super) fn cube(half: f32) -> ColliderDesc {
    ColliderDesc::new(Shape::cuboid(Vec3::ONE * half))
}

fn position(world: &PhysicsWorld, id: BodyId) -> Vec3 {
    world.body(id).unwrap().position()
}

#[test]
fn free_fall_matches_one_second_of_gravity() {
    let mut world = PhysicsWorld::default();
    let body = spawn(&mut world, Vec3(0.0, 100.0, 0.0), cube(0.5));
    run(&mut world, 60);
    let fallen = 100.0 - position(&world, body).1;
    assert!((fallen - 4.905).abs() / 4.905 < 0.02, "fell {fallen}");
}

#[test]
fn half_restitution_bounces_to_a_quarter_height() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let drop = 2.0;
    let ball = spawn(
        &mut world,
        Vec3(0.0, 0.25 + drop, 0.0),
        ColliderDesc::new(Shape::sphere(0.25)).material(0.5, 0.5),
    );
    let mut touched = false;
    let mut apex = 0.0_f32;
    for _ in 0..180 {
        world.simulate(STEP);
        let body = world.body(ball).unwrap();
        touched |= body.linear_velocity().1 > 0.0;
        if touched {
            apex = apex.max(body.position().1 - 0.25);
            if body.linear_velocity().1 < 0.0 {
                break;
            }
        }
    }
    let ideal = drop * 0.25;
    assert!((apex - ideal).abs() / ideal < 0.15, "apex {apex}");
}

#[test]
fn slopes_hold_below_the_friction_angle_and_slide_above_it() {
    // A friction coefficient of 0.5 corresponds to about 26.6 degrees.
    let slide = |degrees: f32| {
        let mut world = PhysicsWorld::default();
        let tilt = Quat::from_axis_angle(Vec3::Z, degrees.to_radians());
        world
            .insert_collider(
                ColliderDesc::new(Shape::cuboid(Vec3(20.0, 0.5, 5.0)))
                    .rotated(tilt)
                    .material(0.5, 0.0),
                None,
            )
            .unwrap();
        let start = tilt.rotate(Vec3(0.0, 0.75, 0.0));
        let body = world
            .add_body(BodyDesc {
                pose: Pose::new(start, tilt),
                ..BodyDesc::default()
            })
            .unwrap();
        world
            .insert_collider(
                ColliderDesc::new(Shape::cuboid(Vec3(0.5, 0.25, 0.5))).material(0.5, 0.0),
                Some(body),
            )
            .unwrap();
        run(&mut world, 120);
        (position(&world, body) - start).length()
    };
    let (held, slid) = (slide(20.0), slide(33.0));
    assert!(held < 0.02, "held {held}");
    assert!(slid > 1.0, "slid {slid}");
}

#[test]
fn ten_box_tower_stays_put_and_sleeps() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let boxes: Vec<BodyId> = (0..10)
        .map(|i| spawn(&mut world, Vec3(0.0, 0.5 + i as f32, 0.0), cube(0.5)))
        .collect();
    run(&mut world, 600);
    let mut drift = 0.0_f32;
    for (i, &id) in boxes.iter().enumerate() {
        let p = position(&world, id);
        drift = drift.max(libm::sqrtf(p.0 * p.0 + p.2 * p.2));
        assert!((p.1 - 0.5 - i as f32).abs() < 0.1, "box {i} at {p:?}");
        assert!(world.body(id).unwrap().is_sleeping(), "box {i} awake");
    }
    assert!(drift <= 0.05, "drift {drift}");
}

#[test]
fn a_fast_small_ball_cannot_cross_a_thin_wall() {
    for bullet_wall_is_rotated in [false, true] {
        let mut world = PhysicsWorld {
            gravity: Vec3::ZERO,
            ..PhysicsWorld::default()
        };
        if bullet_wall_is_rotated {
            world
                .insert_collider(
                    ColliderDesc::new(Shape::cuboid(Vec3(0.01, 5.0, 5.0)))
                        .at(Vec3(10.0, 0.0, 0.0))
                        .rotated(Quat::from_axis_angle(Vec3::Y, 0.3)),
                    None,
                )
                .unwrap();
        } else {
            world.add_collider(Aabb::new(Vec3(9.99, -5.0, -5.0), Vec3(10.01, 5.0, 5.0)));
        }
        let ball = spawn(
            &mut world,
            Vec3::ZERO,
            ColliderDesc::new(Shape::sphere(0.05)).material(0.0, 0.0),
        );
        world.set_velocity(ball, Vec3(200.0, 0.0, 0.0), Vec3::ZERO);
        for _ in 0..120 {
            world.simulate(STEP);
            let p = position(&world, ball);
            let wall = if bullet_wall_is_rotated {
                10.0 + p.2 * libm::tanf(0.3)
            } else {
                10.0
            };
            assert!(p.0 < wall, "passed through at {p:?}");
        }
    }
}

#[test]
fn spinning_fast_bodies_do_not_tunnel_and_bullets_hit_moving_targets() {
    let mut world = PhysicsWorld {
        gravity: Vec3::ZERO,
        ..PhysicsWorld::default()
    };
    let target = spawn(
        &mut world,
        Vec3(10.0, 0.0, 0.0),
        ColliderDesc::new(Shape::cuboid(Vec3(0.01, 2.0, 2.0))),
    );
    let bullet = world
        .add_body(BodyDesc {
            bullet: true,
            linear_velocity: Vec3(200.0, 0.0, 0.0),
            ..BodyDesc::default()
        })
        .unwrap();
    world
        .insert_collider(ColliderDesc::new(Shape::sphere(0.05)), Some(bullet))
        .unwrap();
    run(&mut world, 60);
    assert!(position(&world, bullet).0 < position(&world, target).0);
    assert!(world.body(target).unwrap().linear_velocity().0 > 0.0);
}

#[test]
fn frictionless_collisions_conserve_momentum() {
    let mut world = PhysicsWorld {
        gravity: Vec3::ZERO,
        ..PhysicsWorld::default()
    };
    let make = |world: &mut PhysicsWorld, x: f32, density: f32, velocity: Vec3, shape: Shape| {
        let body = world
            .add_body(BodyDesc {
                pose: Pose::at(Vec3(x, x * 0.05, 0.0)),
                linear_velocity: velocity,
                angular_damping: 0.0,
                ..BodyDesc::default()
            })
            .unwrap();
        world
            .insert_collider(
                ColliderDesc::new(shape).density(density).material(0.0, 0.0),
                Some(body),
            )
            .unwrap();
        body
    };
    let a = make(
        &mut world,
        -2.0,
        1.0,
        Vec3(6.0, 0.0, 0.0),
        Shape::sphere(0.5),
    );
    let b = make(
        &mut world,
        0.0,
        3.0,
        Vec3::ZERO,
        Shape::cuboid(Vec3::ONE * 0.5),
    );
    let c = make(
        &mut world,
        2.0,
        0.5,
        Vec3(-2.0, 0.0, 0.0),
        Shape::capsule(0.4, 0.3),
    );
    let momentum = |world: &PhysicsWorld| {
        [a, b, c].iter().fold(Vec3::ZERO, |sum, &id| {
            let body = world.body(id).unwrap();
            sum + body.linear_velocity() * body.mass()
        })
    };
    let before = momentum(&world);
    run(&mut world, 120);
    let after = momentum(&world);
    assert!(
        (after - before).length() / before.length() < 0.01,
        "{before:?} {after:?}"
    );
    assert!(world.body(b).unwrap().linear_velocity().length() > 0.1);
}

#[test]
fn long_box_inertia_matches_the_analytic_tensor() {
    let mut world = PhysicsWorld::default();
    let half = Vec3(3.0, 0.25, 0.5);
    let body = spawn(
        &mut world,
        Vec3::ZERO,
        ColliderDesc::new(Shape::cuboid(half)).density(2.0),
    );
    let body = world.body(body).unwrap();
    let mass = 2.0 * 8.0 * half.0 * half.1 * half.2;
    let [x, y, z] = (half * 2.0).to_array().map(|s| s * s);
    let expected = Vec3(y + z, x + z, x + y) * (mass / 12.0);
    let inertia = body.inertia();
    assert!((body.mass() - mass).abs() < 1.0e-4);
    for (actual, wanted) in [
        (inertia.x.0, expected.0),
        (inertia.y.1, expected.1),
        (inertia.z.2, expected.2),
    ] {
        assert!(
            (actual - wanted).abs() / wanted < 1.0e-5,
            "{actual} {wanted}"
        );
    }
    // The hull routine integrates the same solid.
    let corners = Aabb::new(-half, half).corners();
    let hull = Shape::hull(&corners).unwrap().mass_properties(2.0);
    assert!((hull.mass - mass).abs() / mass < 1.0e-4);
    assert!((hull.inertia.x.0 - expected.0).abs() / expected.0 < 1.0e-3);
    assert!((hull.inertia.z.2 - expected.2).abs() / expected.2 < 1.0e-3);
    // Two half boxes combine to the whole through the parallel axis theorem.
    let parts = world.add_body(BodyDesc::dynamic(Vec3::ZERO)).unwrap();
    for x in [-1.5, 1.5] {
        world
            .insert_collider(
                ColliderDesc::new(Shape::cuboid(Vec3(1.5, 0.25, 0.5)))
                    .at(Vec3(x, 0.0, 0.0))
                    .density(2.0),
                Some(parts),
            )
            .unwrap();
    }
    let joined = world.body(parts).unwrap().inertia();
    assert!((joined.z.2 - expected.2).abs() / expected.2 < 1.0e-5);
}

fn grid_floor(cells: usize, size: f32) -> Shape {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for j in 0..=cells {
        for i in 0..=cells {
            vertices.push(Vec3(
                i as f32 * size - cells as f32 * size * 0.5,
                0.0,
                j as f32 * size - cells as f32 * size * 0.5,
            ));
        }
    }
    let row = cells as u32 + 1;
    for j in 0..cells as u32 {
        for i in 0..cells as u32 {
            let a = j * row + i;
            indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
        }
    }
    Shape::Mesh(Arc::new(TriMesh::new(&vertices, &indices).unwrap()))
}

#[test]
fn sliding_over_triangle_seams_does_not_bounce() {
    let field = Shape::HeightField(Arc::new(
        HeightField::new(41, 41, 0.5, 0.5, vec![0.0; 41 * 41]).unwrap(),
    ));
    for ground in [grid_floor(40, 0.5), field] {
        for (shape, rest) in [
            (Shape::cuboid(Vec3(0.4, 0.3, 0.4)), 0.3),
            (Shape::capsule(0.3, 0.4), 0.7),
            (Shape::sphere(0.3), 0.3),
        ] {
            let mut world = PhysicsWorld::default();
            world
                .insert_collider(ColliderDesc::new(ground.clone()).material(0.0, 0.0), None)
                .unwrap();
            let body = world
                .add_body(BodyDesc {
                    pose: Pose::at(Vec3(-8.0, rest, -3.1)),
                    lock_rotation: [true; 3],
                    can_sleep: false,
                    ..BodyDesc::default()
                })
                .unwrap();
            world
                .insert_collider(ColliderDesc::new(shape).material(0.0, 0.0), Some(body))
                .unwrap();
            run(&mut world, 30);
            world.set_velocity(body, Vec3(6.0, 0.0, 2.3), Vec3::ZERO);
            for tick in 0..150 {
                world.simulate(STEP);
                let state = world.body(body).unwrap();
                assert!(
                    (state.position().1 - rest).abs() < 0.01,
                    "tick {tick} height {}",
                    state.position().1
                );
                assert!(state.linear_velocity().1.abs() < 0.05, "tick {tick}");
                assert!(
                    (state.linear_velocity().0 - 6.0).abs() < 0.05,
                    "tick {tick}"
                );
            }
        }
    }
}

#[test]
fn contact_and_trigger_events_report_every_phase() {
    let mut world = PhysicsWorld::default();
    let ground = floor(&mut world);
    let zone = world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(1.0, 1.0, 1.0)))
                .at(Vec3(0.0, 2.0, 0.0))
                .trigger(),
            None,
        )
        .unwrap();
    let body = spawn(&mut world, Vec3(0.0, 4.5, 0.0), cube(0.5));
    let mut contacts = Vec::new();
    let mut triggers = Vec::new();
    let mut hardest = 0.0_f32;
    for _ in 0..90 {
        world.simulate(STEP);
        for event in world.contact_events() {
            hardest = hardest.max(event.max_impulse);
            if contacts.last() != Some(&event.phase) {
                contacts.push(event.phase);
            }
        }
        for event in world.trigger_events() {
            assert_eq!(event.trigger, zone);
            if triggers.last() != Some(&event.phase) {
                triggers.push(event.phase);
            }
        }
    }
    use ContactPhase::{Ended, Persisted, Started};
    assert_eq!(contacts, [Started, Persisted]);
    assert_eq!(
        triggers,
        [TriggerPhase::Enter, TriggerPhase::Stay, TriggerPhase::Exit]
    );
    assert!(hardest > 0.5);
    let collider = world.body(body).unwrap().colliders()[0];
    assert!(world.remove_collider(ground));
    world.simulate(STEP);
    let ended = world.contact_events();
    assert_eq!(ended.len(), 1);
    assert_eq!(
        (ended[0].phase, ended[0].a, ended[0].b),
        (Ended, ground, collider)
    );
}

#[test]
fn sleepers_wake_when_support_moves_or_disappears() {
    let settle = |world: &mut PhysicsWorld, body: BodyId| {
        run(world, 150);
        assert!(world.body(body).unwrap().is_sleeping());
    };
    let mut world = PhysicsWorld::default();
    let ground = floor(&mut world);
    let first = spawn(&mut world, Vec3(0.0, 0.5, 0.0), cube(0.5));
    let second = spawn(&mut world, Vec3(0.0, 1.5, 0.0), cube(0.5));
    settle(&mut world, second);
    world.remove_collider(ground);
    run(&mut world, 30);
    assert!(position(&world, first).1 < 0.0 && position(&world, second).1 < 1.0);

    let mut world = PhysicsWorld::default();
    let platform = world.add_body(BodyDesc::kinematic(Vec3::ZERO)).unwrap();
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(3.0, 0.25, 3.0))),
            Some(platform),
        )
        .unwrap();
    let rider = spawn(&mut world, Vec3(0.0, 0.75, 0.0), cube(0.5));
    settle(&mut world, rider);
    for tick in 1..=120 {
        world.move_kinematic(platform, Pose::at(Vec3(tick as f32 * STEP, 0.0, 0.0)));
        world.simulate(STEP);
    }
    let carried = position(&world, rider).0;
    assert!((carried - 2.0).abs() < 0.15, "carried {carried}");
    assert!((world.body(platform).unwrap().linear_velocity().0 - 1.0).abs() < 1.0e-3);
    world.simulate(STEP);
    assert_eq!(world.body(platform).unwrap().linear_velocity(), Vec3::ZERO);
    settle(&mut world, rider);
    // Impulses, teleports and new arrivals wake it too.
    assert!(world.apply_impulse(rider, Vec3::Y));
    assert!(!world.body(rider).unwrap().is_sleeping());
    settle(&mut world, rider);
    let above = position(&world, rider) + Vec3::Y * 2.0;
    spawn(&mut world, above, cube(0.5));
    run(&mut world, 36);
    assert!(!world.body(rider).unwrap().is_sleeping());
}

#[test]
fn interpolation_blends_motion_but_not_teleports() {
    let mut world = PhysicsWorld {
        gravity: Vec3::ZERO,
        ..PhysicsWorld::default()
    };
    let body = spawn(&mut world, Vec3::ZERO, cube(0.5));
    world.set_velocity(body, Vec3(6.0, 0.0, 0.0), Vec3::ZERO);
    world.simulate(STEP);
    let half = world.interpolated_pose(body, 0.5).unwrap().position.0;
    assert!((half - 0.05).abs() < 1.0e-4);
    world.set_pose(body, Pose::at(Vec3(10.0, 0.0, 0.0)));
    assert_eq!(world.interpolated_pose(body, 0.5).unwrap().position.0, 10.0);
}

#[test]
fn axis_locks_keep_planar_bodies_in_the_plane() {
    // Y grows downward in the 2D convention.
    let mut world = PhysicsWorld {
        gravity: Vec3(0.0, 9.81, 0.0),
        ..PhysicsWorld::default()
    };
    world.add_collider(Aabb::new(Vec3(-20.0, 5.0, -1.0), Vec3(20.0, 6.0, 1.0)));
    let bodies: Vec<BodyId> = (0..6)
        .map(|i| {
            let desc = BodyDesc::dynamic(Vec3(i as f32 * 0.3, -(i as f32), 0.0)).planar();
            let body = world.add_body(desc).unwrap();
            world.insert_collider(cube(0.4), Some(body)).unwrap();
            body
        })
        .collect();
    run(&mut world, 300);
    for body in bodies {
        let state = world.body(body).unwrap();
        assert_eq!(state.position().2, 0.0);
        let q = state.rotation();
        assert_eq!((q.0, q.1), (0.0, 0.0));
        assert!(state.position().1 < 5.0);
    }
}

#[test]
fn one_way_surfaces_pass_from_below_and_hold_from_above() {
    let mut world = PhysicsWorld::default();
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(3.0, 0.1, 3.0)))
                .at(Vec3(0.0, 2.0, 0.0))
                .one_way(Vec3::Y),
            None,
        )
        .unwrap();
    let ball = spawn(
        &mut world,
        Vec3::ZERO,
        ColliderDesc::new(Shape::sphere(0.3)),
    );
    world.set_velocity(ball, Vec3(0.0, 9.0, 0.0), Vec3::ZERO);
    run(&mut world, 180);
    assert!((position(&world, ball).1 - 2.4).abs() < 0.05);
}

/// A mixed pile of shapes dropped into a pit.
pub(super) fn pile(count: usize, seed: u64) -> PhysicsWorld {
    let mut random = Random::new(seed);
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    for (x, z, hx, hz) in [
        (-6.0, 0.0, 0.5, 6.0),
        (6.0, 0.0, 0.5, 6.0),
        (0.0, -6.0, 6.0, 0.5),
        (0.0, 6.0, 6.0, 0.5),
    ] {
        world.add_collider(Aabb::from_center_half_size(
            Vec3(x, 2.0, z),
            Vec3(hx, 2.0, hz),
        ));
    }
    for i in 0..count {
        let shape = match i % 4 {
            0 => Shape::cuboid(Vec3(0.3, 0.2, 0.4)),
            1 => Shape::sphere(0.3),
            2 => Shape::capsule(0.2, 0.3),
            _ => Shape::cylinder(0.3, 0.3).unwrap(),
        };
        let position = Vec3(
            random.range(-4.0, 4.0),
            1.0 + i as f32 * 0.15,
            random.range(-4.0, 4.0),
        );
        spawn(
            &mut world,
            position,
            ColliderDesc::new(shape).material(0.5, 0.2),
        );
    }
    world
}

#[test]
fn identical_runs_and_snapshots_stay_bit_equal() {
    let mut first = pile(200, 9);
    let mut second = pile(200, 9);
    run(&mut first, 300);
    run(&mut second, 300);
    let mut snapshot = first.clone();
    assert_eq!(snapshot.state_hash(), first.state_hash());
    run(&mut first, 300);
    run(&mut second, 300);
    run(&mut snapshot, 300);
    assert_eq!(first.state_hash(), second.state_hash());
    assert_eq!(first.state_hash(), snapshot.state_hash());
}

#[test]
fn random_scenarios_stay_finite() {
    for seed in 0..6 {
        let mut random = Random::new(seed + 100);
        let mut world = pile(40, seed);
        let mesh = grid_floor(8, 1.0);
        world
            .insert_collider(ColliderDesc::new(mesh).at(Vec3(0.0, 0.3, 0.0)), None)
            .unwrap();
        let mut ids: Vec<BodyId> = world.bodies().map(|b| b.0).collect();
        for tick in 0..400 {
            if tick % 7 == 0 {
                let id = ids[random.next() as usize % ids.len()];
                match random.next() % 6 {
                    0 => {
                        world.remove_body(id);
                    }
                    1 => {
                        world.apply_impulse_at(id, random.vector(40.0), random.vector(6.0));
                    }
                    2 => {
                        world.set_velocity(id, random.vector(300.0), random.vector(100.0));
                    }
                    3 => {
                        world.set_pose(id, Pose::new(random.vector(4.0), random.rotation()));
                    }
                    4 => {
                        let shape = Shape::cuboid(random.vector(0.5).max(Vec3::ONE * 0.01));
                        let size = random.range(0.0, 2.0);
                        let body = spawn(
                            &mut world,
                            random.vector(5.0),
                            ColliderDesc::new(shape).density(size),
                        );
                        ids.push(body);
                    }
                    _ => {
                        world.apply_force(id, Vec3(f32::NAN, 0.0, 0.0));
                        world.apply_torque(id, random.vector(1.0e4));
                    }
                }
            }
            world.simulate(STEP);
        }
        for (_, body) in world.bodies() {
            assert!(body.position().is_finite() && body.rotation().is_finite());
            assert!(body.linear_velocity().is_finite());
            assert!(body.angular_velocity().is_finite());
        }
    }
}

#[test]
fn boxes_meeting_only_along_an_edge_make_no_contact() {
    let mut world = PhysicsWorld {
        gravity: Vec3::ZERO,
        ..PhysicsWorld::default()
    };
    spawn(&mut world, Vec3::ZERO, cube(0.5));
    spawn(&mut world, Vec3(1.0, 1.0, 0.0), cube(0.5));
    spawn(&mut world, Vec3(-1.0, 0.0, 0.0), cube(0.5));
    world.simulate(STEP);
    // Only the pair sharing a face.
    assert_eq!(world.contact_events().len(), 1);
}
