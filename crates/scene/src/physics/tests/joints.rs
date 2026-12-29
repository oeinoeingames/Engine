use alloc::{vec, vec::Vec};

use super::dynamics::{cube, floor, run, spawn, STEP};
use crate::*;

fn anchor(world: &mut PhysicsWorld, position: Vec3) -> BodyId {
    world.add_body(BodyDesc::fixed(position)).unwrap()
}

fn gap(world: &PhysicsWorld, joint: JointId) -> f32 {
    let (a, b) = world.joint_anchors(joint).unwrap();
    (a - b).length()
}

#[test]
fn a_ten_link_chain_stays_connected() {
    let mut world = PhysicsWorld::default();
    let mut previous = anchor(&mut world, Vec3(0.0, 10.0, 0.0));
    let mut joints = Vec::new();
    for i in 0..10 {
        // Start horizontal so the chain swings hard.
        let x = 0.25 + i as f32 * 0.5;
        let link = spawn(
            &mut world,
            Vec3(x, 10.0, 0.0),
            ColliderDesc::new(Shape::cuboid(Vec3(0.22, 0.06, 0.06))),
        );
        let joint = JointDesc::ball(previous, link, Vec3(x - 0.25, 10.0, 0.0), Vec3::X);
        joints.push(world.add_joint(joint).unwrap());
        previous = link;
    }
    run(&mut world, 600);
    for joint in joints {
        let error = gap(&world, joint);
        assert!(error <= 0.02, "gap {error}");
    }
}

/// Spins a door with a motor or a shove and returns its angle extremes.
fn door(motor: Option<Motor>, spin: f32) -> (f32, f32, f32) {
    let mut world = PhysicsWorld::default();
    let post = anchor(&mut world, Vec3::ZERO);
    let panel = spawn(
        &mut world,
        Vec3(1.0, 0.0, 0.0),
        ColliderDesc::new(Shape::cuboid(Vec3(1.0, 1.0, 0.05))),
    );
    let mut desc = JointDesc::hinge(post, panel, Vec3::ZERO, Vec3::Y).limit(-1.0, 1.2);
    if let Some(m) = motor {
        desc = desc.motor(m.speed, m.max_force);
    }
    let joint = world.add_joint(desc).unwrap();
    world.set_velocity(panel, Vec3(0.0, 0.0, -spin), Vec3(0.0, spin, 0.0));
    let (mut low, mut high) = (0.0_f32, 0.0_f32);
    for _ in 0..400 {
        world.simulate(STEP);
        let angle = world.joint_value(joint).unwrap();
        low = low.min(angle);
        high = high.max(angle);
        assert!(gap(&world, joint) < 0.02);
    }
    (low, high, world.joint_value(joint).unwrap())
}

#[test]
fn hinge_limits_overshoot_by_less_than_two_degrees() {
    let slack = 2.0_f32.to_radians();
    for spin in [-8.0, -3.0, 3.0, 8.0] {
        let (low, high, _) = door(None, spin);
        assert!(low >= -1.0 - slack, "spin {spin}: low {low}");
        assert!(high <= 1.2 + slack, "spin {spin}: high {high}");
    }
    let strong = Motor {
        speed: 3.0,
        max_force: 500.0,
    };
    let (_, high, rest) = door(Some(strong), 0.0);
    assert!(
        high <= 1.2 + slack && (rest - 1.2).abs() < slack,
        "{high} {rest}"
    );
}

#[test]
fn hinge_motor_reaches_speed_and_respects_its_torque() {
    let turn = |max_force: f32| {
        let mut world = PhysicsWorld::default();
        let post = anchor(&mut world, Vec3::ZERO);
        let wheel = spawn(&mut world, Vec3::ZERO, cube(0.5));
        let joint = JointDesc::hinge(post, wheel, Vec3::ZERO, Vec3::Z).motor(2.0, max_force);
        let joint = world.add_joint(joint).unwrap();
        run(&mut world, 60);
        let speed = world.body(wheel).unwrap().angular_velocity().2;
        assert!(world.set_motor(joint, None));
        speed
    };
    assert!((turn(100.0) - 2.0).abs() < 0.05);
    // Unit cube inertia is 1/6, so 0.05 units of torque gives about 0.3 rad/s.
    let weak = turn(0.05);
    assert!((0.2..0.35).contains(&weak), "{weak}");
}

#[test]
fn ball_cone_and_twist_stay_inside_their_limits() {
    let mut world = PhysicsWorld::default();
    let top = anchor(&mut world, Vec3(0.0, 4.0, 0.0));
    let bone = spawn(
        &mut world,
        Vec3(0.0, 3.0, 0.0),
        ColliderDesc::new(Shape::capsule(0.2, 0.6)),
    );
    let joint = JointDesc::ball(top, bone, Vec3(0.0, 4.0, 0.0), Vec3::Y)
        .cone(0.6)
        .limit(-0.3, 0.3);
    let joint = world.add_joint(joint).unwrap();
    world.set_velocity(bone, Vec3(6.0, 0.0, 2.0), Vec3(0.0, 8.0, 0.0));
    let slack = 3.0_f32.to_radians();
    for _ in 0..300 {
        world.simulate(STEP);
        let axis = world.body(bone).unwrap().rotation().rotate(Vec3::Y);
        let swing = libm::acosf(axis.1.clamp(-1.0, 1.0));
        assert!(swing <= 0.6 + slack, "swing {swing}");
        assert!(world.joint_value(joint).unwrap().abs() < 1.2);
        assert!(gap(&world, joint) < 0.02);
    }
}

#[test]
fn sliders_move_only_along_their_axis_within_limits() {
    let mut world = PhysicsWorld::default();
    let rail = anchor(&mut world, Vec3(0.0, 5.0, 0.0));
    let cart = spawn(&mut world, Vec3(0.0, 5.0, 0.0), cube(0.3));
    let axis = Vec3(1.0, 0.0, 0.0);
    let joint = JointDesc::slider(rail, cart, Vec3(0.0, 5.0, 0.0), axis)
        .limit(-1.0, 2.0)
        .motor(1.5, 1000.0);
    let joint = world.add_joint(joint).unwrap();
    for _ in 0..180 {
        world.simulate(STEP);
        let state = world.body(cart).unwrap();
        assert!((state.position().1 - 5.0).abs() < 0.01 && state.position().2.abs() < 0.01);
        assert!(state.rotation().3.abs() > 0.999);
    }
    let travelled = world.joint_value(joint).unwrap();
    assert!((travelled - 2.0).abs() < 0.02, "{travelled}");
}

#[test]
fn distance_joints_act_as_rods_ropes_and_springs() {
    let mut world = PhysicsWorld::default();
    let top = anchor(&mut world, Vec3(0.0, 10.0, 0.0));
    let ball = |world: &mut PhysicsWorld, x: f32| {
        spawn(
            world,
            Vec3(x, 8.0, 0.0),
            ColliderDesc::new(Shape::sphere(0.2)),
        )
    };
    let rope_ball = ball(&mut world, 0.0);
    let spring_ball = ball(&mut world, 3.0);
    let rope = JointDesc::distance(top, rope_ball, Vec3(0.0, 10.0, 0.0), Vec3(0.0, 8.0, 0.0))
        .limit(0.0, 3.0);
    let rope = world.add_joint(rope).unwrap();
    let spring = JointDesc::distance(top, spring_ball, Vec3(3.0, 10.0, 0.0), Vec3(3.0, 8.0, 0.0))
        .spring(2.0, 2.0, 0.7);
    let spring = world.add_joint(spring).unwrap();
    run(&mut world, 300);
    let rope_length = world.joint_value(rope).unwrap();
    assert!((rope_length - 3.0).abs() < 0.02, "{rope_length}");
    // Static sag of a spring is g / omega^2.
    let sag = 9.81 / libm::powf(2.0 * core::f32::consts::PI * 2.0, 2.0);
    let spring_length = world.joint_value(spring).unwrap();
    assert!((spring_length - 2.0 - sag).abs() < 0.02, "{spring_length}");
}

#[test]
fn overloaded_joints_break_and_report_it() {
    let mut world = PhysicsWorld::default();
    let top = anchor(&mut world, Vec3(0.0, 5.0, 0.0));
    let load = spawn(&mut world, Vec3(0.0, 4.0, 0.0), cube(0.5));
    // Holding one unit of mass takes about 0.16 units of impulse per tick.
    let joint = JointDesc::fixed(top, load, Vec3(0.0, 4.5, 0.0)).breaking(1.0);
    let joint = world.add_joint(joint).unwrap();
    run(&mut world, 60);
    assert!(
        world.joint(joint).is_some() && (world.body(load).unwrap().position().1 - 4.0).abs() < 0.01
    );
    world.apply_impulse(load, Vec3(0.0, -20.0, 0.0));
    let mut broke = Vec::new();
    for _ in 0..10 {
        world.simulate(STEP);
        broke.extend_from_slice(world.joint_events());
    }
    assert_eq!(broke.len(), 1);
    assert_eq!(broke[0].joint, joint);
    assert!(broke[0].impulse > 1.0 && world.joint(joint).is_none());
}

#[test]
fn connected_bodies_collide_only_when_asked() {
    let apart = |colliding: bool| {
        let mut world = PhysicsWorld {
            gravity: Vec3::ZERO,
            ..PhysicsWorld::default()
        };
        let a = spawn(&mut world, Vec3::ZERO, cube(0.5));
        let b = spawn(&mut world, Vec3(0.4, 0.0, 0.0), cube(0.5));
        let mut joint = JointDesc::distance(a, b, Vec3::ZERO, Vec3(0.4, 0.0, 0.0)).limit(0.0, 5.0);
        if colliding {
            joint = joint.colliding();
        }
        world.add_joint(joint).unwrap();
        run(&mut world, 120);
        (world.body(b).unwrap().position() - world.body(a).unwrap().position()).length()
    };
    assert!((apart(false) - 0.4).abs() < 1.0e-3);
    assert!(apart(true) > 0.95);
}

fn skeleton() -> Vec<BoneDesc> {
    let bone = |parent, position: Vec3, anchor: Vec3, half_height, radius| BoneDesc {
        parent,
        pose: Pose::at(position),
        radius,
        half_height,
        anchor,
        cone: 0.7,
        twist: (-0.4, 0.4),
        density: 1.0,
    };
    vec![
        bone(None, Vec3(0.0, 3.0, 0.0), Vec3::ZERO, 0.25, 0.18),
        bone(
            Some(0),
            Vec3(0.0, 3.65, 0.0),
            Vec3(0.0, 3.45, 0.0),
            0.05,
            0.16,
        ),
        bone(
            Some(0),
            Vec3(-0.35, 2.95, 0.0),
            Vec3(-0.3, 3.25, 0.0),
            0.3,
            0.08,
        ),
        bone(
            Some(0),
            Vec3(0.35, 2.95, 0.0),
            Vec3(0.3, 3.25, 0.0),
            0.3,
            0.08,
        ),
        bone(
            Some(0),
            Vec3(-0.12, 2.1, 0.0),
            Vec3(-0.12, 2.6, 0.0),
            0.35,
            0.1,
        ),
        bone(
            Some(0),
            Vec3(0.12, 2.1, 0.0),
            Vec3(0.12, 2.6, 0.0),
            0.35,
            0.1,
        ),
    ]
}

#[test]
fn ragdolls_fall_together_and_come_to_rest() {
    let mut world = PhysicsWorld::default();
    floor(&mut world);
    let ragdoll = Ragdoll::build(&mut world, &skeleton(), CollisionFilter::ALL).unwrap();
    assert_eq!((ragdoll.bodies.len(), ragdoll.joints.len()), (6, 5));
    world.apply_impulse(ragdoll.bodies[1], Vec3(1.0, 0.0, 0.4));
    run(&mut world, 600);
    for &joint in &ragdoll.joints {
        assert!(gap(&world, joint) < 0.03, "gap {}", gap(&world, joint));
    }
    for pose in ragdoll.poses(&world) {
        assert!((-0.05..1.0).contains(&pose.position.1), "{pose:?}");
    }
    ragdoll.remove(&mut world);
    assert_eq!(world.bodies().count(), 0);
    assert_eq!(world.joints().count(), 0);
    let mut broken = skeleton();
    broken[3].radius = f32::NAN;
    assert!(Ragdoll::build(&mut world, &broken, CollisionFilter::ALL).is_err());
    assert_eq!(world.bodies().count(), 0);
}
