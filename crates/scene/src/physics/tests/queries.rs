use alloc::{vec, vec::Vec};

use super::Random;
use crate::physics::{tree::Tree, RayHit};
use crate::*;

fn random_shape(random: &mut Random) -> Shape {
    match random.next() % 5 {
        0 => Shape::sphere(random.range(0.2, 1.0)),
        1 => Shape::capsule(random.range(0.2, 0.6), random.range(0.1, 1.0)),
        2 => Shape::cuboid(Vec3(
            random.range(0.1, 1.0),
            random.range(0.1, 1.0),
            random.range(0.1, 1.0),
        )),
        3 => Shape::cylinder(random.range(0.2, 0.8), random.range(0.2, 0.8)).unwrap(),
        _ => {
            let points: Vec<Vec3> = (0..12).map(|_| random.vector(0.8)).collect();
            Shape::hull(&points).unwrap()
        }
    }
}

fn scattered(seed: u64, count: usize) -> (PhysicsWorld, Vec<ColliderId>) {
    let mut random = Random::new(seed);
    let mut world = PhysicsWorld::default();
    let ids = (0..count)
        .map(|i| {
            let position = random.vector(20.0);
            if i.is_multiple_of(2) {
                let half = Vec3::ONE * random.range(0.1, 1.5);
                world.add_collider(Aabb::from_center_half_size(position, half))
            } else {
                let desc = ColliderDesc::new(random_shape(&mut random))
                    .at(position)
                    .rotated(random.rotation());
                world.insert_collider(desc, None).unwrap()
            }
        })
        .collect();
    (world, ids)
}

#[test]
fn tree_matches_exhaustive_search_through_edits() {
    let mut random = Random::new(3);
    let mut tree = Tree::default();
    let mut boxes: Vec<Option<(u32, Aabb)>> = vec![None; 600];
    let make = |random: &mut Random| {
        Aabb::from_center_half_size(random.vector(30.0), Vec3::ONE * random.range(0.1, 2.0))
    };
    for round in 0..6000 {
        let slot = (random.next() % 600) as usize;
        match boxes[slot] {
            None => {
                let bounds = make(&mut random);
                boxes[slot] = Some((tree.insert(bounds, 0.1, slot as u32), bounds));
            }
            Some((proxy, _)) if random.next().is_multiple_of(3) => {
                tree.remove(proxy);
                boxes[slot] = None;
            }
            Some((proxy, _)) => {
                let bounds = make(&mut random);
                tree.update(proxy, bounds, 0.1, Vec3::ZERO);
                boxes[slot] = Some((proxy, bounds));
            }
        }
        if round % 100 != 0 {
            continue;
        }
        let area = make(&mut random).inflated(3.0);
        let mut found = Vec::new();
        tree.query(area, |data| {
            if boxes[data as usize].unwrap().1.overlaps(area) {
                found.push(data);
            }
        });
        found.sort_unstable();
        let expected: Vec<u32> = (0..600)
            .filter(|&i| boxes[i as usize].is_some_and(|(_, b)| b.overlaps(area)))
            .collect();
        assert_eq!(found, expected);
    }
    assert!(tree.height() < 24, "height {}", tree.height());
}

#[test]
fn accelerated_rays_match_every_collider_in_turn() {
    let (world, ids) = scattered(11, 300);
    let mut random = Random::new(12);
    let filter = QueryFilter::default();
    let mut hits = 0;
    for _ in 0..500 {
        let (from, to) = (random.vector(25.0), random.vector(25.0));
        let fast = world.raycast(from, to);
        // A lone collider cannot be skipped by any tree traversal.
        let slow = ids
            .iter()
            .filter_map(|&id| {
                let only = |other: ColliderId, _: &Collider| other == id;
                world
                    .raycast_all(from, to, &filter.matching(&only))
                    .first()
                    .copied()
            })
            .min_by(|a: &RayHit, b| a.distance.total_cmp(&b.distance));
        assert_eq!(fast.map(|h| h.distance), slow.map(|h| h.distance));
        let all = world.raycast_all(from, to, &filter);
        assert_eq!(all.first().map(|h| h.collider), fast.map(|h| h.collider));
        assert!(all.windows(2).all(|w| w[0].distance <= w[1].distance));
        hits += usize::from(fast.is_some());
    }
    assert!(hits > 50);
}

#[test]
fn overlap_queries_match_exhaustive_search() {
    let (world, ids) = scattered(21, 300);
    let mut random = Random::new(22);
    let filter = QueryFilter::default();
    for _ in 0..200 {
        let shape = random_shape(&mut random);
        let pose = Pose::new(random.vector(20.0), random.rotation());
        let found = world.overlap_shape(&shape, pose, &filter);
        let expected: Vec<ColliderId> = ids
            .iter()
            .copied()
            .filter(|&id| {
                let only = |other: ColliderId, _: &Collider| other == id;
                !world
                    .overlap_shape(&shape, pose, &filter.matching(&only))
                    .is_empty()
            })
            .collect();
        assert_eq!(found, expected);
    }
}

#[test]
fn rays_report_surface_points_and_outward_normals() {
    let mut random = Random::new(5);
    let filter = QueryFilter::default();
    for _ in 0..300 {
        let mut world = PhysicsWorld::default();
        let shape = random_shape(&mut random);
        let pose = Pose::new(random.vector(5.0), random.rotation());
        // A random hull need not contain its local origin.
        let target = pose.transform_point(shape.mass_properties(1.0).center);
        let id = world
            .insert_collider(
                ColliderDesc::new(shape)
                    .at(pose.position)
                    .rotated(pose.rotation),
                None,
            )
            .unwrap();
        let from = target + random.vector(1.0).normalize_or(Vec3::X) * 6.0;
        let Some(hit) = world.raycast(from, target) else {
            panic!(
                "missed {:?} {pose:?} from {from:?}",
                world.collider(id).unwrap().shape()
            );
        };
        assert!(hit.normal.dot(target - from) < 0.0);
        // The hit point lies on the surface.
        let near = world.closest_point(hit.position, 1.0, &filter).unwrap();
        assert_eq!(near.collider, id);
        assert!(near.distance < 1.0e-3, "{}", near.distance);
        // A tiny sphere cast agrees with the ray.
        let cast = world
            .cast_shape(
                &Shape::sphere(1.0e-3),
                Pose::at(from),
                target - from,
                &filter,
            )
            .expect("cast");
        assert!(
            (cast.distance - hit.distance).abs() < 0.02,
            "{cast:?} {hit:?}"
        );
    }
}

#[test]
fn casts_stop_at_contact_and_skip_receding_surfaces() {
    let mut world = PhysicsWorld::default();
    let wall = world.add_collider(Aabb::new(Vec3(5.0, -5.0, -5.0), Vec3(5.02, 5.0, 5.0)));
    let ball = Shape::sphere(0.5);
    let filter = QueryFilter::default();
    let hit = world
        .cast_shape(&ball, Pose::at(Vec3::ZERO), Vec3(100.0, 0.0, 0.0), &filter)
        .unwrap();
    assert_eq!(hit.collider, Some(wall));
    assert!((hit.distance - 4.5).abs() < 1.0e-3);
    assert!((hit.normal - -Vec3::X).length() < 1.0e-4);
    let touching = Pose::at(Vec3(4.5, 0.0, 0.0));
    assert!(world
        .cast_shape(&ball, touching, Vec3(-1.0, 0.0, 0.0), &filter)
        .is_none());
    assert!(world
        .cast_shape(&ball, touching, Vec3(1.0, 0.0, 0.0), &filter)
        .is_some());
    assert_eq!(
        world.cast_shape_all(&ball, Pose::IDENTITY, Vec3::X * 10.0, &filter)[0].collider,
        Some(wall)
    );
    assert_eq!(world.overlap_shape(&ball, touching, &filter), [wall]);
    assert!(world.contains_point(Vec3(5.01, 0.0, 0.0), &filter) == [wall]);
}

#[test]
fn filters_choose_triggers_bodies_and_predicates() {
    let mut world = PhysicsWorld::default();
    let body = world
        .add_body(BodyDesc::fixed(Vec3(2.0, 0.0, 0.0)))
        .unwrap();
    let ball = ColliderDesc::new(Shape::sphere(0.5));
    let own = world.insert_collider(ball.clone(), Some(body)).unwrap();
    let sensor = world
        .insert_collider(ball.clone().at(Vec3(4.0, 0.0, 0.0)).trigger(), None)
        .unwrap();
    let far = world
        .insert_collider(ball.at(Vec3(6.0, 0.0, 0.0)), None)
        .unwrap();
    let ray = |filter: &QueryFilter<'_>| {
        world
            .raycast_with(Vec3::ZERO, Vec3::X * 10.0, filter)
            .and_then(|h| h.collider)
    };
    let filter = QueryFilter::default();
    assert_eq!(ray(&filter), Some(own));
    assert_eq!(ray(&filter.excluding_body(body)), Some(far));
    assert_eq!(ray(&filter.excluding(own).with_triggers()), Some(sensor));
    let only_far = |id: ColliderId, _: &Collider| id == far;
    assert_eq!(ray(&filter.matching(&only_far)), Some(far));
}

#[test]
fn removed_handles_stay_dead_and_reuse_keeps_insertion_order() {
    let mut world = PhysicsWorld::default();
    let unit = Aabb::from_center_half_size(Vec3::ZERO, Vec3::ONE);
    let a = world.add_collider(unit);
    let b = world.add_collider(unit);
    assert!(world.remove_collider(a));
    assert!(!world.remove_collider(a));
    assert!(!world.set_collider(a, unit));
    assert!(world.collider(a).is_none());
    let c = world.add_collider(unit);
    assert_eq!(c.index(), a.index());
    assert_ne!(c, a);
    let order: Vec<ColliderId> = world
        .overlaps(unit, CollisionFilter::ALL, ColliderKind::Solid)
        .collect();
    assert_eq!(order, [b, c]);
    // Ties along a ray go to the earlier insertion.
    let hit = world.raycast(Vec3(-5.0, 0.0, 0.0), Vec3::ZERO).unwrap();
    assert_eq!(hit.collider, Some(b));
}

#[test]
fn invalid_input_is_refused() {
    let mut world = PhysicsWorld::default();
    for shape in [
        Shape::sphere(f32::NAN),
        Shape::sphere(-1.0),
        Shape::capsule(0.0, 1.0),
        Shape::cuboid(Vec3(1.0, -1.0, 1.0)),
    ] {
        assert!(world
            .insert_collider(ColliderDesc::new(shape), None)
            .is_err());
    }
    let ball = || ColliderDesc::new(Shape::sphere(1.0));
    assert!(world
        .insert_collider(ball().at(Vec3(f32::INFINITY, 0.0, 0.0)), None)
        .is_err());
    assert!(world
        .insert_collider(ball().density(f32::NAN), None)
        .is_err());
    assert!(Shape::hull(&[Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE * 0.0]).is_none());
    let nan = Aabb {
        min: Vec3(f32::NAN, 0.0, 0.0),
        max: Vec3::ONE,
    };
    let inert = world.add_collider(nan);
    assert!(world.raycast(-Vec3::ONE * 5.0, Vec3::ONE * 5.0).is_none());
    assert!(!world.set_collider(inert, nan));
    assert!(TriMesh::new(&[Vec3::ZERO, Vec3::X, Vec3::Y], &[0, 1, 3]).is_none());
    let mesh = TriMesh::new(&[Vec3::ZERO, Vec3::X, Vec3::Y], &[0, 1, 2]).unwrap();
    let body = world.add_body(BodyDesc::dynamic(Vec3::ZERO)).unwrap();
    assert_eq!(
        world.insert_collider(
            ColliderDesc::new(Shape::Mesh(alloc::sync::Arc::new(mesh))),
            Some(body)
        ),
        Err(PhysicsError::ConcaveDynamic)
    );
}

#[test]
fn flat_and_enormous_boxes_still_answer_queries() {
    let mut world = PhysicsWorld::default();
    let plane = world.add_collider(Aabb::new(Vec3(2.0, -1.0e30, 0.0), Vec3(2.0, 1.0e30, 0.0)));
    for i in 0..40 {
        let x = i as f32 * 3.0 + 10.0;
        world.add_collider(Aabb::from_center_half_size(Vec3(x, 0.0, 0.0), Vec3::ONE));
    }
    let hit = world.raycast(Vec3::ZERO, Vec3::X * 4.0).unwrap();
    assert_eq!((hit.collider, hit.distance), (Some(plane), 2.0));
}

#[test]
fn meshes_and_height_fields_answer_rays_and_casts() {
    let field = HeightField::new(9, 9, 1.0, 1.0, vec![0.5; 81]).unwrap();
    let mesh = TriMesh::new(
        &[
            Vec3(-4.0, 0.5, -4.0),
            Vec3(-4.0, 0.5, 4.0),
            Vec3(4.0, 0.5, -4.0),
            Vec3(4.0, 0.5, 4.0),
        ],
        &[0, 1, 2, 2, 1, 3],
    )
    .unwrap();
    for shape in [
        Shape::HeightField(alloc::sync::Arc::new(field)),
        Shape::Mesh(alloc::sync::Arc::new(mesh)),
    ] {
        let mut world = PhysicsWorld::default();
        let id = world
            .insert_collider(ColliderDesc::new(shape), None)
            .unwrap();
        let hit = world
            .raycast(Vec3(0.3, 5.0, 0.2), Vec3(0.3, -5.0, 0.2))
            .unwrap();
        assert_eq!(hit.collider, Some(id));
        assert!((hit.position.1 - 0.5).abs() < 1.0e-5 && hit.normal.1 > 0.99);
        // Back faces do not block.
        assert!(world
            .raycast(Vec3(0.3, -5.0, 0.2), Vec3(0.3, 5.0, 0.2))
            .is_none());
        let cast = world
            .cast_shape(
                &Shape::capsule(0.3, 0.5),
                Pose::at(Vec3(1.0, 3.0, 1.0)),
                Vec3::Y * -10.0,
                &QueryFilter::default(),
            )
            .unwrap();
        assert!((cast.distance - 1.7).abs() < 2.0e-3, "{cast:?}");
        assert!(cast.normal.1 > 0.99);
    }
}

#[test]
fn box_sweeps_stop_on_rotated_and_round_shapes() {
    let mut world = PhysicsWorld::default();
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(0.5, 3.0, 3.0)))
                .at(Vec3(3.0, 0.0, 0.0))
                .rotated(Quat::from_axis_angle(Vec3::Z, core::f32::consts::PI)),
            None,
        )
        .unwrap();
    let mut body = PhysicsBody {
        center: Vec3::ZERO,
        half_size: Vec3::ONE * 0.5,
        velocity: Vec3(10.0, 0.0, 1.0),
    };
    world.move_body(&mut body, 1.0, CollisionFilter::ALL);
    assert!((body.center.0 - 2.0).abs() < 0.002, "{body:?}");
    assert!((body.center.2 - 1.0).abs() < 0.002);
}

#[test]
fn face_to_face_casts_between_boxes_find_the_far_face() {
    let mut world = PhysicsWorld::default();
    world
        .insert_collider(
            ColliderDesc::new(Shape::cuboid(Vec3(0.5, 3.0, 3.0)))
                .at(Vec3(3.0, 0.0, 0.0))
                .rotated(Quat::from_axis_angle(Vec3::Z, core::f32::consts::PI)),
            None,
        )
        .unwrap();
    let hit = world
        .cast_shape(
            &Shape::cuboid(Vec3::ONE * 0.5),
            Pose::IDENTITY,
            Vec3(10.0, 0.0, 1.0),
            &QueryFilter::default(),
        )
        .unwrap();
    assert!(
        (hit.distance / Vec3(10.0, 0.0, 1.0).length() - 0.2).abs() < 1.0e-3,
        "{hit:?}"
    );
}
