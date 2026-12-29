use alloc::{sync::Arc, vec, vec::Vec};

use super::dynamics::{cube, floor, run, spawn, STEP};
use super::Random;
use crate::*;

fn walk(direction: Vec3) -> CharacterInput {
    CharacterInput {
        direction,
        ..CharacterInput::default()
    }
}

fn standing(world: &mut PhysicsWorld, x: f32) -> CapsuleController {
    let mut hero = CapsuleController::new(CharacterConfig::default(), Vec3(x, 0.92, 0.0));
    for _ in 0..10 {
        hero.step(world, CharacterInput::default(), STEP);
    }
    assert!(hero.state().grounded);
    hero
}

fn drive(world: &mut PhysicsWorld, hero: &mut CapsuleController, direction: Vec3, ticks: usize) {
    for _ in 0..ticks {
        world.simulate(STEP);
        hero.step(world, walk(direction), STEP);
    }
}

fn ledge(height: f32) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    world.add_collider(Aabb::new(Vec3(2.0, 0.0, -3.0), Vec3(8.0, height, 3.0)));
    world
}

#[test]
fn steps_of_thirty_centimeters_are_climbed_and_sixty_block() {
    for height in [0.05, 0.15, 0.3] {
        let mut world = ledge(height);
        let mut hero = standing(&mut world, 0.0);
        drive(&mut world, &mut hero, Vec3::X, 90);
        assert!(hero.position().0 > 4.0, "{height}: {:?}", hero.position());
        assert!((hero.feet().1 - height).abs() < 0.05, "{:?}", hero.feet());
        assert!(hero.state().grounded);
        drive(&mut world, &mut hero, -Vec3::X, 90);
        assert!(hero.feet().1 < 0.05, "did not come down {:?}", hero.feet());
    }
    for height in [0.45, 0.6] {
        let mut world = ledge(height);
        let mut hero = standing(&mut world, 0.0);
        drive(&mut world, &mut hero, Vec3::X, 240);
        assert!(hero.position().0 < 1.65, "{height}: {:?}", hero.position());
        assert!(hero.feet().1 < 0.05, "{height}: {:?}", hero.feet());
        assert!(hero.state().wall);
    }
}

#[test]
fn stairs_are_walked_up_and_down_without_leaving_the_ground() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    for i in 0..8 {
        let x = 2.0 + i as f32 * 0.5;
        world.add_collider(Aabb::new(
            Vec3(x, 0.0, -2.0),
            Vec3(x + 0.5, 0.25 * (i + 1) as f32, 2.0),
        ));
    }
    world.add_collider(Aabb::new(Vec3(6.0, 0.0, -2.0), Vec3(12.0, 2.0, 2.0)));
    let mut hero = standing(&mut world, 0.0);
    drive(&mut world, &mut hero, Vec3::X, 120);
    assert!((hero.feet().1 - 2.0).abs() < 0.05, "{:?}", hero.feet());
    let mut airborne = 0;
    for _ in 0..170 {
        hero.step(&mut world, walk(-Vec3::X), STEP);
        airborne += usize::from(!hero.state().grounded);
    }
    assert!(
        hero.feet().1 < 0.05 && airborne <= 2,
        "{airborne} {:?}",
        hero.feet()
    );
}

fn ramp(degrees: f32) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let angle = degrees.to_radians();
    let tilt = Quat::from_axis_angle(Vec3::Z, angle);
    // The top face starts at x = 2 on the floor.
    let center = Vec3(2.0, 0.0, 0.0) + tilt.rotate(Vec3(4.0, -0.5, 0.0));
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(4.0, 0.5, 3.0)))
                .at(center)
                .rotated(tilt),
            None,
        )
        .unwrap();
    world
}

#[test]
fn forty_degrees_is_walkable_and_fifty_is_not() {
    let mut world = ramp(40.0);
    let mut hero = standing(&mut world, 0.0);
    drive(&mut world, &mut hero, Vec3::X, 60);
    assert!(hero.feet().1 > 1.0, "{:?}", hero.feet());
    // Let the walking speed die out before measuring.
    drive(&mut world, &mut hero, Vec3::ZERO, 5);
    assert!(hero.state().grounded);
    assert!(hero.state().ground_normal.1 < 0.8);
    // Standing still on the slope does not creep.
    let held = hero.position();
    drive(&mut world, &mut hero, Vec3::ZERO, 60);
    assert!((hero.position() - held).length() < 0.01);
    drive(&mut world, &mut hero, -Vec3::X, 40);
    assert!(hero.feet().1 < held.1 - 0.9 - 0.5 && hero.state().grounded);

    let mut world = ramp(50.0);
    let mut hero = standing(&mut world, 0.0);
    drive(&mut world, &mut hero, Vec3::X, 180);
    assert!(hero.feet().1 < 0.3, "{:?}", hero.feet());
    // Jumping at it repeatedly gains nothing lasting either.
    for tick in 0..240 {
        let input = CharacterInput {
            direction: Vec3::X,
            jump_pressed: tick % 40 == 0,
            jump_held: true,
            ..CharacterInput::default()
        };
        hero.step(&mut world, input, STEP);
        assert!(hero.feet().1 < 2.0, "{tick} {:?}", hero.feet());
    }
}

#[test]
fn walking_into_corners_does_not_jitter() {
    for angle in [90.0_f32, 45.0] {
        let mut world = PhysicsWorld::default();
        floor(&mut world);
        for side in [-1.0, 1.0] {
            let turn = Quat::from_axis_angle(Vec3::Y, side * angle.to_radians() * 0.5);
            let normal = turn.rotate(Vec3(0.0, 0.0, side));
            world
                .insert_collider(
                    ColliderDesc::new(Shape::cuboid(Vec3(5.0, 3.0, 0.5)))
                        .at(Vec3(3.0, 1.0, 0.0) + normal * 1.5)
                        .rotated(turn),
                    None,
                )
                .unwrap();
        }
        let mut hero = standing(&mut world, 0.0);
        drive(&mut world, &mut hero, Vec3(1.0, 0.0, 0.0), 200);
        let held = hero.position();
        for _ in 0..120 {
            hero.step(&mut world, walk(Vec3::X), STEP);
            let moved = (hero.position() - held).length();
            assert!(moved < 0.003, "{angle}: moved {moved}");
            assert!(hero.state().grounded);
        }
    }
}

#[test]
fn riders_keep_their_place_on_moving_and_turning_platforms() {
    let mut world = PhysicsWorld::default();
    let platform = world.add_body(BodyDesc::kinematic(Vec3::ZERO)).unwrap();
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(4.0, 0.25, 4.0))),
            Some(platform),
        )
        .unwrap();
    let mut hero = CapsuleController::new(CharacterConfig::default(), Vec3(2.0, 1.17, 1.0));
    for _ in 0..10 {
        hero.step(&mut world, CharacterInput::default(), STEP);
    }
    let local = world
        .body(platform)
        .unwrap()
        .pose()
        .inverse_transform_point(hero.feet());
    for tick in 1..=240 {
        let t = tick as f32 * STEP;
        let pose = Pose::new(
            Vec3(t * 1.5, libm::sinf(t * 2.0) * 0.8, -t),
            Quat::from_axis_angle(Vec3::Y, t * 0.9),
        );
        world.move_kinematic(platform, pose);
        world.simulate(STEP);
        hero.step(&mut world, CharacterInput::default(), STEP);
        let now = pose.inverse_transform_point(hero.feet());
        assert!(
            (now - local).length() < 0.06,
            "tick {tick}: {now:?} {local:?}"
        );
        assert!(hero.state().grounded, "tick {tick}");
    }
}

#[test]
fn jumps_are_variable_buffered_and_forgiving() {
    let apex = |held: usize| {
        let mut world = PhysicsWorld::default();
        floor(&mut world);
        let mut hero = standing(&mut world, 0.0);
        let mut top = 0.0_f32;
        let mut landed = 0.0;
        for tick in 0..90 {
            let input = CharacterInput {
                jump_pressed: tick == 0,
                jump_held: tick < held,
                ..CharacterInput::default()
            };
            let state = hero.step(&mut world, input, STEP);
            top = top.max(hero.feet().1);
            landed += state.landing_speed;
        }
        assert!(landed > 3.0 && hero.state().grounded);
        top
    };
    assert!(apex(90) > 1.0 && apex(3) < apex(90) * 0.65);

    // Coyote time after a ledge, and a press shortly before landing.
    let mut world = PhysicsWorld::default();
    world.add_collider(Aabb::new(Vec3(-5.0, -1.0, -3.0), Vec3(1.0, 0.0, 3.0)));
    let mut hero = standing(&mut world, 0.0);
    while hero.state().grounded {
        hero.step(&mut world, walk(Vec3::X), STEP);
    }
    let press = CharacterInput {
        direction: Vec3::X,
        jump_pressed: true,
        jump_held: true,
        ..CharacterInput::default()
    };
    assert!(hero.step(&mut world, press, STEP).jumped);

    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let mut hero = CapsuleController::new(CharacterConfig::default(), Vec3(0.0, 2.0, 0.0));
    let mut jumped = false;
    let mut pressed = false;
    for _ in 0..60 {
        let near = !pressed && hero.feet().1 < 0.3;
        pressed |= near;
        let input = CharacterInput {
            jump_pressed: near,
            jump_held: true,
            ..CharacterInput::default()
        };
        jumped |= hero.step(&mut world, input, STEP).jumped;
    }
    assert!(jumped);
}

#[test]
fn crouching_fits_under_and_standing_waits_for_headroom() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    world.add_collider(Aabb::new(Vec3(2.0, 1.2, -3.0), Vec3(5.0, 3.0, 3.0)));
    let mut hero = standing(&mut world, 0.0);
    drive(&mut world, &mut hero, Vec3::X, 60);
    assert!(hero.position().0 < 1.7);
    let crouched = CharacterInput {
        direction: Vec3::X,
        crouch: true,
        ..CharacterInput::default()
    };
    for _ in 0..50 {
        hero.step(&mut world, crouched, STEP);
    }
    assert!(hero.position().0 > 2.5 && hero.state().crouching);
    hero.step(&mut world, CharacterInput::default(), STEP);
    assert!(hero.state().crouching, "stood into the ceiling");
    drive(&mut world, &mut hero, Vec3::X, 80);
    assert!(hero.position().0 < 5.0 || !hero.state().crouching);
    drive(&mut world, &mut hero, Vec3::X, 80);
    assert!(!hero.state().crouching);
}

#[test]
fn one_way_platforms_and_drop_down_work_for_capsules() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(3.0, 0.1, 3.0)))
                .at(Vec3(0.0, 1.0, 0.0))
                .one_way(Vec3::Y),
            None,
        )
        .unwrap();
    let mut hero = standing(&mut world, 0.0);
    for tick in 0..90 {
        let input = CharacterInput {
            jump_pressed: tick == 0,
            jump_held: true,
            ..CharacterInput::default()
        };
        hero.step(&mut world, input, STEP);
    }
    assert!((hero.feet().1 - 1.1).abs() < 0.05, "{:?}", hero.feet());
    let drop = CharacterInput {
        drop_down: true,
        ..CharacterInput::default()
    };
    hero.step(&mut world, drop, STEP);
    drive(&mut world, &mut hero, Vec3::ZERO, 60);
    assert!(hero.feet().1 < 0.05, "{:?}", hero.feet());
}

#[test]
fn characters_push_bodies_get_knocked_back_and_work_in_flat_worlds() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let crate_body = spawn(&mut world, Vec3(1.5, 0.3, 0.0), cube(0.3));
    let mut hero = standing(&mut world, 0.0);
    drive(&mut world, &mut hero, Vec3::X, 90);
    assert!(world.body(crate_body).unwrap().position().0 > 2.5);

    let x = hero.position().0;
    hero.knockback(Vec3(-6.0, 4.0, 0.0));
    drive(&mut world, &mut hero, Vec3::ZERO, 60);
    assert!(hero.position().0 < x - 0.5 && hero.state().grounded);
    run(&mut world, 10);

    // Y grows downward and Z is unused.
    let mut world = PhysicsWorld::default();
    world.add_collider(Aabb::new(Vec3(-10.0, 2.0, 0.0), Vec3(10.0, 3.0, 0.0)));
    let config = CharacterConfig {
        up: -Vec3::Y,
        locked_axis: Some(2),
        ..CharacterConfig::default()
    };
    let mut hero = CapsuleController::new(config, Vec3::ZERO);
    for _ in 0..90 {
        hero.step(&mut world, walk(Vec3(1.0, 0.0, 1.0)), STEP);
    }
    assert!(hero.state().grounded && hero.position().2 == 0.0);
    assert!(
        (hero.position().1 - 1.09).abs() < 0.03,
        "{:?}",
        hero.position()
    );
    assert!(hero.position().0 > 3.0);
}

#[test]
fn capsules_walk_mesh_floors_without_snagging() {
    let field = HeightField::new(21, 21, 0.5, 0.5, vec![0.0; 441]).unwrap();
    let mut world = PhysicsWorld::default();
    world
        .insert_collider(ColliderDesc::new(Shape::HeightField(Arc::new(field))), None)
        .unwrap();
    let mut hero = standing(&mut world, -4.0);
    let height = hero.position().1;
    for tick in 0..90 {
        let before = hero.position().0;
        hero.step(&mut world, walk(Vec3::X), STEP);
        assert!(
            (hero.position().1 - height).abs() < 0.005,
            "tick {tick} {height} {:?}",
            hero.position()
        );
        assert!(
            tick == 0 || hero.position().0 - before > 0.08,
            "tick {tick} {:?}",
            hero.state()
        );
    }
}

#[test]
fn agents_separate_regardless_of_order() {
    let mut random = Random::new(4);
    let mut agents: Vec<Agent> = (0..60)
        .map(|id| Agent {
            position: Vec3(random.range(-3.0, 3.0), 0.0, random.range(-3.0, 3.0)),
            radius: 0.3,
            weight: random.range(0.5, 2.0),
            fixed: id == 7,
            id,
        })
        .collect();
    agents[1].position = agents[0].position;
    agents[2].position = agents[0].position;
    let anchor = agents[7].position;
    let mut reversed: Vec<Agent> = agents.iter().rev().copied().collect();
    separate_agents(&mut agents, Vec3::Y, 60);
    separate_agents(&mut reversed, Vec3::Y, 60);
    reversed.reverse();
    assert_eq!(agents, reversed);
    assert_eq!(agents[7].position, anchor);
    let mut worst = 0.0_f32;
    for (i, a) in agents.iter().enumerate() {
        for b in &agents[i + 1..] {
            worst = worst.max(a.radius + b.radius - (a.position - b.position).length());
        }
    }
    assert!(worst < 0.05, "overlap {worst}");
    let mut pair = vec![agents[0], agents[0]];
    pair[1].id = 99;
    separate_agents(&mut pair, Vec3::Y, 4);
    assert!((pair[0].position - pair[1].position).length() > 0.59);
}
