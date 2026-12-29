use alloc::{vec, vec::Vec};

use super::dynamics::{cube, floor, run, spawn, STEP};
use crate::*;

fn wall(world: &mut PhysicsWorld, x: f32) -> ColliderId {
    world.add_collider(Aabb::new(Vec3(x, -5.0, -5.0), Vec3(x + 0.05, 5.0, 5.0)))
}

#[test]
fn blade_sweeps_catch_what_lies_between_ticks() {
    let mut world = PhysicsWorld::default();
    let thin = world
        .insert_collider(
            ColliderDesc::new(Shape::sphere(0.1)).at(Vec3(0.7, 0.0, -0.7)),
            None,
        )
        .unwrap();
    world
        .insert_collider(ColliderDesc::new(Shape::sphere(0.1)).at(-Vec3::X), None)
        .unwrap();
    let filter = QueryFilter::default();
    // A quarter turn in one tick.
    let previous = (Vec3::ZERO, Vec3::X * 1.2);
    let current = (Vec3::ZERO, -Vec3::Z * 1.2);
    let hits = world.sweep_blade(previous, current, 0.05, &filter);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].collider, Some(thin));
    // A fast thrust across a thin wall.
    let target = wall(&mut world, 3.0);
    let hits = world.sweep_blade(
        (Vec3(0.0, 2.0, 0.0), Vec3(1.0, 2.0, 0.0)),
        (Vec3(6.0, 2.0, 0.0), Vec3(7.0, 2.0, 0.0)),
        0.05,
        &filter,
    );
    assert!(hits.iter().any(|h| h.collider == Some(target)));
}

#[test]
fn cones_select_by_angle_and_range() {
    let mut world = PhysicsWorld::default();
    let ball = |world: &mut PhysicsWorld, position: Vec3| {
        world
            .insert_collider(ColliderDesc::new(Shape::sphere(0.2)).at(position), None)
            .unwrap()
    };
    let near = ball(&mut world, Vec3(1.0, 0.0, 0.0));
    let edge = ball(&mut world, Vec3(2.0, 0.0, 1.0));
    ball(&mut world, Vec3(0.0, 0.0, 2.0));
    ball(&mut world, Vec3(-1.0, 0.0, 0.0));
    ball(&mut world, Vec3(9.0, 0.0, 0.0));
    let found: Vec<ColliderId> = world
        .overlap_cone(Vec3::ZERO, Vec3::X, 3.0, 0.5, &QueryFilter::default())
        .iter()
        .map(|h| h.collider)
        .collect();
    assert_eq!(found, [near, edge]);
}

#[test]
fn hit_trackers_allow_one_hit_per_attack_or_interval() {
    let mut once = HitTracker::new();
    assert!(once.try_hit(1) && !once.try_hit(1) && once.try_hit(2));
    once.update(10.0);
    assert!(!once.try_hit(1));
    once.reset();
    assert!(once.try_hit(1));
    let mut repeating = HitTracker::with_interval(0.5);
    assert!(repeating.try_hit(1));
    repeating.update(0.4);
    assert!(!repeating.try_hit(1));
    repeating.update(0.1);
    assert!(repeating.try_hit(1));
}

#[test]
fn explosions_fall_off_and_respect_walls() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let near = spawn(&mut world, Vec3(1.5, 0.5, 0.0), cube(0.5));
    let far = spawn(&mut world, Vec3(0.0, 0.5, 3.5), cube(0.5));
    let hidden = spawn(&mut world, Vec3(-2.5, 0.5, 0.0), cube(0.5));
    wall(&mut world, -1.5);
    let hits = world.explode(Vec3(0.0, 0.5, 0.0), 5.0, 10.0, &QueryFilter::default());
    let of = |body| hits.iter().find(|h| h.body == Some(body)).unwrap();
    assert!(of(near).impulse.length() > of(far).impulse.length());
    assert!(of(near).exposure > 0.9);
    assert_eq!(of(hidden).exposure, 0.0);
    assert_eq!(of(hidden).impulse, Vec3::ZERO);
    assert!(world.body(near).unwrap().linear_velocity().0 > 1.0);
    assert_eq!(world.body(hidden).unwrap().linear_velocity(), Vec3::ZERO);
}

#[test]
fn launch_velocities_and_predicted_paths_agree() {
    let mut world = PhysicsWorld::default();
    let (from, to) = (Vec3(0.0, 1.0, 0.0), Vec3(10.0, 2.0, -4.0));
    let mut apexes = Vec::new();
    for high in [false, true] {
        let velocity = launch_velocity(from, to, 15.0, world.gravity, high).unwrap();
        assert!((velocity.length() - 15.0).abs() < 0.01);
        let (path, hit) = world.predict_path(from, velocity, STEP, 300, &QueryFilter::default());
        assert!(hit.is_none());
        let closest = path
            .iter()
            .map(|&p| (p - to).length())
            .fold(f32::MAX, f32::min);
        assert!(closest < 0.15, "{closest}");
        apexes.push(path.iter().fold(0.0_f32, |high, p| high.max(p.1)));
    }
    assert!(apexes[1] > apexes[0] + 1.0);
    assert!(launch_velocity(from, to, 2.0, world.gravity, false).is_none());
    let target = wall(&mut world, 5.0);
    let velocity = launch_velocity(from, to, 15.0, world.gravity, false).unwrap();
    let (_, hit) = world.predict_path(from, velocity, STEP, 300, &QueryFilter::default());
    assert_eq!(hit.unwrap().collider, Some(target));
}

#[test]
fn projectiles_pierce_bounce_and_home() {
    let mut world = PhysicsWorld {
        gravity: Vec3::ZERO,
        ..PhysicsWorld::default()
    };
    let first = wall(&mut world, 2.0);
    let second = wall(&mut world, 4.0);
    let mut arrow = Projectile::new(Vec3::ZERO, Vec3(600.0, 0.0, 0.0));
    arrow.pierce = 1;
    let hits = arrow.step(&world, STEP);
    let outcomes: Vec<_> = hits.iter().map(|h| (h.hit.collider, h.outcome)).collect();
    assert_eq!(
        outcomes,
        [
            (Some(first), ProjectileOutcome::Pierced),
            (Some(second), ProjectileOutcome::Stopped)
        ]
    );
    assert!(!arrow.is_alive() && (arrow.position.0 - 4.0).abs() < 1.0e-3);

    let mut ball = Projectile::new(Vec3::ZERO, Vec3(60.0, 0.0, 30.0));
    ball.bounces = 1;
    ball.radius = 0.1;
    for _ in 0..3 {
        ball.step(&world, STEP);
    }
    assert!(ball.is_alive() && ball.velocity.0 < 0.0 && ball.position.0 < 1.9);

    let mut seeker = Projectile::new(Vec3(0.0, 10.0, 0.0), Vec3(0.0, 0.0, 8.0));
    seeker.homing = Some(Homing {
        target: Vec3(0.0, 10.0, -6.0),
        turn_rate: 4.0,
    });
    let mut closest = f32::MAX;
    for _ in 0..240 {
        seeker.step(&world, STEP);
        closest = closest.min((seeker.position - Vec3(0.0, 10.0, -6.0)).length());
        assert!((seeker.velocity.length() - 8.0).abs() < 1.0e-3);
    }
    assert!(closest < 2.5, "{closest}");
}

fn zone(world: &mut PhysicsWorld, center: Vec3, half: Vec3, volume: ForceVolume) -> ColliderId {
    let id = world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(half)).at(center).trigger(),
            None,
        )
        .unwrap();
    assert!(world.set_force_volume(id, Some(volume)));
    id
}

#[test]
fn buoyancy_floats_light_bodies_and_sinks_heavy_ones() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let water = ForceVolume::Buoyancy {
        density: 1.0,
        linear_drag: 2.0,
        angular_drag: 2.0,
    };
    // The surface is at height four.
    zone(
        &mut world,
        Vec3(0.0, 2.0, 0.0),
        Vec3(10.0, 2.0, 10.0),
        water,
    );
    let cork = spawn(&mut world, Vec3(-2.0, 1.0, 0.0), cube(0.5).density(0.5));
    let log = spawn(
        &mut world,
        Vec3(0.0, 6.0, 0.0),
        ColliderDesc::new(Shape::capsule(0.3, 0.5)).density(0.5),
    );
    let stone = spawn(&mut world, Vec3(2.0, 5.0, 0.0), cube(0.5).density(3.0));
    run(&mut world, 900);
    let height = |id| world.body(id).unwrap().position().1;
    assert!((height(cork) - 4.0).abs() < 0.1, "cork {}", height(cork));
    assert!((height(log) - 4.0).abs() < 0.2, "log {}", height(log));
    assert!(height(stone) < 0.6, "stone {}", height(stone));
}

#[test]
fn gravity_and_wind_volumes_act_inside_only() {
    let mut world = PhysicsWorld::default();
    zone(
        &mut world,
        Vec3::ZERO,
        Vec3::ONE * 3.0,
        ForceVolume::Gravity(Vec3::ZERO),
    );
    zone(
        &mut world,
        Vec3(20.0, 0.0, 0.0),
        Vec3::ONE * 50.0 * 0.1,
        ForceVolume::Wind {
            velocity: Vec3(0.0, 0.0, 5.0),
            drag: 2.0,
        },
    );
    zone(
        &mut world,
        Vec3(-20.0, 0.0, 0.0),
        Vec3::ONE * 4.0,
        ForceVolume::PointGravity {
            center: Vec3(-20.0, 3.0, 0.0),
            acceleration: 4.0,
        },
    );
    let floating = spawn(&mut world, Vec3::ZERO, cube(0.2));
    let blown = spawn(&mut world, Vec3(20.0, 0.0, 0.0), cube(0.2));
    let pulled = spawn(&mut world, Vec3(-20.0, 0.0, 0.0), cube(0.2));
    let falling = spawn(&mut world, Vec3(40.0, 0.0, 0.0), cube(0.2));
    run(&mut world, 30);
    let body = |id| world.body(id).unwrap();
    assert!(body(floating).position().1.abs() < 1.0e-3);
    assert!(body(blown).linear_velocity().2 > 1.0);
    assert!(body(pulled).linear_velocity().1 > 1.0);
    assert!(body(falling).linear_velocity().1 < -4.0);
    assert!(!world.set_force_volume(world.body(floating).unwrap().colliders()[0], None));
}

#[test]
fn chains_hang_keep_their_length_and_rest_on_geometry() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let mut rope = Chain::new(Vec3(0.0, 3.0, 0.0), Vec3(4.0, 3.0, 0.0), 20).unwrap();
    let limb = ChainCapsule {
        from: Vec3(0.0, 1.5, -1.0),
        to: Vec3(0.0, 1.5, 1.0),
        radius: 0.4,
    };
    for _ in 0..600 {
        rope.step(&world, &[limb], STEP);
    }
    let points = rope.points();
    assert_eq!(points[0], Vec3(0.0, 3.0, 0.0));
    for pair in points.windows(2) {
        let length = (pair[1] - pair[0]).length();
        assert!((length - 0.2).abs() < 0.03, "{length}");
    }
    for p in &points[1..] {
        assert!(p.1 > 0.0, "below floor {p:?}");
        let across = Vec3(p.0, p.1 - 1.5, 0.0);
        assert!(across.length() > 0.38, "inside limb {p:?}");
    }
    assert!(Chain::new(Vec3::ZERO, Vec3::X, 0).is_none());
}

#[test]
fn debug_lines_cover_every_kind_of_item() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let a = spawn(&mut world, Vec3(0.0, 0.5, 0.0), cube(0.5));
    let b = spawn(
        &mut world,
        Vec3(3.0, 0.5, 0.0),
        ColliderDesc::new(Shape::capsule(0.3, 0.2)),
    );
    for shape in [Shape::sphere(0.3), Shape::cylinder(0.3, 0.3).unwrap()] {
        world
            .insert_collider(ColliderDesc::new(shape).at(Vec3(6.0, 0.0, 0.0)), None)
            .unwrap();
    }
    world
        .add_joint(JointDesc::distance(a, b, Vec3::ZERO, Vec3::X * 3.0))
        .unwrap();
    world.simulate(STEP);
    let count = |options: DebugOptions| {
        let mut lines = vec![];
        world.debug_lines(options, |from, to, color| {
            assert!(from.is_finite() && to.is_finite());
            lines.push(color);
        });
        lines.len()
    };
    let none = DebugOptions {
        shapes: false,
        contacts: false,
        joints: false,
        bounds: false,
    };
    assert_eq!(count(none), 0);
    for one in [
        DebugOptions {
            shapes: true,
            ..none
        },
        DebugOptions {
            contacts: true,
            ..none
        },
        DebugOptions {
            joints: true,
            ..none
        },
        DebugOptions {
            bounds: true,
            ..none
        },
    ] {
        assert!(count(one) > 0, "{one:?}");
    }
}
