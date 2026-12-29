use alloc::{collections::BTreeMap, string::String, vec::Vec};
use engine::{
    level::{LevelProject, Object},
    model_asset::ModelAsset,
    scene::{Aabb, Animator, ColliderId, ColliderKind, CollisionFilter, Mat4, PhysicsWorld, Vec3},
};

pub const FILTER: CollisionFilter = CollisionFilter::new(1, 2 | 4);
const SOLID: CollisionFilter = CollisionFilter::new(2, 1);
const TRIGGER: CollisionFilter = CollisionFilter::new(4, 1);

pub struct DisplayObject {
    pub root: Mat4,
    pub animation: Animator,
}

pub struct Receiver {
    pub display: DisplayObject,
    pub origin: Vec3,
    pub tint: Vec3,
    pub collider: ColliderId,
}

pub struct Vault {
    pub id: String,
    pub spawn: Vec3,
    pub scenery: Vec<DisplayObject>,
    pub receivers: [Receiver; 3],
    pub gate: DisplayObject,
    pub gate_bounds: Aabb,
    pub gate_collider: ColliderId,
    pub exit: ColliderId,
    pub physics: PhysicsWorld,
    pub surfaces: ModelAsset,
    pub model_bytes: usize,
}

fn read(path: &str) -> Option<Vec<u8>> {
    #[cfg(not(target_os = "none"))]
    if let Some(directory) = std::env::var_os("RELAY_CONTENT_DIR") {
        return std::fs::read(std::path::Path::new(&directory).join(path)).ok();
    }

    embedded_level(path).map(<[u8]>::to_vec)
}

include!(concat!(env!("OUT_DIR"), "/levels.rs"));

fn property_vec(object: &Object, name: &str) -> Option<Vec3> {
    let value = object.properties.get(name)?;
    serde_json::from_value::<[f32; 3]>(value.clone())
        .ok()
        .map(Vec3::from)
}

impl Vault {
    pub fn load(world: &mut engine::world::World) -> Self {
        let project =
            LevelProject::load("project.levels.json", read).expect("Prism Vault level data");
        let scene = project.scene(&project.start.scene).expect("start scene");
        let spawn = scene
            .spawn(&project.start.spawn)
            .expect("arrival spawn")
            .position
            .into();
        scene.spawn_into(world);
        let mut models = BTreeMap::new();
        for object in &scene.objects {
            let Some(id) = &object.asset else { continue };
            if !models.contains_key(id) {
                let asset = project.asset(id).expect("validated model reference");
                let bytes = read(&project.content_path(&asset.path)).expect("cooked model");
                models.insert(
                    id.clone(),
                    ModelAsset::decode(&bytes).expect("Prism Vault model"),
                );
            }
        }

        let mut physics = PhysicsWorld::default();
        let mut scenery = Vec::new();
        let mut receivers = [None, None, None];
        let mut gate = None;
        let mut exit = None;
        let mut room_asset = None;
        for object in &scene.objects {
            let root = object.world_transform.matrix();
            let origin = root.transform_point(Vec3::ZERO);
            let display = || {
                let asset = &models[object.asset.as_ref().expect("object model")];
                DisplayObject {
                    root,
                    animation: asset.model.instantiate(),
                }
            };
            let bounds = |center: Vec3| {
                let half = property_vec(object, "collider").unwrap_or_else(|| {
                    panic!(
                        "{}: {}.collider must contain three half extents",
                        scene.file, object.id
                    )
                });
                Aabb::from_center_half_size(
                    object
                        .world_transform
                        .transform_point(center.to_array())
                        .into(),
                    object.world_transform.half_extents(half.to_array()).into(),
                )
            };
            match object.kind.as_str() {
                "mesh" => {
                    if room_asset.is_none() {
                        room_asset = object.asset.clone();
                    }
                    scenery.push(display());
                }
                "receiver" => {
                    let order = object.properties["order"]
                        .as_u64()
                        .filter(|&order| order < 3)
                        .unwrap_or_else(|| {
                            panic!("{}: {}.order must be 0, 1 or 2", scene.file, object.id)
                        }) as usize;
                    let collider = physics.add_filtered_collider(
                        bounds(Vec3(0., -0.4, 0.)),
                        SOLID,
                        ColliderKind::Solid,
                    );
                    let tint = property_vec(object, "tint").expect("receiver material tint");
                    assert!(receivers[order]
                        .replace(Receiver {
                            display: display(),
                            origin,
                            tint,
                            collider
                        })
                        .is_none());
                }
                "gate" => {
                    let closed_bounds = bounds(Vec3(0., 1.65, 0.));
                    let collider =
                        physics.add_filtered_collider(closed_bounds, SOLID, ColliderKind::Solid);
                    assert!(gate.replace((display(), closed_bounds, collider)).is_none());
                }
                "exit" => {
                    let collider = physics.add_filtered_collider(
                        bounds(Vec3::ZERO),
                        TRIGGER,
                        ColliderKind::Trigger,
                    );
                    assert!(exit.replace(collider).is_none());
                }
                "solid" => {
                    physics.add_filtered_collider(bounds(Vec3::ZERO), SOLID, ColliderKind::Solid);
                }
                "group" => {}
                other => panic!("unrecognized vault object kind {other}"),
            }
        }
        let (gate, gate_bounds, gate_collider) = gate.expect("iris gate");
        let model_bytes = models.values().map(ModelAsset::resident_bytes).sum();
        Self {
            id: scene.id.clone(),
            spawn,
            scenery,
            receivers: receivers.map(|item| item.expect("three receivers")),
            gate,
            gate_bounds,
            gate_collider,
            exit: exit.expect("exit trigger"),
            physics,
            model_bytes,
            surfaces: models
                .remove(&room_asset.expect("room surface source"))
                .unwrap(),
        }
    }
}
