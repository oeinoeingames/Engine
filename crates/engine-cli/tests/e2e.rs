use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;
fn engine(cwd: &Path, args: &[&str], ok: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_engine"))
        .current_dir(cwd)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&result.stdout);
    let data: Value = serde_json::from_str(&text).unwrap_or_else(|_| {
        panic!(
            "bad output {text}, stderr {}",
            String::from_utf8_lossy(&result.stderr)
        )
    });
    assert_eq!(
        result.status.success(),
        ok,
        "args={args:?} output={text} stderr={}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(data["passed"], ok);
    data
}
#[test]
fn templates_cannot_overwrite_or_reference_outside_assets() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    engine(root, &["new", "my-game"], true);
    engine(root, &["new", "my-game"], false);
    let path = root.join("my-game/engine.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(root.join("outside.json"), "[]").unwrap();
    fs::write(&path, text.replace("assets/chart.json", "../outside.json")).unwrap();
    let err = engine(root, &["--project", "my-game", "validate"], false);
    assert!(err["error"].as_str().unwrap().contains("outside project"));
}
#[test]
fn packaged_score_uses_the_same_store_as_the_storage_cli_and_reopens_a_previous_generation() {
    let tmp = tempdir().unwrap();
    engine(tmp.path(), &["new", "demo"], true);
    let dir = tmp.path().join("demo");
    engine(&dir, &["build", "--target", "pak"], true);
    let storage = |cmd, key| engine(&dir, &["storage", "--dir", "store", cmd, key], true);
    engine(
        &dir,
        &[
            "storage",
            "--dir",
            "store",
            "put",
            "settings/language",
            "한국어",
        ],
        true,
    );
    let replay = |path| {
        engine(
            &dir,
            &[
                "replay",
                path,
                "--pak",
                "dist/game.pak",
                "--storage-dir",
                "store",
            ],
            true,
        )
    };
    let result = replay("replays/perfect.json");
    assert_eq!(result["state"]["score"], 98000);
    let score = storage("get", "score");
    assert_eq!(score["generation"], 2);
    assert_eq!(
        storage("get", "settings/language")["data"]["value"],
        "한국어"
    );
    assert_eq!(replay("replays/restart.json")["state"]["best"], 98000);
    assert_eq!(storage("remove", "score")["generation"], 3);
    fs::write(dir.join("empty.json"), json!({"version":1,"seed":42,"duration":800,"checks":[{"sample":0,"screen":"title","best":0}]}).to_string()).unwrap();
    assert_eq!(replay("empty.json")["state"]["best"], 0);
    fs::write(dir.join("store/data.1"), b"interrupted").unwrap();
    assert_eq!(replay("replays/restart.json")["state"]["best"], 98000);
    assert_eq!(storage("get", "score")["recovered"], true);
}

#[test]
fn play_record_replay_restart_and_report_first_failure() {
    let tmp = tempdir().unwrap();
    let p = tmp.path();
    engine(p, &["new", "demo"], true);
    let dir = p.join("demo");
    let report = engine(
        &dir,
        &["validate", "--target", "switch", "--budget-mib", "2048"],
        true,
    );
    assert_eq!(report["notes"], 98);
    engine(&dir, &["build", "--target", "pak"], true);
    let r = engine(
        &dir,
        &[
            "replay",
            "replays/perfect.json",
            "--pak",
            "dist/game.pak",
            "--record",
            "play.json",
            "--save",
            "scores.json",
            "--capture",
            "view.png",
            "--capture-frame",
            "412",
        ],
        true,
    );
    assert_eq!(r["state"]["score"], 98000);
    assert_eq!(r["checks"], 4);
    assert_eq!(r["music_underrun_frames"], 0);
    let bytes = fs::read(dir.join("view.png")).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    #[cfg(all(feature = "3d", feature = "spatial"))]
    {
        let again = engine(
            &dir,
            &[
                "replay",
                "play.json",
                "--render",
                "3d",
                "--audio",
                "spatial",
            ],
            true,
        );
        assert_eq!(r["state"]["score"], again["state"]["score"]);
        assert_eq!(again["state"]["perfect"], 98);
        assert_eq!(again["state"]["miss"], 0);
        assert_eq!(again["music_underrun_frames"], 0);
    }
    let restart = engine(
        &dir,
        &["replay", "replays/restart.json", "--save", "scores.json"],
        true,
    );
    assert_eq!(restart["state"]["best"], 98000);
    assert_eq!(restart["state"]["screen"], "title");
    fs::write(dir.join("wrong.json"),json!({"version":1,"seed":42,"duration":1000,"checks":[{"sample":801,"score":1},{"sample":802,"score":2}]}).to_string()).unwrap();
    let bad = engine(&dir, &["replay", "wrong.json"], false);
    assert_eq!(
        bad["failure"],
        json!({"expected":"1","actual":"0","field":"score","sample":801,"tick":1})
    );
    engine(&dir, &["test", "--ticks", "0"], false);
    let partial = engine(&dir, &["test", "--ticks", "100"], true);
    assert_eq!(partial["validation_scope"], "prefix");
    assert_eq!(partial["complete"], false);
}
#[test]
fn pcm_impulse_at_sample_123_survives_packing_and_non_tick_start() {
    let tmp = tempdir().unwrap();
    engine(tmp.path(), &["new", "demo"], true);
    let dir = tmp.path().join("demo");
    let config = dir.join("engine.toml");
    let mut p = fs::read_to_string(&config).unwrap();
    p.push_str("music = \"assets/song.wav\"\n");
    fs::write(config, p).unwrap();
    fs::write(dir.join("assets/chart.json"),json!({"version":1,"name":"Sync","artist":"Pulse","bpm":120,"duration":48000,"notes":[[42000,0]]}).to_string()).unwrap();
    let mut writer = hound::WavWriter::create(
        dir.join("assets/song.wav"),
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..48000 {
        writer
            .write_sample(if i == 0 { 16384i16 } else { 0 })
            .unwrap();
    }
    writer.finalize().unwrap();
    fs::write(dir.join("sync.json"),json!({"version":1,"seed":42,"duration":1600,"events":[{"sample":0,"action":"confirm"},{"sample":123,"action":"confirm"}],"checks":[{"sample":1600,"song_sample":1477}]}).to_string()).unwrap();
    engine(&dir, &["build", "--target", "pak"], true);
    engine(
        &dir,
        &[
            "--pak",
            "dist/game.pak",
            "replay",
            "sync.json",
            "--wav",
            "test.wav",
        ],
        true,
    );
    let mut reader = hound::WavReader::open(dir.join("test.wav")).unwrap();
    assert_eq!(reader.duration(), 1600);
    let samples: Vec<_> = reader.samples::<f32>().map(Result::unwrap).collect();
    assert_eq!(samples.iter().position(|x| *x != 0.), Some(246));
    assert_eq!(samples[246], 0.375);
    assert_eq!(samples[247], 0.375);
    let mut bytes = fs::read(dir.join("dist/game.pak")).unwrap();
    let pack = engine::assets::Pack::open(&bytes).unwrap();
    assert_eq!(pack.get("music-blocks", 0).unwrap().1.len(), 47 * 8);
    let offset = pack.get("music", 0).unwrap().0.offset;
    bytes[offset + game::PCM_BLOCK_BYTES + 100] ^= 1;
    fs::write(dir.join("bad.pak"), bytes).unwrap();
    let bad = engine(&dir, &["--pak", "bad.pak", "replay", "sync.json"], false);
    assert!(bad.to_string().contains("streamed PCM"), "{bad}");
}
#[cfg(all(any(target_os = "macos", windows), feature = "host"))]
#[test]
fn early_frame_limit_cannot_skip_assertions() {
    let tmp = tempdir().unwrap();
    let data = engine(tmp.path(), &["test", "--offscreen", "--frames", "1"], false);
    assert_eq!(data["checks_expected"], 1);
    assert_eq!(data["complete"], false);
    let data = engine(
        tmp.path(),
        &[
            "test",
            "--offscreen",
            "--capture-frame",
            "1",
            "--ticks",
            "3",
            "--capture",
            "test.png",
        ],
        true,
    );
    assert_eq!(data["metrics"]["frames"], 4);
    assert_eq!(data["metrics"]["audio_frames"], 2400);
    fs::write(tmp.path().join("partial.json"), json!({"version":1,"duration":1297,"seed":42,"events":[{"sample":310,"action":"confirm"}],"checks":[{"sample":1297,"screen":"select"}]}).to_string()).unwrap();
    let partial = engine(tmp.path(), &["replay", "partial.json", "--offscreen"], true);
    assert_eq!(partial["metrics"]["audio_frames"], 1297);
    assert_eq!(partial["metrics"]["frames"], 3);
    assert!(tmp.path().join("test.png").exists());
}

#[test]
fn rust_template_has_standalone_workspace_and_sdk_dependency() {
    let tmp = tempdir().unwrap();
    engine(tmp.path(), &["new", "Signal 7", "--template", "rust"], true);
    let p = tmp.path().join("Signal 7");
    let manifest: toml::Value =
        toml::from_str(&fs::read_to_string(p.join("Cargo.toml")).unwrap()).unwrap();
    assert_eq!(manifest["package"]["name"].as_str(), Some("game-signal-7"));
    assert!(manifest["workspace"].is_table());
    assert!(
        Path::new(manifest["dependencies"]["engine"]["path"].as_str().unwrap())
            .join("Cargo.toml")
            .is_file()
    );
    assert!(fs::read_to_string(p.join("src/main.rs"))
        .unwrap()
        .contains("game_signal_7::create"));
    engine(
        tmp.path(),
        &["new", "Signal 7", "--template", "rust"],
        false,
    );
    engine(
        tmp.path(),
        &[
            "new",
            "Another",
            "--template",
            "rust",
            "--offset-samples",
            "100",
        ],
        false,
    );
}

#[cfg(feature = "3d")]
#[test]
fn gltf_png_mip_selection_and_pak_integrity() {
    let tmp = tempdir().unwrap();
    engine(tmp.path(), &["new", "demo"], true);
    let p = tmp.path().join("demo");
    let config = p.join("engine.toml");
    let mut settings = fs::read_to_string(&config).unwrap();
    settings.push_str("background = \"assets/sky.png\"\nmodel = \"assets/item.gltf\"\n");
    fs::write(&config, settings).unwrap();
    let mut png = png::Encoder::new(
        fs::File::create(p.join("assets/sky.png")).unwrap(),
        1601,
        905,
    );
    png.set_color(png::ColorType::Rgb);
    let mut writer = png.write_header().unwrap();
    writer.write_image_data(&vec![71; 1601 * 905 * 3]).unwrap();
    writer.finish().unwrap();
    let tri = [-0.5f32, 0., 0., 0.5, 0., 0., 0., 1., 0.];
    let bin: Vec<u8> = tri.into_iter().flat_map(f32::to_le_bytes).collect();
    fs::write(p.join("assets/tri.bin"), bin).unwrap();
    let gltf = json!({
        "asset":{"version":"2.0"},
        "buffers":[{"uri":"tri.bin","byteLength":36}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36,"target":34962}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-0.5,0,0],"max":[0.5,1,0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
    });
    fs::write(p.join("assets/item.gltf"), gltf.to_string()).unwrap();
    let result = engine(
        &p,
        &["validate", "--render", "3d", "--budget-mib", "32"],
        true,
    );
    assert_eq!(result["loaded_mip"], 1);
    let entries = result["assets"].as_array().unwrap();
    assert!(entries
        .iter()
        .any(|e| e["name"] == "model" && e["size"].as_u64().unwrap() > 96));
    assert_eq!(result["model"]["triangles"], 1);
    assert_eq!(result["model"]["vertices"], 3);
    assert!(entries.iter().any(|e| e["name"] == "background"
        && e["level"] == 1
        && e["width"] == 801
        && e["height"] == 453));
    let switch = engine(
        &p,
        &["validate", "--target", "switch", "--budget-mib", "32"],
        true,
    );
    assert_eq!(switch["loaded_mip"], 0);
    assert!(switch["assets"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["width"].as_u64().unwrap() <= 1280));
    engine(&p, &["build", "--target", "pak", "--render", "3d"], true);
    engine(
        &p,
        &["run", "--pak", "dist/game.pak", "--capture", "mesh.png"],
        true,
    );
    assert!(p.join("mesh.png").metadata().unwrap().len() > 4096);
    let mut data = fs::read(p.join("dist/game.pak")).unwrap();
    *data.last_mut().unwrap() ^= 1;
    fs::write(p.join("damaged.pak"), data).unwrap();
    engine(&p, &["validate", "--pak", "damaged.pak"], false);
    fs::write(p.join("assets/tri.bin"), [0; 36]).unwrap();
    let msg = engine(&p, &["validate"], false);
    assert!(msg["error"].as_str().unwrap().contains("degenerate"));
}

#[test]
fn streamed_audio_can_exceed_the_resident_budget() {
    let tmp = tempdir().unwrap();
    engine(tmp.path(), &["new", "tiny"], true);
    let dir = tmp.path().join("tiny");
    let path = dir.join("engine.toml");
    let mut p = fs::read_to_string(&path).unwrap();
    p.push_str("music = \"assets/input.wav\"\n");
    fs::write(path, p).unwrap();
    let mut wav = hound::WavWriter::create(
        dir.join("assets/input.wav"),
        hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..8000 * 90 {
        wav.write_sample((i % 128) as i16).unwrap();
    }
    wav.finalize().unwrap();
    let args = ["build", "--target", "pak", "--budget-mib", "32"];
    let result = engine(&dir, &args, true);
    assert!(result["pack_bytes"].as_u64().unwrap() > 32 * 1024 * 1024);
    let v = engine(&dir, &["validate", "--pak", "dist/game.pak"], true);
    assert!(v["working_set_estimate"].as_u64().unwrap() < 16 * 1024 * 1024);
    let play = engine(
        &dir,
        &["test", "--pak", "dist/game.pak", "--headless"],
        true,
    );
    assert_eq!(play["state"]["score"], 98000);
    assert_eq!(play["music_underrun_frames"], 0);
}

#[cfg(feature = "3d")]
#[test]
fn paired_material_maps_pack_stream_and_reach_cpu_pixels() {
    let tmp = tempdir().unwrap();
    engine(
        tmp.path(),
        &["new", "floor", "--render", "3d", "--budget-mib", "32"],
        true,
    );
    let p = tmp.path().join("floor");
    let settings = p.join("engine.toml");
    let mut config = fs::read_to_string(&settings).unwrap();
    config.push_str("albedo = \"assets/panel.png\"\nnormal = \"assets/normal.png\"\n");
    fs::write(&settings, config).unwrap();
    let write = |name: &str, size: u32, color: [u8; 4]| {
        let mut png = png::Encoder::new(
            fs::File::create(p.join("assets").join(name)).unwrap(),
            size,
            size,
        );
        png.set_color(png::ColorType::Rgba);
        let mut writer = png.write_header().unwrap();
        writer
            .write_image_data(&color.repeat((size * size) as usize))
            .unwrap();
        writer.finish().unwrap();
    };
    write("panel.png", 768, [255, 2, 1, 200]);
    write("normal.png", 32, [128, 128, 255, 255]);
    let err = engine(&p, &["validate"], false);
    assert!(err["error"]
        .as_str()
        .unwrap()
        .contains("dimensions must match"));
    write("normal.png", 768, [128, 128, 255, 255]);
    engine(&p, &["build", "--target", "pak"], true);
    let result = engine(&p, &["validate", "--pak", "dist/game.pak"], true);
    assert_eq!(result["surface_mip"], 1);
    let data = fs::read(p.join("dist/game.pak")).unwrap();
    let mut stream = game::StreamedProject::open(data.as_slice(), data.len(), 32 << 20).unwrap();
    let content = stream.content().unwrap();
    assert!(content.has_surface());
    let (mut s, _) = game::Session::new(content, &[], 42, None, true).unwrap();
    s.draw();
    use engine::host::Application;
    let snapshot = s.picture();
    let maps = snapshot.surface.unwrap();
    assert_eq!((maps.width(), maps.height()), (384, 384));
    assert_eq!(&maps.color()[..4], &[255, 2, 1, 200]);
    let (packet, vertices) = snapshot.world.unwrap();
    let mut renderer = engine::scene::ReferenceRenderer::default();
    let mapped = renderer
        .render_with_maps(packet, vertices, 160, 90, Some(maps))
        .unwrap()
        .to_vec();
    let plain = renderer.render(packet, vertices, 160, 90).unwrap();
    assert!(
        mapped
            .iter()
            .zip(plain)
            .filter(|(a, b)| a.abs_diff(**b) > 10)
            .count()
            > 500
    );
}

#[test]
fn adaptive_desktop_cap_and_fixed_switch_ceiling_are_distinct() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let mac = engine(dir, &["validate"], true);
    assert_eq!(mac["adaptive_budget"], true);
    assert!((16..=8192).contains(&mac["budget_mib"].as_u64().unwrap()));
    let console = engine(dir, &["validate", "--target", "switch"], true);
    assert_eq!(console["adaptive_budget"], false);
    assert_eq!(console["budget_mib"], 2048);
    engine(
        dir,
        &["build", "--target", "pak", "--budget-mib", "128"],
        true,
    );
    let limit = engine(
        dir,
        &["test", "--pak", "dist/game.pak", "--ticks", "60"],
        true,
    );
    assert_eq!(limit["adaptive_budget"], false);
    assert_eq!(limit["budget_mib"], 128);
}

#[test]
fn recorded_calibration_round_trips_and_music_changes_are_detected() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path();
    let run = engine(
        dir,
        &["test", "--offset-samples", "2400", "--record", "sync.json"],
        true,
    );
    let replay = engine(dir, &["replay", "sync.json"], true);
    assert_eq!(run["state"], replay["state"]);
    assert_eq!(replay["source"]["offset_samples"], 2400);
    let explicit = engine(
        dir,
        &["replay", "sync.json", "--offset-samples", "0"],
        false,
    );
    assert_eq!(explicit["code"], "assertion");
    let mut trace: Value =
        serde_json::from_slice(&fs::read(dir.join("sync.json")).unwrap()).unwrap();
    trace["source"]["music_id"] = json!(123);
    fs::write(dir.join("sync.json"), trace.to_string()).unwrap();
    let stale = engine(dir, &["replay", "sync.json"], false);
    assert!(stale["error"].as_str().unwrap().contains("different music"));
}

#[test]
fn storage_binary_round_trip_recovery_and_quota() {
    let tmp = tempdir().unwrap();
    let p = tmp.path();
    let bytes = [0, 255, 0, 7, 4, 8, 12];
    fs::write(p.join("input"), bytes).unwrap();
    let result = engine(
        p,
        &[
            "storage",
            "--dir",
            "store",
            "put",
            "profile/음악",
            "--file",
            "input",
        ],
        true,
    );
    assert_eq!(result["generation"], 1);
    engine(
        p,
        &[
            "storage",
            "--dir",
            "store",
            "get",
            "profile/음악",
            "--out",
            "output",
        ],
        true,
    );
    assert_eq!(fs::read(p.join("output")).unwrap(), bytes);
    assert!(!p.join("store/profile").exists());
    engine(
        p,
        &["storage", "--dir", "store", "get", "profile/음악"],
        false,
    );
    engine(
        p,
        &["storage", "--dir", "store", "--quota", "10", "list"],
        false,
    );
    engine(p, &["storage", "--dir", "store", "put", "level", "3"], true);
    fs::write(p.join("store/data.0"), b"interrupted").unwrap();
    let list = engine(p, &["storage", "--dir", "store", "list"], true);
    assert_eq!(list["recovered"], true);
    assert_eq!(list["data"].as_array().unwrap().len(), 1);
    let result = engine(
        p,
        &["storage", "--dir", "store", "remove", "profile/음악"],
        true,
    );
    assert_eq!(result["data"]["removed"], true);
    assert_eq!(result["used"], 0);
    assert_eq!(
        engine(
            p,
            &["storage", "--dir", "store", "--quota", "1", "list"],
            true
        )["data"],
        json!([])
    );
}

#[test]
fn profiles_are_bounded_inspectable_and_regression_gates_require_valid_comparable_samples() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let load = |path: &str| -> Value {
        serde_json::from_slice(&fs::read(root.join(path)).unwrap()).unwrap()
    };
    let write =
        |path: &str, v: &Value| fs::write(root.join(path), serde_json::to_vec(v).unwrap()).unwrap();
    let a = engine(
        root,
        &[
            "profile",
            "--headless",
            "--ticks",
            "8",
            "--capture-frame",
            "1",
            "--ram-dump",
            "--profile-capacity",
            "3",
            "--out",
            "a",
            "--warmup",
            "1",
        ],
        true,
    );
    assert_eq!(a["profile"]["frames"], 3);
    let p = load("a/profile.json");
    assert_eq!(p["samples"].as_array().unwrap().len(), 3);
    assert_eq!(p["details"].as_array().unwrap().len(), 3);
    assert_eq!(p["total_frames"], 9);
    assert_eq!(p["inspection_frame"], 1);
    assert_eq!(p["details"][1]["sample"], 800);
    assert_eq!(p["output"], "virtual");
    assert!(p["workload"].is_string());
    assert_eq!(load("a/summary.json")["truncated"], true);
    assert_eq!(load("a/summary.json")["measured"], 2);
    assert!(
        load("a/trace.json")["traceEvents"]
            .as_array()
            .unwrap()
            .len()
            > 3
    );
    assert_eq!(
        fs::read_to_string(root.join("a/frames.csv"))
            .unwrap()
            .lines()
            .count(),
        4
    );
    let dump = engine(root, &["dump", "inspect", "a/frame.ram"], true);
    assert_eq!(dump["fingerprint"], p["dump_id"]);
    assert_eq!(dump["regions"].as_array().unwrap().len(), 2);
    assert_eq!(dump["regions"][1]["name"], "overlay");
    assert_eq!(dump["regions"][1]["bytes"], 1280 * 720 * 4);
    let diff = engine(root, &["dump", "diff", "a/frame.ram", "a/frame.ram"], true);
    assert!(diff["changes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["changed_bytes"] == 0));
    engine(root, &["dump", "pixel", "a/frame.ram", "1279", "719"], true);
    engine(
        root,
        &["dump", "pixel", "a/frame.ram", "1280", "720"],
        false,
    );
    engine(
        root,
        &["dump", "render", "a/frame.ram", "--capture", "rerender.png"],
        true,
    );
    engine(
        root,
        &[
            "analyze",
            "a",
            "--dump",
            "a/frame.ram",
            "--out",
            "recovered",
        ],
        true,
    );
    assert_eq!(
        fs::read(root.join("a/graphics/overlay.png")).unwrap(),
        fs::read(root.join("recovered/graphics/overlay.png")).unwrap()
    );
    engine(
        root,
        &["compare", "a", "recovered", "--max-regression", "0"],
        true,
    );
    let mut bytes = fs::read(root.join("a/frame.ram")).unwrap();
    bytes[800] ^= 1;
    fs::write(root.join("bad.ram"), bytes).unwrap();
    engine(root, &["dump", "inspect", "bad.ram"], false);
    engine(
        root,
        &[
            "profile",
            "--headless",
            "--ticks",
            "8",
            "--out",
            "b",
            "--seed",
            "13",
            "--no-inspection",
        ],
        true,
    );
    assert!(!root.join("b/frame.ram").exists() && !root.join("b/graphics").exists());
    assert_ne!(p["workload"], load("b/profile.json")["workload"]);
    engine(root, &["compare", "a", "b"], false);
    assert_eq!(
        engine(root, &["compare", "a", "b", "--allow-mismatch"], true)["matched"],
        false
    );
    engine(
        root,
        &[
            "compare",
            "a",
            "b",
            "--allow-mismatch",
            "--max-growth-mib",
            "1",
        ],
        false,
    );
    let mut baseline = p.clone();
    baseline["backend"] = json!("metal-offscreen");
    for row in baseline["samples"].as_array_mut().unwrap() {
        row["cpu_ns"] = json!(1000);
        row["gpu_ns"] = json!(2000);
        row["process_bytes"] = json!(4096);
    }
    baseline["process_peak_bytes"] = json!(4096);
    write("one.json", &baseline);
    let mut after = baseline.clone();
    after["samples"][0]["process_bytes"] = json!(4 << 20);
    write("two.json", &after);
    let growth = engine(
        root,
        &["compare", "one.json", "two.json", "--max-growth-mib", "1"],
        false,
    );
    assert_eq!(growth["failures"], json!(["process_bytes"]));
    for row in baseline["samples"].as_array_mut().unwrap() {
        row["cpu_ns"] = json!(0);
        row["gpu_ns"] = json!(0);
    }
    write("missing.json", &baseline);
    let failed = engine(
        root,
        &[
            "compare",
            "missing.json",
            "one.json",
            "--max-regression",
            "0",
        ],
        false,
    );
    assert_eq!(failed["failures"], json!(["cpu_ns", "gpu_ns"]));
    after["output"] = json!("edr");
    write("different.json", &after);
    engine(
        root,
        &[
            "compare",
            "one.json",
            "different.json",
            "--max-regression",
            "0",
        ],
        false,
    );
    after["title"] = json!("</script><script>example</script>");
    after["dump_id"] = json!("other");
    write("other.json", &after);
    engine(
        root,
        &["analyze", "other.json", "--dump", "a/frame.ram"],
        false,
    );
    engine(root, &["analyze", "other.json", "--out", "safe"], true);
    let html = fs::read_to_string(root.join("safe/report.html")).unwrap();
    assert!(!html.contains("</script><script>example"));
    assert!(html.contains("\\u003c/script>"));
}

#[test]
fn lan_template_uses_a_project_namespace_and_ships_its_loopback_replay() {
    let tmp = tempdir().unwrap();
    for (name, options, game) in [
        ("My Lobby", &[][..], "relay.my-lobby"),
        (
            "합주실",
            &["--audio", "spatial", "--render", "3d"][..],
            "relay.합주실",
        ),
    ] {
        let mut args = vec!["new", name, "--template", "lan"];
        args.extend_from_slice(options);
        let data = engine(tmp.path(), &args, true);
        assert_eq!(data["template"], "lan");
        assert_eq!(data["network"]["game"], game);
        assert_eq!(data["network"]["protocol"], 1);
        let dir = tmp.path().join(name);
        let manifest: toml::Value =
            toml::from_str(&fs::read_to_string(dir.join("Cargo.toml")).unwrap()).unwrap();
        let relay = &manifest["package"]["metadata"]["relay"];
        assert!(manifest["workspace"].is_table());
        assert_eq!(relay["network"].as_bool(), Some(true));
        assert_eq!(relay["only_2d"].as_bool(), Some(options.is_empty()));
        assert_eq!(relay["test_trace"].as_str(), Some("replays/rooms.json"));
        assert!(tmp.path().join(data["replay"].as_str().unwrap()).is_file());
        for path in ["README.md", "src/lib.rs"] {
            let source = fs::read_to_string(dir.join(path)).unwrap();
            assert!(source.contains(game) && !source.contains("relay.example"));
        }
        let main = fs::read_to_string(dir.join("src/main.rs")).unwrap();
        assert!(main.contains(&format!(
            "{}::create",
            data["package"].as_str().unwrap().replace('-', "_")
        )));
        engine(tmp.path(), &args, false);
    }
}
