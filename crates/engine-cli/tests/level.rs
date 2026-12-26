#![cfg(feature = "3d")]

use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn level(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_engine"))
        .args(["level", "--project"])
        .arg(root)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(output.status.success(), report["passed"] == true);
    report
}

fn write_triangle(path: &Path, width: f32) {
    let mut description = serde_json::to_vec(&json!({
        "asset":{"version":"2.0"},
        "scene":0,
        "scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
            "min":[0,0,0],"max":[width,1,0]}],
        "bufferViews":[{"buffer":0,"byteLength":36,"target":34962}],
        "buffers":[{"byteLength":36}]
    }))
    .unwrap();
    description.resize(description.len().next_multiple_of(4), b' ');
    let mut glb = Vec::new();
    glb.extend_from_slice(b"glTF");
    for value in [2, (64 + description.len()) as u32, description.len() as u32] {
        glb.extend_from_slice(&value.to_le_bytes());
    }
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&description);
    glb.extend_from_slice(&36u32.to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    for position in [0., 0., 0., width, 0., 0., 0., 1., 0.] {
        glb.extend_from_slice(&position.to_le_bytes());
    }
    fs::write(path, glb).unwrap();
}

#[test]
fn level_reimport_preserves_authored_files_and_last_good_artifact() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project with spaces");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package.metadata.relay]\nlevel_index = 'level project.json'\n",
    )
    .unwrap();
    let index = json!({
        "version":1,"start":{"scene":"room","spawn":"start"},
        "scenes":[{"id":"room","path":"room level.json"}],
        "prefabs":[{"id":"pedestal","path":"pedestal.json"}],
        "assets":[{"id":"statue","source":"model source.glb","path":"generated/model asset.rmodel"}]
    });
    let scene = json!({
        "version":1,
        "spawns":[{"id":"start","position":[0,0,0]}],
        "objects":[{"id":"one","prefab":"pedestal","position":[4,2,3],
            "properties":{"metallic":0.35}}]
    });
    let prefab = json!({
        "version":1,"kind":"decoration","asset":"statue","properties":{"roughness":0.15}
    });
    for (name, value) in [
        ("level project.json", &index),
        ("room level.json", &scene),
        ("pedestal.json", &prefab),
    ] {
        fs::write(root.join(name), serde_json::to_vec_pretty(value).unwrap()).unwrap();
    }
    let before = ["level project.json", "room level.json", "pedestal.json"]
        .map(|name| fs::read(root.join(name)).unwrap());
    let artifact = root.join("generated/model asset.rmodel");
    let source = root.join("model source.glb");
    write_triangle(&source, 1.);
    let original_source = fs::read(&source).unwrap();
    let stale = level(&root, &["check"]);
    assert_eq!(stale["assets"][0]["status"], "stale", "{stale}");
    assert_eq!(stale["diagnostics"][0]["file"], "level project.json");
    assert_eq!(stale["diagnostics"][0]["field"], "assets[0].path");
    assert_eq!(
        level(&root, &["reimport"])["assets"][0]["status"],
        "reimported"
    );
    let original_model = fs::read(&artifact).unwrap();
    assert_eq!(level(&root, &["watch", "--once"])["passed"], true);

    write_triangle(&source, 2.);
    assert_eq!(level(&root, &["check"])["assets"][0]["status"], "stale");
    assert_eq!(
        level(&root, &["reimport"])["assets"][0]["status"],
        "reimported"
    );
    let updated_model = fs::read(&artifact).unwrap();
    assert_ne!(updated_model, original_model);
    assert_eq!(
        level(&root, &["reimport"])["assets"][0]["status"],
        "current"
    );

    fs::write(&source, b"broken GLB").unwrap();
    let failed = level(&root, &["reimport"]);
    assert_eq!(failed["passed"], false);
    assert_eq!(failed["assets"][0]["status"], "error");
    assert_eq!(fs::read(&artifact).unwrap(), updated_model);

    fs::write(&source, original_source).unwrap();
    assert_eq!(level(&root, &["reimport"])["passed"], true);
    assert_eq!(fs::read(&artifact).unwrap(), original_model);
    let after = ["level project.json", "room level.json", "pedestal.json"]
        .map(|name| fs::read(root.join(name)).unwrap());
    assert_eq!(before, after);

    let hdr = root.join("room lighting.hdr");
    let write_hdr = |red| {
        let mut bytes = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
        bytes.extend([red, 64, 32, 128].repeat(8));
        fs::write(&hdr, bytes).unwrap();
    };
    let mut lit_index = index.clone();
    lit_index["assets"][0]["environment"] =
        json!({"path":"room lighting.hdr","intensity":1.6,"yaw":20.0});
    fs::write(
        root.join("level project.json"),
        serde_json::to_vec_pretty(&lit_index).unwrap(),
    )
    .unwrap();
    write_hdr(128);
    assert_eq!(level(&root, &["reimport"])["passed"], true);
    let lit_model = fs::read(&artifact).unwrap();
    assert_ne!(lit_model, original_model);
    fs::remove_file(&artifact).unwrap();
    assert_eq!(level(&root, &["reimport"])["passed"], true);
    assert_eq!(fs::read(&artifact).unwrap(), lit_model);
    write_hdr(176);
    assert_eq!(level(&root, &["check"])["assets"][0]["status"], "stale");
    assert_eq!(level(&root, &["reimport"])["passed"], true);
    let relit_model = fs::read(&artifact).unwrap();
    assert_ne!(relit_model, lit_model);
    fs::write(&hdr, b"broken HDR").unwrap();
    let failed = level(&root, &["reimport"]);
    assert_eq!(
        failed["diagnostics"][0]["field"],
        "assets[0].environment.path"
    );
    assert_eq!(fs::read(&artifact).unwrap(), relit_model);

    fs::write(root.join("artist model.rmodel"), &updated_model).unwrap();
    let mut copied_index = index;
    copied_index["assets"][0]["source"] = json!("artist model.rmodel");
    fs::write(
        root.join("level project.json"),
        serde_json::to_vec_pretty(&copied_index).unwrap(),
    )
    .unwrap();
    assert_eq!(
        level(&root, &["reimport"])["assets"][0]["status"],
        "reimported"
    );
    assert_eq!(fs::read(&artifact).unwrap(), updated_model);

    let mut invalid = scene;
    invalid["objects"][0]["prefab"] = json!("missing-pedestal");
    fs::write(
        root.join("room level.json"),
        serde_json::to_vec(&invalid).unwrap(),
    )
    .unwrap();
    let failed = level(&root, &["check"]);
    assert_eq!(failed["passed"], false);
    assert!(failed["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|diagnostic| diagnostic["file"] == "room level.json"
            && diagnostic["field"] == "objects[0].prefab"));
}
