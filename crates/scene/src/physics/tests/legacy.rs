//! Behaviour that predates rigid bodies. Expected values must not change.

use crate::*;

#[test]
fn segment_is_bounded_and_reports_nearest_wall() {
    let mut world = PhysicsWorld::default();
    world.add_collider(Aabb::new(Vec3(4.0, -1.0, -1.0), Vec3(5.0, 1.0, 1.0)));
    let near = world.add_collider(Aabb::new(Vec3(2.0, -1.0, -1.0), Vec3(3.0, 1.0, 1.0)));
    assert!(world.raycast(Vec3::ZERO, Vec3(1.0, 0.0, 0.0)).is_none());
    assert!(world.raycast(Vec3::ZERO, Vec3(0.0, 2.0, 0.0)).is_none());
    let hit = world.raycast(Vec3::ZERO, Vec3(6.0, 0.0, 0.0)).unwrap();
    assert_eq!(hit.distance, 2.0);
    assert_eq!(hit.normal, -Vec3::X);
    assert_eq!(hit.collider, Some(near));
}

#[test]
fn fast_body_stops_at_wall_and_slides() {
    let mut world = PhysicsWorld {
        gravity: Vec3::ZERO,
        ..PhysicsWorld::default()
    };
    world.add_collider(Aabb::new(Vec3(2.0, -10.0, -10.0), Vec3(2.02, 10.0, 10.0)));
    let mut body = PhysicsBody {
        center: Vec3::ZERO,
        half_size: Vec3(0.5, 0.5, 0.5),
        velocity: Vec3(100.0, 0.0, 3.0),
    };
    world.step(&mut body, 0.1);
    assert!((body.center.0 - 1.5).abs() < 0.001);
    assert!((body.center.2 - 0.3).abs() < 0.001);
    assert_eq!(body.velocity, Vec3(0.0, 0.0, 3.0));
    body.velocity = -Vec3::X;
    world.step(&mut body, 0.1);
    assert!(body.center.0 < 1.45);
}

#[test]
fn character_sweeps_only_mutually_matching_solids() {
    let mut world = PhysicsWorld::default();
    let player = CollisionFilter::new(1, 2 | 4);
    let slab = |x| Aabb::from_center_half_size(Vec3(x, 0.0, 0.0), Vec3(0.1, 2.0, 2.0));
    world.add_filtered_collider(slab(1.0), CollisionFilter::new(2, 8), ColliderKind::Solid);
    world.add_filtered_collider(slab(2.0), CollisionFilter::new(8, 1), ColliderKind::Solid);
    let trigger =
        world.add_filtered_collider(slab(3.0), CollisionFilter::new(4, 1), ColliderKind::Trigger);
    let wall =
        world.add_filtered_collider(slab(4.0), CollisionFilter::new(2, 1), ColliderKind::Solid);
    let mut body = PhysicsBody {
        center: Vec3::ZERO,
        half_size: Vec3(0.25, 0.25, 0.25),
        velocity: Vec3::ZERO,
    };
    let controller = CharacterController {
        filter: player,
        speed: 10.0,
    };
    controller.step(&world, &mut body, Vec3::X * 0.5, 0.2);
    assert_eq!(body.center, Vec3::X);
    controller.step(&world, &mut body, Vec3::X, 1.0);
    assert!((body.center.0 - 3.65).abs() < 0.001);
    assert_eq!(body.velocity, Vec3::ZERO);
    let hit = world.raycast_filtered(Vec3::ZERO, Vec3::X * 6.0, player);
    assert_eq!(hit.unwrap().collider, Some(wall));
    assert_eq!(
        world
            .overlaps(slab(3.0), player, ColliderKind::Trigger)
            .next(),
        Some(trigger)
    );
}

#[test]
fn trigger_events_include_exit_and_preserve_collider_order() {
    let mut world = PhysicsWorld::default();
    let player = CollisionFilter::new(1, 2);
    let sensor = CollisionFilter::new(2, 1);
    let bounds = |x| Aabb::from_center_half_size(Vec3(x, 0.0, 0.0), Vec3::ONE);
    let a = world.add_filtered_collider(bounds(0.0), sensor, ColliderKind::Trigger);
    let b = world.add_filtered_collider(bounds(6.0), sensor, ColliderKind::Trigger);
    let mut tracker = TriggerTracker::default();
    assert_eq!(
        tracker.update(&world, bounds(0.0), player),
        &[TriggerEvent {
            collider: a,
            phase: TriggerPhase::Enter,
        }]
    );
    assert_eq!(
        tracker.update(&world, bounds(0.0), player)[0].phase,
        TriggerPhase::Stay
    );
    assert_eq!(
        tracker.update(&world, bounds(6.0), player),
        &[
            TriggerEvent {
                collider: a,
                phase: TriggerPhase::Exit
            },
            TriggerEvent {
                collider: b,
                phase: TriggerPhase::Enter
            },
        ]
    );
    assert!(world.set_collider(b, bounds(10.0)));
    assert_eq!(
        tracker.update(&world, bounds(6.0), player)[0].phase,
        TriggerPhase::Exit
    );
    assert!(tracker.update(&world, bounds(6.0), player).is_empty());
}

#[test]
fn swept_triggers_report_thin_crossings_but_skip_grazing_and_stationary_paths() {
    let mut world = PhysicsWorld::default();
    let player = CollisionFilter::new(1, 2);
    let sensor = CollisionFilter::new(2, 1);
    let thin = Aabb::new(Vec3(1.0, -1.0, 0.0), Vec3(1.01, 1.0, 0.0));
    world.add_filtered_collider(thin, CollisionFilter::new(2, 4), ColliderKind::Trigger);
    let trigger = world.add_filtered_collider(thin, sensor, ColliderKind::Trigger);
    let bounds = |y| Aabb::from_center_half_size(Vec3(0.0, y, 0.0), Vec3(0.25, 0.25, 0.0));
    let mut tracker = TriggerTracker::default();
    assert!(tracker
        .update_swept(&world, bounds(0.0), Vec3::ZERO, player)
        .is_empty());
    assert!(tracker
        .update_swept(&world, bounds(1.25), Vec3(2.0, 1.25, 0.0), player)
        .is_empty());
    assert_eq!(
        tracker.update_swept(&world, bounds(0.0), Vec3(2.0, 0.0, 0.0), player),
        &[
            TriggerEvent {
                collider: trigger,
                phase: TriggerPhase::Enter
            },
            TriggerEvent {
                collider: trigger,
                phase: TriggerPhase::Exit
            },
        ]
    );
    assert!(tracker
        .update_swept(&world, bounds(0.0), Vec3::ZERO, player)
        .is_empty());
}
