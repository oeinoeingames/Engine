use super::{load, Atlas, Imported, Material};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use serde_json::{json, Value};
use std::{fs, path::Path};
use tempfile::TempDir;

fn root() -> TempDir {
    TempDir::new().unwrap()
}

fn png(pixel: [u8; 4]) -> Vec<u8> {
    let mut data = Vec::new();
    PngEncoder::new(&mut data)
        .write_image(&pixel, 1, 1, ExtendedColorType::Rgba8)
        .unwrap();
    data
}

fn atlas_pixel(atlas: &Atlas, material: &Material, plane: &[u8]) -> [u8; 4] {
    let [x, y, _, _] = material.rect;
    let x = (x * atlas.width as f32).round() as usize;
    let y = (y * atlas.height as f32).round() as usize;
    let index = (y * atlas.width as usize + x) * 4;
    plane[index..index + 4].try_into().unwrap()
}

#[test]
fn obj_concave_faces_negative_indices_and_material_atlas() {
    let root = root();
    fs::create_dir(root.path().join("materials")).unwrap();
    fs::create_dir(root.path().join("textures")).unwrap();
    fs::write(
        root.path().join("mesh.obj"),
        r#"
mtllib materials/group one.mtl materials/extra.mtl
o Concave object
v 0 0 0
v 2 0 0
v 2 2 0
v 1 1 0
v 0 2 0
vt 0 0
vt 1 0
vt 1 1
vt 0.5 0.5
vt 0 1
vn 0 0 1
usemtl multi color
f -5/-5/-1 -4/-4/-1 -3/-3/-1 -2/-2/-1 -1/-1/-1
usemtl Plain
f 1 4 5
"#,
    )
    .unwrap();
    fs::write(
        root.path().join("materials/group one.mtl"),
        r#"
newmtl multi color
Kd 0.7 0.8 0.9
Pr 0.5
Pm 0.8
Ke 0.2 0.3 0.4
d 0.5
map_Kd -clamp on "../textures/base color.png"
map_Pr -clamp on ../textures/rough.png
map_Pm -clamp on ../textures/metal.png
map_Ke -clamp on ../textures/emission.png
map_d -clamp on ../textures/opacity.png
norm -clamp on ../textures/normal.png
"#,
    )
    .unwrap();
    fs::write(
        root.path().join("materials/extra.mtl"),
        "newmtl Plain\nKd 0.1 0.2 0.3\nNs 10\n",
    )
    .unwrap();
    for (name, pixel) in [
        ("base color", [40, 80, 120, 128]),
        ("rough", [64, 64, 64, 255]),
        ("metal", [128, 128, 128, 255]),
        ("emission", [255, 128, 0, 255]),
        ("opacity", [128, 128, 128, 255]),
        ("normal", [128, 128, 255, 255]),
    ] {
        fs::write(root.path().join(format!("textures/{name}.png")), png(pixel)).unwrap();
    }
    let model = load(root.path(), &root.path().join("mesh.obj"), 32).unwrap();
    assert_eq!(model.nodes.len(), 1);
    assert_eq!(model.parts.len(), 2);
    let part = &model.parts[0];
    assert_eq!(part.name, "Concave object/multi color");
    assert_eq!(part.indices.len(), 9);
    assert!(part.normals.iter().all(|n| *n == [0., 0., 1.]));
    let area: f64 = part
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|tri| {
            let [a, b, c] = tri.map(|id| part.positions[id as usize]);
            let normal = super::triangle_normal(a, b, c);
            assert!(normal[2] > 0.);
            normal[2] / 2.
        })
        .sum();
    assert_eq!(area, 3.);
    let origin = part
        .positions
        .iter()
        .position(|p| *p == [0., 0., 0.])
        .unwrap();
    assert_eq!(part.uv[origin], [0., 1.]);
    assert_eq!(part.material.mapped, 3);
    assert_eq!(part.material.albedo, [0.7, 0.8, 0.9]);
    assert_eq!(part.material.metallic, 0.8);
    assert_eq!(part.material.alpha_cutoff, 0.5);
    assert_eq!(model.parts[1].material.mapped, 0);
    assert_eq!(model.parts[1].material.roughness, (2_f32 / 12.).sqrt());
    let atlas = model.atlas.unwrap();
    assert_eq!(
        atlas_pixel(&atlas, &part.material, &atlas.color),
        [40, 80, 120, 64]
    );
    assert_eq!(
        atlas_pixel(&atlas, &part.material, &atlas.normal),
        [128, 127, 255, 128]
    );
    assert_eq!(
        atlas_pixel(&atlas, &part.material, &atlas.aux),
        [255, 128, 0, 32]
    );
    assert!(
        atlas
            .aux
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == [255, 128, 0, 32]),
        "a 1px tile replicates into its gutters"
    );
}

#[test]
fn obj_smooths_normals_across_uv_seams_and_rejects_bad_indices() {
    let root = root();
    let input = root.path().join("smooth.obj");
    fs::write(
        &input,
        r#"
v 0 0 0
v 1 0 0
v 0 1 0
v 0 0 1
vt 0 0
vt 1 0
s 2
f 1/1 2/1 3/1
f 1/2 4/2 2/2
"#,
    )
    .unwrap();
    let model = load(root.path(), &input, 16).unwrap();
    let part = &model.parts[0];
    for (position, normal) in part.positions.iter().zip(&part.normals) {
        if *position == [0.; 3] || *position == [1., 0., 0.] {
            assert_eq!(*normal, [0., 2_f32.sqrt().recip(), 2_f32.sqrt().recip()]);
        }
    }
    fs::write(&input, "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 -5\n").unwrap();
    let error = load(root.path(), &input, 16).unwrap_err();
    assert!(format!("{error:#}").contains("out of bounds"));
}

fn push_view(binary: &mut Vec<u8>, views: &mut Vec<Value>, bytes: Vec<u8>) -> usize {
    while !binary.len().is_multiple_of(4) {
        binary.push(0);
    }
    let slot = views.len();
    views.push(json!({"buffer":0,"byteOffset":binary.len(),"byteLength":bytes.len()}));
    binary.extend(bytes);
    slot
}

fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn glb(path: &Path, json: &Value, bytes: &[u8]) {
    let mut json = serde_json::to_vec(json).unwrap();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut data = vec![];
    data.extend_from_slice(b"glTF");
    data.extend(2_u32.to_le_bytes());
    let bytes_len = bytes.len().next_multiple_of(4);
    data.extend(((28 + json.len() + bytes_len) as u32).to_le_bytes());
    data.extend((json.len() as u32).to_le_bytes());
    data.extend(b"JSON");
    data.extend(json);
    data.extend((bytes_len as u32).to_le_bytes());
    data.extend(b"BIN\0");
    data.extend(bytes);
    data.resize(data.len() + bytes_len - bytes.len(), 0);
    fs::write(path, data).unwrap();
}

#[test]
fn glb_embedded_pbr_skin_and_cubic_animation_preserve_source_semantics() {
    let root = root();
    let path = root.path().join("skinned.glb");
    let mut binary = Vec::new();
    let mut views = Vec::new();
    let positions = push_view(
        &mut binary,
        &mut views,
        floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]),
    );
    let joints = push_view(&mut binary, &mut views, vec![0; 12]);
    let weights = push_view(&mut binary, &mut views, floats(&[1., 0., 0., 0.].repeat(3)));
    let times = push_view(&mut binary, &mut views, floats(&[0., 2.]));
    let frames = push_view(
        &mut binary,
        &mut views,
        floats(&[
            0., 0., 0., 1., 2., 3., 1., 0., 0., 1., 0., 0., 4., 5., 6., 0., 0., 0.,
        ]),
    );
    let uv = push_view(&mut binary, &mut views, floats(&[0., 0., 1., 0., 0., 1.]));
    let texture = push_view(&mut binary, &mut views, png([64, 128, 192, 128]));
    let model_json = json!({
        "asset":{"version":"2.0"},
        "extensionsUsed":["KHR_materials_emissive_strength","KHR_texture_transform"],
        "scene":1, "scenes":[{"nodes":[3,5]},{"nodes":[0]}],
        "nodes":[
            {"name":"Parent","translation":[2,0,0],"children":[1]},
            {"name":"Character","mesh":0,"skin":0,"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,3,0,1]},
            {},
            {"name":"Rig","children":[4]},
            {"name":"Bone"},
            {"name":"Other scene","mesh":0}
        ],
        "skins":[{"name":"Rig skin","joints":[4],"skeleton":3}],
        "buffers":[{"byteLength":binary.len()}],"bufferViews":views,
        "accessors":[
            {"bufferView":positions,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":joints,"componentType":5121,"count":3,"type":"VEC4"},
            {"bufferView":weights,"componentType":5126,"count":3,"type":"VEC4"},
            {"bufferView":times,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[2]},
            {"bufferView":frames,"componentType":5126,"count":6,"type":"VEC3"},
            {"bufferView":uv,"componentType":5126,"count":3,"type":"VEC2"}
        ],
        "meshes":[{"name":"Body","primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"TEXCOORD_1":5},"material":0}]}],
        "textures":[{"source":0,"sampler":0}],"samplers":[{"wrapS":33071,"wrapT":33071}],
        "images":[{"bufferView":texture,"mimeType":"image/png"}],
        "materials":[{
            "name":"Paint",
            "pbrMetallicRoughness":{
                "baseColorFactor":[0.7,0.8,0.9,0.5],
                "baseColorTexture":{"index":0,"extensions":{"KHR_texture_transform":{"texCoord":1,"offset":[0.25,0.5]}}},
                "metallicRoughnessTexture":{"index":0,"texCoord":1,"extensions":{"KHR_texture_transform":{"offset":[0.25,0.5]}}},
                "metallicFactor":0.4,"roughnessFactor":0.6
            },
            "occlusionTexture":{"index":0,"texCoord":1,"strength":0.5,"extensions":{"KHR_texture_transform":{"offset":[0.25,0.5]}}},
            "emissiveFactor":[0.5,0.3,0.2],
            "alphaMode":"BLEND",
            "extensions":{"KHR_materials_emissive_strength":{"emissiveStrength":4}}
        }],
        "animations":[{
            "name":"Move",
            "channels":[{"sampler":0,"target":{"node":4,"path":"translation"}}],
            "samplers":[{"input":3,"output":4,"interpolation":"CUBICSPLINE"}]
        }]
    });
    glb(&path, &model_json, &binary);
    let model = load(root.path(), &path, 32).unwrap();
    assert_eq!(
        model
            .nodes
            .iter()
            .map(|n| n.name.as_str())
            .collect::<Vec<_>>(),
        ["Parent", "Character", "Rig", "Bone"]
    );
    assert_eq!(model.nodes[1].parent, Some(0));
    assert_eq!(model.nodes[1].translation, [0., 3., 0.]);
    assert_eq!(model.nodes[1].rotation, [0., 0., 0., 1.]);
    assert_eq!(model.nodes[1].scale, [1.; 3]);
    assert_eq!(model.nodes[3].parent, Some(2));
    assert_eq!(model.parts.len(), 1);
    let part = &model.parts[0];
    assert_eq!(part.skin, Some(0));
    assert_eq!(part.node, 1);
    assert_eq!(part.uv[0], [0.25, 0.5]);
    assert_eq!(part.weights, vec![[1., 0., 0., 0.]; 3]);
    assert_eq!(part.joints, vec![[0; 4]; 3]);
    assert_eq!(model.skins[0].joints, [3]);
    assert_eq!(model.skins[0].name, "Rig skin");
    assert_eq!(model.skins[0].inverse_bind[0][15], 1.);
    assert_eq!(model.clips[0].name, "Move");
    let track = &model.clips[0].tracks[0];
    assert_eq!(track.node, 3);
    assert_eq!(track.property, "translation");
    assert_eq!(track.interpolation, "CUBICSPLINE");
    assert_eq!(track.times, [0., 2.]);
    assert_eq!(track.values[4], [4., 5., 6., 0.]);
    assert_eq!(part.material.emission, [2., 1.2, 0.8]);
    let atlas = model.atlas.unwrap();
    assert_eq!(
        atlas_pixel(&atlas, &part.material, &atlas.color),
        [64, 128, 192, 128]
    );
    assert_eq!(
        atlas_pixel(&atlas, &part.material, &atlas.normal),
        [128, 128, 160, 192]
    );
    assert_eq!(part.material.mapped, 5);
    assert_eq!(
        atlas_pixel(&atlas, &part.material, &atlas.aux),
        [255, 255, 255, 64]
    );
    assert!(model.warnings.iter().any(|v| v.contains("blend")));
}

#[test]
fn gltf_relative_escaped_assets_and_accessor_ranges_are_validated() {
    let root = root();
    let path = root.path().join("mesh.gltf");
    let vertices = floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
    fs::write(root.path().join("vertices 1.bin"), &vertices).unwrap();
    fs::write(root.path().join("base 1.png"), png([20, 40, 60, 255])).unwrap();
    let mut spec = json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":vertices.len(),"uri":"vertices%201.bin"}],
        "bufferViews":[{"buffer":0,"byteLength":vertices.len()}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}],
        "textures":[{"source":0}],"images":[{"uri":"base%201.png"}]
    });
    fs::write(&path, spec.to_string()).unwrap();
    let model = load(root.path(), &path, 32).unwrap();
    assert!(model.warnings.iter().any(|v| v.contains("identity")));
    assert!(model
        .warnings
        .iter()
        .any(|v| v.contains("missing TEXCOORD_0")));
    assert_eq!(model.parts[0].indices, [0, 1, 2]);

    spec["accessors"][0]["count"] = json!(4);
    fs::write(&path, spec.to_string()).unwrap();
    assert!(format!("{:#}", load(root.path(), &path, 32).unwrap_err())
        .contains("exceeds its buffer view"));

    spec["accessors"][0]["count"] = json!(3);
    spec["images"][0]["uri"] = json!("https://external.invalid/image.png");
    fs::write(&path, spec.to_string()).unwrap();
    assert!(format!("{:#}", load(root.path(), &path, 32).unwrap_err()).contains("project-local"));
}

#[cfg(unix)]
#[test]
fn obj_rejects_material_textures_that_escape_project_via_symlinks() {
    let root = root();
    let external = TempDir::new().unwrap();
    let outside = external.path().join("image.png");
    fs::write(&outside, png([255, 255, 255, 255])).unwrap();
    std::os::unix::fs::symlink(&outside, root.path().join("escape.png")).unwrap();
    fs::write(
        root.path().join("mesh.mtl"),
        "newmtl Escape\nmap_Kd escape.png",
    )
    .unwrap();
    let mesh = root.path().join("mesh.obj");
    fs::write(
        &mesh,
        "mtllib mesh.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl Escape\nf 1 2 3",
    )
    .unwrap();
    assert!(format!("{:#}", load(root.path(), &mesh, 32).unwrap_err()).contains("outside project"));
}

#[test]
fn obj_reuses_blender_base_image_alpha_once_and_bakes_height_maps() {
    let root = root();
    fs::write(root.path().join("paint.png"), png([100, 100, 100, 192])).unwrap();
    let mut height = Vec::new();
    PngEncoder::new(&mut height)
        .write_image(&[0, 128, 255].repeat(3), 3, 3, ExtendedColorType::L8)
        .unwrap();
    fs::write(root.path().join("height.png"), height).unwrap();
    fs::write(
        root.path().join("paint.mtl"),
        "newmtl Paint\nmap_Kd paint.png\nmap_d paint.png\nmap_bump -bm 2 height.png",
    )
    .unwrap();
    let mesh = root.path().join("paint.obj");
    fs::write(
        &mesh,
        "mtllib paint.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl Paint\nf 1/1 2/2 3/3",
    )
    .unwrap();
    let model = load(root.path(), &mesh, 32).unwrap();
    let atlas = model.atlas.unwrap();
    let material = &model.parts[0].material;
    assert_eq!(material.albedo, [1.; 3]);
    assert_eq!(atlas_pixel(&atlas, material, &atlas.aux)[3], 192);
    let [x, y, _, _] = material.rect;
    let center = (((y * atlas.height as f32).round() as usize + 1) * atlas.width as usize
        + (x * atlas.width as f32).round() as usize
        + 1)
        * 4;
    assert!(atlas.normal[center] < 64 && atlas.normal[center + 2] > 128);
}

#[test]
fn gltf_sparse_vertices_check_bounds_and_apply_overrides() {
    let root = root();
    let path = root.path().join("sparse.glb");
    let mut binary = Vec::new();
    let mut views = Vec::new();
    let base = push_view(
        &mut binary,
        &mut views,
        floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]),
    );
    let indices = push_view(&mut binary, &mut views, vec![2]);
    let values = push_view(&mut binary, &mut views, floats(&[0., 3., 0.]));
    let model = json!({
        "asset":{"version":"2.0"},"buffers":[{"byteLength":binary.len()}],"bufferViews":views,
        "accessors":[{
            "bufferView":base,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,3,0],
            "sparse":{"count":1,"indices":{"bufferView":indices,"componentType":5121},"values":{"bufferView":values}}
        }],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
    });
    glb(&path, &model, &binary);
    let imported = load(root.path(), &path, 16).unwrap();
    assert_eq!(imported.parts[0].positions[2], [0., 3., 0.]);
    binary[36] = 3;
    glb(&path, &model, &binary);
    assert!(format!("{:#}", load(root.path(), &path, 16).unwrap_err())
        .contains("sparse accessor index"));
}

#[test]
fn blender_glb_and_obj_point_colors_match_and_the_pointer_pulses_before_skinning() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/orrery/assets")
        .canonicalize()
        .unwrap();
    let glb = load(&root, &root.join("orrery.glb"), 512).unwrap();
    let obj = load(&root, &root.join("orrery.obj"), 512).unwrap();
    let painted = |m: &Imported| {
        m.parts
            .iter()
            .flat_map(|p| p.colors.iter().copied())
            .collect::<Vec<_>>()
    };
    let colors = painted(&glb);
    assert_eq!(colors.len(), 24);
    let text = painted(&obj);
    assert!(!text.is_empty());
    for c in colors {
        assert!(
            text.iter()
                .any(|t| t.iter().zip(c).all(|(&a, b)| (a - b).abs() < 0.0003)),
            "{c:?}"
        );
    }
    let pointer = glb.parts.iter().find(|p| !p.targets.is_empty()).unwrap();
    assert!(pointer.skin.is_some());
    assert!(pointer.targets[0]
        .positions
        .iter()
        .flatten()
        .any(|d| d.abs() > 0.05));
    let node = pointer.node;
    let data = glb.cook(false).unwrap().0;
    let mut player = engine::scene::Model::decode(&data.encode().unwrap())
        .unwrap()
        .into_player();
    player.play("Transit").unwrap();
    assert!(player.morph_weights(node)[0] < 0.01);
    player.seek(0.5).unwrap();
    assert!(player.morph_weights(node)[0] > 0.99);
    player.seek(1.0).unwrap();
    assert!(player.morph_weights(node)[0] < 0.01);
}
