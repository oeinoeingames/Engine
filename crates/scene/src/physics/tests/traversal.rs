//! Segment traversal of meshes and height fields, and nearest point search,
//! against testing every triangle or collider.

use alloc::vec::Vec;

use super::Random;
use crate::physics::*;
use crate::{Quat, Vec3};

fn height(i: usize, j: usize) -> f32 {
    libm::sinf(i as f32 * 0.7) + libm::cosf(j as f32 * 0.4) * 1.5
}

fn shapes() -> (Shape, Shape, Vec<[Vec3; 3]>) {
    let (columns, rows, sx, sz) = (33, 25, 0.5, 0.75);
    let mut heights = Vec::new();
    for j in 0..rows {
        for i in 0..columns {
            heights.push(height(i, j));
        }
    }
    let field = HeightField::new(columns, rows, sx, sz, heights).unwrap();
    let triangles: Vec<[Vec3; 3]> = (0..field.triangle_count() as u32)
        .map(|t| field.triangle(t))
        .collect();
    let points: Vec<Vec3> = triangles.iter().flatten().copied().collect();
    let indices: Vec<u32> = (0..points.len() as u32).collect();
    let mesh = TriMesh::new(&points, &indices).unwrap();
    (
        Shape::Mesh(mesh.into()),
        Shape::HeightField(field.into()),
        triangles,
    )
}

#[test]
fn rays_over_meshes_match_testing_every_triangle() {
    let (mesh, field, triangles) = shapes();
    let mut r = Random::new(5);
    let pose = Pose::new(
        Vec3(1.0, -2.0, 3.0),
        Quat::from_axis_angle(Vec3(0.3, 1.0, 0.2), 0.8),
    );
    for shape in [mesh, field] {
        let mut world = PhysicsWorld::default();
        let mut desc = ColliderDesc::new(shape);
        desc.pose = pose;
        world.insert_collider(desc, None).unwrap();
        let mut hits = 0;
        for i in 0..4000 {
            // Long diagonals, short drops and rays along one axis.
            let from = r.vector(14.0);
            let to = match i % 4 {
                0 => from - Vec3(0.0, r.range(0.0, 20.0), 0.0),
                1 => from + Vec3(r.range(-30.0, 30.0), 0.0, 0.0),
                _ => r.vector(14.0),
            };
            let (from, to) = (pose.transform_point(from), pose.transform_point(to));
            let nearest = triangles
                .iter()
                .filter_map(|t| {
                    let [a, b, c] = t.map(|v| pose.transform_point(v));
                    let normal = (b - a).cross(c - a);
                    let delta = to - from;
                    let facing = -delta.dot(normal);
                    if facing <= 0.0 {
                        return None;
                    }
                    let t = (from - a).dot(normal) / facing;
                    let p = from + delta * t;
                    let inside = [(a, b), (b, c), (c, a)]
                        .iter()
                        .all(|&(u, v)| (v - u).cross(p - u).dot(normal) >= 0.0);
                    ((0.0..=1.0).contains(&t) && inside).then_some(t * delta.length())
                })
                .min_by(f32::total_cmp);
            let found = world.raycast(from, to).map(|h| h.distance);
            match (found, nearest) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 1.0e-2, "ray {i}: {a} {b}"),
                (None, None) => {}
                other => panic!("ray {i}: {other:?}"),
            }
            hits += usize::from(found.is_some());
        }
        assert!(hits > 500, "{hits}");
    }
}

#[test]
fn sphere_casts_over_meshes_match_casting_against_each_triangle() {
    let (mesh, field, triangles) = shapes();
    let singles: Vec<PhysicsWorld> = triangles
        .iter()
        .map(|t| {
            let mesh = TriMesh::new(t, &[0, 1, 2]).unwrap();
            let mut world = PhysicsWorld::default();
            world
                .insert_collider(ColliderDesc::new(Shape::Mesh(mesh.into())), None)
                .unwrap();
            world
        })
        .collect();
    let ball = Shape::sphere(0.6);
    let filter = QueryFilter::default();
    for shape in [mesh, field] {
        let mut world = PhysicsWorld::default();
        world
            .insert_collider(ColliderDesc::new(shape), None)
            .unwrap();
        let mut r = Random::new(11);
        for i in 0..150 {
            let from = r.vector(12.0) + Vec3(0.0, 8.0, 0.0);
            let delta = r.vector(12.0) - from;
            let expected = singles
                .iter()
                .filter_map(|w| w.cast_shape(&ball, Pose::at(from), delta, &filter))
                .map(|h| h.distance)
                .min_by(f32::total_cmp);
            let found = world
                .cast_shape(&ball, Pose::at(from), delta, &filter)
                .map(|h| h.distance);
            match (found, expected) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 1.0e-3, "cast {i}: {a} {b}"),
                (None, None) => {}
                other => panic!("cast {i}: {other:?}"),
            }
        }
    }
}

#[test]
fn closest_point_matches_testing_every_collider() {
    let mut world = PhysicsWorld::default();
    let mut r = Random::new(23);
    for i in 0..400 {
        let shape = if i % 2 == 0 {
            Shape::sphere(r.range(0.1, 2.0))
        } else {
            Shape::cuboid(Vec3(r.range(0.1, 3.0), 0.4, r.range(0.1, 1.0)))
        };
        let mut desc = ColliderDesc::new(shape).at(r.vector(30.0));
        desc.pose.rotation = r.rotation();
        world.insert_collider(desc, None).unwrap();
    }
    let filter = QueryFilter::default();
    for _ in 0..500 {
        let point = r.vector(40.0);
        let reach = if r.range(0.0, 1.0) < 0.5 { 4.0 } else { f32::MAX };
        let mut expected: Option<(f32, ColliderId)> = None;
        for (id, _) in world.colliders() {
            let only = |other: ColliderId, _: &Collider| other == id;
            let single = QueryFilter::default().matching(&only);
            if let Some(hit) = world.closest_point(point, reach, &single) {
                if expected.is_none_or(|e| hit.distance < e.0) {
                    expected = Some((hit.distance, id));
                }
            }
        }
        let found = world
            .closest_point(point, reach, &filter)
            .map(|h| (h.distance, h.collider));
        assert_eq!(found, expected);
    }
}
