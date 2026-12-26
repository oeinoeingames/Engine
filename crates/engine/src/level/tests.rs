use super::*;

const INDEX: &str = r#"{
    "version":1, "start":{"scene":"court","spawn":"arrival"},
    "scenes":[{"id":"court","path":"scenes/court.json"},{"id":"vault","path":"scenes/vault.json"}],
    "prefabs":[{"id":"stand","path":"stand.json"},{"id":"gate","path":"gate.json"}],
    "assets":[
        {"id":"door","path":"assets/door.rmodel","source":"art/door.glb","dependencies":["texture"]},
        {"id":"texture","path":"assets/door.png"}
    ]
}"#;

const COURT: &str = r#"{
    "version":1, "properties":{"size":[32,32]},
    "objects":[
        {"id":"threshold","parent":"wall","prefab":"gate","position":[4,0,8],
         "properties":{"material":{"color":"amber"}}},
        {"id":"wall","kind":"wall"}
    ],
    "spawns":[{"id":"arrival","position":[0,0,0]}],
    "transitions":[{"trigger":"threshold","target":{"scene":"vault","spawn":"arrival"}}]
}"#;
const VAULT: &str = r#"{"version":1,"spawns":[{"id":"arrival","position":[8,3,3]}]}"#;
const STAND: &str = r#"{"version":1,"asset":"door","position":[100,0,100],"scale":[2,2,2],
    "properties":{"material":{"color":"gray","metalness":0.8},"collider":[1,2,1]}}"#;
const GATE: &str = r#"{"version":1,"extends":"stand","kind":"interactable",
    "properties":{"material":{"roughness":0.4},"label":"Gate"}}"#;

fn fixture() -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([
        ("content/index.json", INDEX),
        ("content/scenes/court.json", COURT),
        ("content/scenes/vault.json", VAULT),
        ("content/stand.json", STAND),
        ("content/gate.json", GATE),
    ])
}

fn load(files: BTreeMap<&str, &str>) -> Result<LevelProject, Vec<Diagnostic>> {
    LevelProject::load("content/index.json", |path| {
        files.get(path).map(|text| text.as_bytes().to_vec())
    })
}

#[test]
fn layered_prefabs_preserve_placement_and_material_overrides_on_asset_change() {
    let mut files = fixture();
    let original = load(files.clone()).unwrap();
    let changed_index = INDEX.replace("assets/door.rmodel", "assets/door-v2.rmodel");
    files.insert("content/index.json", &changed_index);
    let updated = load(files).unwrap();

    assert_eq!(original.scene("court"), updated.scene("court"));
    let court = updated.scene("court").unwrap();
    let gate = court.object("threshold").unwrap();
    assert_eq!(gate.kind, "interactable");
    assert_eq!(gate.position, [4., 0., 8.]);
    assert_eq!(gate.scale, [2., 2., 2.]);
    assert_eq!(gate.parent.as_deref(), Some("wall"));
    assert_eq!(gate.properties["label"], "Gate");
    assert_eq!(gate.properties["material"]["color"], "amber");
    assert_eq!(gate.properties["material"]["metalness"], 0.8);
    assert_eq!(gate.properties["material"]["roughness"], 0.4);
    assert_eq!(
        updated.content_path(&updated.asset(gate.asset.as_deref().unwrap()).unwrap().path),
        "content/assets/door-v2.rmodel"
    );
    assert_eq!(updated.start.scene, "court");
    let target = court.transition("threshold").unwrap();
    let arrival = updated
        .scene(&target.scene)
        .unwrap()
        .spawn(&target.spawn)
        .unwrap();
    assert_eq!(arrival.position, [8., 3., 3.]);

    let mut world = World::default();
    let entities = court.spawn_into(&mut world);
    assert_eq!(world.get::<Object>(entities["threshold"]), Some(gate));
    assert_eq!(world.len(), 2);
}

#[test]
fn missing_runtime_asset_reports_manifest_field() {
    let project = load(fixture()).unwrap();
    let errors = project
        .validate_assets(|path| path == "content/assets/door.rmodel")
        .unwrap_err();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].file, "content/index.json");
    assert_eq!(errors[0].field, "assets[1].path");
}

#[test]
fn diagnoses_reference_errors_and_cycles_at_their_origin() {
    let mut files = fixture();
    let invalid_index = INDEX
        .replace(
            "\"dependencies\":[\"texture\"]",
            "\"dependencies\":[\"door\",\"missing\"]",
        )
        .replace("{\"id\":\"texture\",\"path\"", "{\"id\":\"door\",\"path\"");
    let invalid_stand = STAND.replace("\"version\":1", "\"version\":1,\"extends\":\"gate\"");
    let invalid_court = COURT
        .replace("\"parent\":\"wall\"", "\"parent\":\"threshold\"")
        .replace(
            "\"kind\":\"wall\"",
            "\"kind\":\"wall\",\"asset\":\"unknown\"",
        )
        .replace(
            "\"scene\":\"vault\",\"spawn\":\"arrival\"",
            "\"scene\":\"vault\",\"spawn\":\"missing\"",
        );
    files.insert("content/index.json", &invalid_index);
    files.insert("content/stand.json", &invalid_stand);
    files.insert("content/scenes/court.json", &invalid_court);
    let errors = load(files).unwrap_err();
    for (file, field, message) in [
        ("index.json", "assets[1].id", "duplicate ID"),
        ("index.json", "assets[0].dependencies[0]", "cycle"),
        (
            "index.json",
            "assets[0].dependencies[1]",
            "unknown asset dependency",
        ),
        ("stand.json", "extends", "prefab cycle"),
        ("scenes/court.json", "objects[0].parent", "cycle"),
        ("scenes/court.json", "objects[1].asset", "unknown asset"),
        (
            "scenes/court.json",
            "transitions[0].target.spawn",
            "unknown spawn",
        ),
    ] {
        assert!(
            errors
                .iter()
                .any(|diagnostic| diagnostic.file == format!("content/{file}")
                    && diagnostic.field == field
                    && diagnostic.message.contains(message)),
            "{errors:#?}"
        );
    }
}

#[test]
fn malformed_and_missing_prefab_documents_report_file_or_reference() {
    let mut files = fixture();
    files.insert("content/gate.json", r#"{"version":1,"position":[1,2]}"#);
    files.remove("content/stand.json");
    let errors = load(files).unwrap_err();
    assert!(errors
        .iter()
        .any(|e| e.file == "content/gate.json" && e.message.contains("invalid length")));
    assert!(errors
        .iter()
        .any(|e| e.file == "content/index.json" && e.field == "prefabs[0].path"));
    assert!(errors
        .iter()
        .any(|e| e.file == "content/scenes/court.json" && e.field == "objects[0].prefab"));
}

#[test]
fn rejects_path_escape_and_bad_version() {
    let mut files = fixture();
    let escaping = INDEX.replace("scenes/court.json", "../court.json");
    files.insert("content/index.json", &escaping);
    files.insert("content/scenes/vault.json", r#"{"version":2}"#);
    let errors = load(files).unwrap_err();
    assert!(errors
        .iter()
        .any(|e| e.file == "content/index.json" && e.field == "scenes[0].path"));
    assert!(errors
        .iter()
        .any(|e| e.file == "content/scenes/vault.json" && e.field == "version"));
}

#[test]
fn model_environment_metadata_defaults_and_validates_import_inputs() {
    let mut files = fixture();
    let index = INDEX.replace(
        r#""source":"art/door.glb""#,
        r#""source":"art/door.GLB","environment":{"path":"art/room.hdr"}"#,
    );
    files.insert("content/index.json", &index);
    let project = load(files.clone()).unwrap();
    let environment = project.asset("door").unwrap().environment.as_ref().unwrap();
    assert_eq!(
        project.content_path(&environment.path),
        "content/art/room.hdr"
    );
    assert_eq!(environment.intensity, 1.);
    assert_eq!(environment.yaw, 0.);

    let invalid = index.replace(
        r#""source":"art/door.GLB","environment":{"path":"art/room.hdr"}"#,
        r#""environment":{"path":"../room.hdr","intensity":-1,"yaw":1e100}"#,
    );
    files.insert("content/index.json", &invalid);
    let errors = load(files).unwrap_err();
    for field in [
        "environment",
        "environment.path",
        "environment.intensity",
        "environment.yaw",
    ] {
        assert!(
            errors.iter().any(|error| error.file == "content/index.json"
                && error.field == format!("assets[0].{field}")),
            "{errors:#?}"
        );
    }
}

#[test]
fn world_transform_composes_nested_translations_rotations_and_scales() {
    let mut files = fixture();
    files.insert(
        "content/scenes/vault.json",
        r#"{
            "version":1,
            "spawns":[{"id":"arrival","position":[0,0,0]}],
            "objects":[
                {"id":"leaf","parent":"middle","position":[1,2,3],
                 "rotation":[0,1.570796326795,0],"scale":[1,2,0.5]},
                {"id":"root","position":[10,20,30],
                 "rotation":[0,0,1.570796326795],"scale":[2,3,4]},
                {"id":"middle","parent":"root","position":[1,2,3],
                 "rotation":[1.570796326795,0,0],"scale":[2,1,1]}
            ]
        }"#,
    );
    let project = load(files).unwrap();
    let leaf = project.scene("vault").unwrap().object("leaf").unwrap();
    let world = leaf.world_transform;
    let close = |actual: [f32; 3], expected: [f32; 3]| {
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 0.0001),
            "expected {expected:?}; got {actual:?}"
        );
    };
    assert_eq!(leaf.position, [1., 2., 3.]);
    close(world.position, [13., 26., 50.]);
    close(world.transform_point([1., 2., 3.]), [10., 32., 66.]);
    close(world.half_extents([1., 2., 3.]), [3., 6., 16.]);
    #[cfg(feature = "3d")]
    close(
        world
            .matrix()
            .transform_point(scene::Vec3(1., 2., 3.))
            .to_array(),
        [10., 32., 66.],
    );
}
