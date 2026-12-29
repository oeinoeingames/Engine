use alloc::{format, string::String, string::ToString, vec, vec::Vec};

use scene::{
    model::{Node, Part},
    Mesh, ModelData, Shape, Vec3,
};

use super::*;
use crate::{level::LevelProject, world::World};

fn scene_of(objects: &str, prefab: &str) -> level::Scene {
    let index = r#"{"version":1,"start":{"scene":"a","spawn":"s"},
        "scenes":[{"id":"a","path":"a.json"}],"prefabs":[{"id":"p","path":"p.json"}]}"#;
    let file = format!(
        r#"{{"version":1,"spawns":[{{"id":"s","position":[0,0,0]}}],"objects":[{objects}]}}"#
    );
    let prefab = format!(r#"{{"version":1{prefab}}}"#);
    let project = LevelProject::load("index.json", |path| {
        Some(match path {
            "index.json" => index.to_string().into_bytes(),
            "a.json" => file.clone().into_bytes(),
            "p.json" => prefab.clone().into_bytes(),
            _ => return None,
        })
    })
    .unwrap();
    project.scene("a").unwrap().clone()
}

fn quad() -> Geometry {
    Geometry {
        positions: vec![
            Vec3(-1.0, 0.0, -1.0),
            Vec3(1.0, 0.0, -1.0),
            Vec3(1.0, 0.0, 1.0),
            Vec3(-1.0, 0.0, 1.0),
        ],
        indices: vec![0, 2, 1, 0, 3, 2],
    }
}

#[test]
fn entities_round_trip_through_user_data() {
    let mut world = World::default();
    let first = world.spawn();
    let second = world.spawn();
    for e in [first, second] {
        assert_eq!(entity(user_data(e)), Some(e));
        assert_ne!(user_data(e), 0);
    }
    assert_eq!(entity(0), None);
}

#[test]
fn levels_build_bodies_with_transforms_prefabs_and_links() {
    let scene = scene_of(
        r#"{"id":"floor","scale":[5,1,5],"properties":{"physics":{"shape":{"type":"mesh"}}}},
           {"id":"root","position":[1,0,0],"rotation":[0,1.5707964,0]},
           {"id":"crate","parent":"root","prefab":"p","position":[0,3,2],"scale":[2,2,2],
            "properties":{"physics":{"restitution":0.25}}},
           {"id":"zone","position":[0,1,0],"properties":{"physics":
            {"trigger":true,"layer":4,"mask":8,"rolling_resistance":0.2,"shape":{"type":"sphere","radius":1}}}},
           {"id":"hill","position":[20,0,0],"properties":{"physics":{"shape":
            {"type":"heightfield","columns":2,"rows":2,"spacing":[1,1],"heights":[0,0,1,1]}}}},
           {"id":"gem","position":[-20,0,0],"properties":{"physics":{"body":"kinematic",
            "shape":{"type":"hull","points":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]]}}}}"#,
        r#","properties":{"physics":{"body":"dynamic","bullet":true,"lock":["rx","rz"],
            "shape":{"type":"box","half":[0.25,0.5,0.25]}}}"#,
    );
    let Ok(mut built) = LevelPhysics::build(&scene, |_| Some(quad())) else {
        panic!("level did not build");
    };
    let mut world = World::default();
    let entities = scene.spawn_into(&mut world);
    built.link(&entities);
    let physics = &built.world;
    let body = physics.body(built.body("crate").unwrap()).unwrap();
    assert!((body.position() - Vec3(3.0, 3.0, 0.0)).length() < 1.0e-4);
    assert!(body.is_bullet());
    let collider = physics.collider(built.collider("crate").unwrap()).unwrap();
    assert!(matches!(collider.shape(), Shape::Box { half } if *half == Vec3(0.5, 1.0, 0.5)));
    assert_eq!(collider.restitution(), 0.25);
    assert_eq!(entity(collider.user_data()), Some(entities["crate"]));
    assert_eq!(entity(body.user_data()), Some(entities["crate"]));
    let zone = physics.collider(built.collider("zone").unwrap()).unwrap();
    assert_eq!(zone.filter().layer, 4);
    assert_eq!(zone.rolling_resistance(), 0.2);
    assert_eq!(
        built.object_of(built.collider("hill").unwrap()),
        Some("hill")
    );
    assert!(built.body("root").is_none() && built.body("gem").is_some());
    assert_eq!(built.bodies().count(), 5);
    let floor = physics.collider(built.collider("floor").unwrap()).unwrap();
    assert!((floor.bounds().max.0 - 5.0).abs() < 1.0e-4);

    // The crate lands on the mesh floor and stays there.
    for _ in 0..240 {
        built.world.simulate(1.0 / 60.0);
    }
    let body = built.world.body(built.body("crate").unwrap()).unwrap();
    assert!(
        (body.position().1 - 1.0).abs() < 0.02,
        "{:?}",
        body.position()
    );
}

#[test]
fn every_problem_is_reported_with_file_and_field() {
    let scene = scene_of(
        r#"{"id":"a","scale":[1,2,1],"properties":{"physics":{"shape":{"type":"sphere","radius":1}}}},
           {"id":"b","properties":{"physics":{"body":"dynamic","shape":{"type":"mesh"}}}},
           {"id":"c","properties":{"physics":{"colour":1,"friction":-1,"lock":["q"],
            "mask":-1,"trigger":1,"body":"ghost","shape":{"type":"box","half":[1,1]}}}},
           {"id":"d","rotation":[0,0,0.7],"scale":[3,1,1]},
           {"id":"e","parent":"d","rotation":[0,0,0.7],
            "properties":{"physics":{"shape":{"type":"box","half":[1,1,1]}}}},
           {"id":"f","properties":{"physics":{"shape":{"type":"blob"}}}},
           {"id":"g","properties":{"physics":{"shape":{"type":"capsule","radius":1,"extra":2}}}},
           {"id":"h","properties":{"physics":7}}"#,
        "",
    );
    let Err(errors) = LevelPhysics::build(&scene, |_| Some(quad())) else {
        panic!("built a broken level");
    };
    let fields: Vec<String> = errors
        .iter()
        .map(|e| e.field.replace(".properties.physics", ""))
        .collect();
    for expected in [
        "objects[0].shape",
        "objects[1].shape",
        "objects[2].colour",
        "objects[2].friction",
        "objects[2].lock[0]",
        "objects[2].mask",
        "objects[2].trigger",
        "objects[2].body",
        "objects[2].shape.half",
        "objects[4]",
        "objects[5].shape.type",
        "objects[6].shape.extra",
        "objects[6].shape.half_height",
        "objects[7]",
    ] {
        assert!(
            fields.iter().any(|f| f == expected),
            "{expected}: {fields:?}"
        );
    }
    assert!(errors[0]
        .to_string()
        .starts_with("a.json:objects[0].properties.physics.shape: "));
}

#[test]
fn render_geometry_becomes_meshes_and_hulls() {
    let corners = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ];
    let faces = [0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3];
    let mesh = Mesh::from_indexed(&corners, None, None, &faces).unwrap();
    let geometry = Geometry::from_mesh(&mesh);
    assert!(matches!(geometry.mesh_shape(), Some(Shape::Mesh(_))));
    assert!(matches!(geometry.hull_shape(), Some(Shape::Hull(_))));

    let model = ModelData {
        nodes: vec![
            Node {
                translation: [0.0, 5.0, 0.0],
                scale: [2.0; 3],
                ..Node::default()
            },
            Node {
                parent: Some(0),
                translation: [1.0, 0.0, 0.0],
                ..Node::default()
            },
        ],
        parts: vec![Part {
            node: 1,
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            indices: vec![0, 2, 1],
            ..Part::default()
        }],
        skins: Vec::new(),
        clips: Vec::new(),
    };
    let geometry = Geometry::from_model(&model);
    assert_eq!(geometry.positions[1], Vec3(4.0, 5.0, 0.0));
    assert!(geometry.mesh_shape().is_some() && geometry.hull_shape().is_none());
}
