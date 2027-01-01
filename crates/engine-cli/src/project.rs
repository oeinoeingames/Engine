use crate::{import, Overrides, Template};
use anyhow::{anyhow, ensure, Context, Result};
use engine::assets::{encode, fingerprint, id, Asset, Kind, Pack};
use game::{Audio, Chart, Config, Render, StreamedProject};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Sources {
    background: Option<PathBuf>,
    music: Option<PathBuf>,
    model: Option<PathBuf>,
    albedo: Option<PathBuf>,
    normal: Option<PathBuf>,
    environment: Option<PathBuf>,
    environment_intensity: Option<f32>,
    environment_yaw_degrees: Option<f32>,
    environment_resolution: Option<u32>,
    /// Silent background animation, shipped beside the package rather than in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    video: Option<PathBuf>,
    /// Textures stored as lossless WebP in the package instead of raw RGBA.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    webp: Vec<WebpAsset>,
}
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
enum WebpAsset {
    Background,
    Albedo,
    Normal,
    Aux,
}
#[cfg(feature = "webp-tools")]
impl WebpAsset {
    fn name(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Aux => "aux",
        }
    }
}
/// Quality of the smaller mips made from a lossy WebP source.
#[cfg(feature = "webp-tools")]
const LOSSY_MIP_QUALITY: f32 = 90.;

/// Replace the listed textures with WebP wherever that is actually smaller.
/// A lossy source is stored as it is, and its mips are encoded lossy too.
#[cfg(feature = "webp-tools")]
fn store_webp(
    parts: &mut [Asset<'_>],
    names: &[WebpAsset],
    sources: &[(WebpAsset, PathBuf)],
) -> Result<Vec<(usize, Vec<u8>)>> {
    let mut encoded = Vec::new();
    for &name in names {
        let found: Vec<_> = (0..parts.len())
            .filter(|&i| parts[i].id == id(name.name()) && parts[i].kind == Kind::Texture)
            .collect();
        ensure!(
            !found.is_empty(),
            "assets.webp lists {:?}, but the project has no such texture",
            name.name()
        );
        let lossy = match sources.iter().find(|s| s.0.name() == name.name()) {
            Some((_, path)) => import::lossy_webp(path)?
                .map(|bytes| {
                    let size = image::ImageReader::new(std::io::Cursor::new(&bytes))
                        .with_guessed_format()?
                        .into_dimensions()?;
                    anyhow::Ok((size, bytes))
                })
                .transpose()?,
            None => None,
        };
        for i in found {
            let part = &parts[i];
            // WebP cannot describe images wider or taller than this.
            if part.width > 16383 || part.height > 16383 {
                continue;
            }
            let bytes = match &lossy {
                // Only an unscaled mip has the size of its source.
                Some((size, source)) if *size == (part.width, part.height) => source.clone(),
                Some(_) => encode_lossy(part)?,
                None => {
                    let mut bytes = Vec::new();
                    image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
                        .encode(
                            part.bytes,
                            part.width,
                            part.height,
                            image::ExtendedColorType::Rgba8,
                        )
                        .with_context(|| format!("encoding {} as WebP", name.name()))?;
                    bytes
                }
            };
            if bytes.len() < part.bytes.len() {
                encoded.push((i, bytes));
            }
        }
    }
    Ok(encoded)
}
#[cfg(feature = "webp-tools")]
fn encode_lossy(part: &Asset<'_>) -> Result<Vec<u8>> {
    let mut config = webp::WebPConfig::new().map_err(|_| anyhow!("libwebp version mismatch"))?;
    config.quality = LOSSY_MIP_QUALITY;
    // Keep color under transparent pixels: material maps put data in alpha.
    config.exact = 1;
    let memory = webp::Encoder::from_rgba(part.bytes, part.width, part.height)
        .encode_advanced(&config)
        .map_err(|e| anyhow!("WebP encoding failed: {e:?}"))?;
    Ok(memory.to_vec())
}
#[cfg(not(feature = "webp-tools"))]
fn store_webp(
    _: &mut [Asset<'_>],
    names: &[WebpAsset],
    _: &[(WebpAsset, PathBuf)],
) -> Result<Vec<(usize, Vec<u8>)>> {
    ensure!(names.is_empty(), "this build cannot write WebP textures");
    Ok(Vec::new())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    version: u32,
    title: String,
    render: Render,
    audio: Audio,
    chart: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    budget_mib: Option<u32>,
    #[serde(default)]
    offset_samples: i32,
    #[serde(default = "volume")]
    volume: f32,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    animation: Option<game::Animation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    display: Option<game::Display>,
    #[serde(default)]
    assets: Sources,
}
fn volume() -> f32 {
    0.75
}
fn config(p: &Project) -> Config {
    Config {
        version: p.version,
        title: p.title.clone(),
        render: p.render,
        audio: p.audio,
        budget_mib: p.budget_mib.unwrap_or(2048),
        adaptive_budget: p.budget_mib.is_none(),
        offset_samples: p.offset_samples,
        volume: p.volume,
        animation: p.animation.clone().unwrap_or_default(),
        display: p.display.clone().unwrap_or_default(),
    }
}
fn rust_template(dir: &Path, name: &str, o: &Overrides, template: Template) -> Result<Value> {
    ensure!(
        o.budget_mib.is_none() && o.offset_samples.is_none(),
        "configure the SDK memory cap and input calibration in the Rust game"
    );
    let title: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(
        !title.is_empty() && title.len() <= 120,
        "use a short game name with letters or digits"
    );
    let mut slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    slug = format!("game-{}", slug.trim_matches('-'));
    if slug == "game-" {
        slug.push_str(&format!("{:016x}", id(&title)));
    }
    let engine = crate::sdk_root()?.join("crates/engine");
    let lan = matches!(template, Template::Lan);
    let (cargo, lib, main, trace, guide) = if lan {
        (
            include_str!("../../../examples/lan-rooms/Cargo.toml"),
            include_str!("../../../examples/lan-rooms/src/lib.rs"),
            include_str!("../../../examples/lan-rooms/src/main.rs"),
            include_str!("../../../examples/lan-rooms/replays/rooms.json"),
            include_str!("../../../examples/lan-rooms/README.md"),
        )
    } else {
        (
            include_str!("../../../examples/signal-run/Cargo.toml"),
            include_str!("../../../examples/signal-run/src/lib.rs"),
            include_str!("../../../examples/signal-run/src/main.rs"),
            include_str!("../../../examples/signal-run/replays/basic.json"),
            include_str!("../../../examples/signal-run/README.md"),
        )
    };
    let mut manifest: toml::Value = toml::from_str(cargo)?;
    let package = manifest["package"]["name"]
        .as_str()
        .context("missing template package")?;
    let mut main = main.replace(
        &format!("{}::", package.replace('-', "_")),
        &format!("{}::", slug.replace('-', "_")),
    );
    let relay = &manifest["package"]["metadata"]["relay"];
    let replay = dir.join(
        relay["test_trace"]
            .as_str()
            .context("missing template replay")?,
    );
    let original_title = relay["title"].as_str().context("missing template title")?;
    let mut guide = guide.replace(&format!("# {original_title}"), &format!("# {title}"));
    let label = engine::graphics::fit_text(&title, 1, if lan { 128 } else { 140 });
    let mut lib = lib
        .replace(
            &original_title.to_ascii_uppercase(),
            &label.to_ascii_uppercase(),
        )
        .replace(original_title, &title);
    main = main.replace(original_title, &title);
    let mut result = json!({
        "passed":true, "template": if lan { "lan" } else { "rust" },
        "project":dir, "manifest":dir.join("Cargo.toml"), "package":slug, "replay":replay
    });
    if lan {
        // Use the human-readable title, including non-ASCII characters. All
        // clients generated from the same project must share a stable ID.
        let game = format!("relay.{}", title.replace(' ', "-").to_ascii_lowercase());
        engine::net::Protocol::new(&game, 1)?;
        lib = lib.replace("relay.example", &game);
        guide = guide.replace("relay.example", &game);
        result["network"] = json!({"game":game,"protocol":1});
    }
    let mut features = Vec::new();
    if o.render.as_deref() == Some("3d") {
        features.push(toml::Value::from("stage"));
    }
    if let Some(profile) = &o.audio {
        if profile != "basic" {
            features.push(toml::Value::from(profile.as_str()));
        }
    }
    manifest["features"]["default"] = toml::Value::Array(features);
    manifest["package"]["name"] = slug.clone().into();
    manifest["package"]["metadata"]["relay"]["title"] = title.clone().into();
    manifest["package"]["metadata"]["relay"]["only_2d"] =
        (o.render.as_deref() != Some("3d")).into();
    manifest["dependencies"]["engine"]["path"] =
        engine.to_str().context("engine path is not UTF-8")?.into();
    let path = manifest["dependencies"]["engine"]["path"].clone();
    manifest["target"][r#"cfg(not(target_os = "none"))"#]["dependencies"]["engine"]["path"] = path;
    let mut manifest = toml::to_string_pretty(&manifest)?;
    manifest.push_str("\n[workspace]\n\n[profile.release]\npanic = \"abort\"\n");
    fs::create_dir_all(dir.join("src"))?;
    fs::create_dir(dir.join("replays"))?;
    fs::write(dir.join("Cargo.toml"), manifest)?;
    fs::write(dir.join("src/lib.rs"), lib)?;
    fs::write(dir.join("src/main.rs"), main)?;
    fs::write(replay, trace)?;
    fs::write(dir.join("README.md"), guide)?;
    Ok(result)
}

pub fn new(dir: &Path, o: &Overrides, template: Template) -> Result<Value> {
    ensure!(
        !dir.exists(),
        "project destination already exists: {}",
        dir.display()
    );
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("project needs a UTF-8 directory name")?;
    if matches!(template, Template::Rust | Template::Lan) {
        return rust_template(dir, name, o, template);
    }
    let mut conf = Config {
        title: name.replace(['-', '_'], " "),
        ..Config::default()
    };
    o.apply(&mut conf)?;
    let p = Project {
        version: 1,
        title: conf.title,
        render: conf.render,
        audio: conf.audio,
        chart: "assets/chart.json".into(),
        budget_mib: o.budget_mib,
        volume: conf.volume,
        offset_samples: conf.offset_samples,
        display: None,
        animation: None,
        assets: Sources::default(),
    };
    fs::create_dir_all(dir.join("assets"))?;
    fs::create_dir(dir.join("replays"))?;
    fs::write(dir.join("engine.toml"), toml::to_string_pretty(&p)?)?;
    fs::write(
        dir.join(&p.chart),
        include_bytes!("../../../examples/night-relay/assets/chart.json"),
    )?;
    fs::write(
        dir.join("replays/perfect.json"),
        include_bytes!("../../../examples/night-relay/replays/perfect.json"),
    )?;
    fs::write(
        dir.join("replays/restart.json"),
        include_bytes!("../../../examples/night-relay/replays/restart.json"),
    )?;
    fs::write(dir.join("README.md"),"# Rhythm project\n\nRun `engine validate`, `engine test --headless` or `engine run` from this directory. Edit engine.toml and assets/chart.json. Times are 48 kHz sample frames. Regenerate test inputs with `engine autoplay --out replays/generated.json`.\n")?;
    Ok(json!({"passed":true,"project":dir,"manifest":dir.join("engine.toml")}))
}

/// The background video of a source project, or of this packaged application.
pub fn video(project: Option<&Path>, pak: Option<&Path>) -> Result<Option<PathBuf>> {
    if pak.is_some() {
        return Ok(None);
    }
    if project.is_none() {
        if let Some(pak) = embedded() {
            let file = pak.with_file_name("video.mp4");
            return Ok(file.is_file().then_some(file));
        }
    }
    let dir = project.unwrap_or(Path::new("."));
    let dir = match dir.canonicalize() {
        Ok(dir) if dir.join("engine.toml").is_file() => dir,
        _ => return Ok(None),
    };
    let file = dir.join("engine.toml");
    let p: Project =
        toml::from_str(&fs::read_to_string(&file)?).with_context(|| file.display().to_string())?;
    p.assets
        .video
        .map(|path| import::asset_path(&dir, &path))
        .transpose()
}

pub fn compile(dir: &Path, overrides: &Overrides, switch: bool) -> Result<Vec<u8>> {
    let root = dir
        .canonicalize()
        .with_context(|| format!("missing project {}", dir.display()))?;
    let file = root.join("engine.toml");
    let p: Project =
        toml::from_str(&fs::read_to_string(&file).with_context(|| file.display().to_string())?)
            .with_context(|| file.display().to_string())?;
    let mut config = config(&p);
    overrides.apply(&mut config)?;
    if switch && config.adaptive_budget {
        config.adaptive_budget = false;
        config.budget_mib = 2048;
    }
    let chart_path = import::asset_path(&root, &p.chart)?;
    let chart: Chart = serde_json::from_slice(&fs::read(&chart_path)?)
        .with_context(|| chart_path.display().to_string())?;
    chart
        .validate()
        .map_err(|e| anyhow!("{}: {e}", chart_path.display()))?;
    let cfg = serde_json::to_vec(&config)?;
    let chart = serde_json::to_vec(&chart)?;
    let mut parts = vec![
        Asset::data("config", Kind::Json, &cfg),
        Asset::data("chart", Kind::Json, &chart),
    ];
    let mut sources = Vec::new();
    for (name, path) in [
        (WebpAsset::Background, &p.assets.background),
        (WebpAsset::Albedo, &p.assets.albedo),
        (WebpAsset::Normal, &p.assets.normal),
    ] {
        if let Some(path) = path {
            sources.push((name, import::asset_path(&root, path)?));
        }
    }
    let mut levels = Vec::new();
    if let Some(path) = p.assets.background {
        let (mut w, mut h, mut bytes) =
            import::read_image(&import::asset_path(&root, &path)?).context("background image")?;
        if switch {
            while w > 1280 || h > 720 {
                (w, h, bytes) = import::mip(w, h, &bytes);
            }
        }
        levels.push((w, h, bytes));
        while w > 320 || h > 180 {
            let next = import::mip(w, h, &levels.last().unwrap().2);
            (w, h) = (next.0, next.1);
            levels.push(next);
        }
        for (level, (w, h, b)) in levels.iter().enumerate() {
            parts.push(Asset {
                id: id("background"),
                kind: Kind::Texture,
                width: *w,
                height: *h,
                level: level as u32,
                bytes: b,
            });
        }
    }
    let mut surfaces = Vec::new();
    if p.assets.albedo.is_some() || p.assets.normal.is_some() {
        let png = |path: &Path| import::read_image(&import::asset_path(&root, path)?);
        let color = p
            .assets
            .albedo
            .as_deref()
            .map(png)
            .transpose()
            .context("albedo image")?;
        let normal = p
            .assets
            .normal
            .as_deref()
            .map(png)
            .transpose()
            .context("normal image")?;
        let &(mut w, mut h, _) = color.as_ref().or(normal.as_ref()).unwrap();
        if let Some((nw, nh, _)) = &normal {
            ensure!(
                (w, h) == (*nw, *nh),
                "albedo and normal image dimensions must match"
            );
        }
        let mut color = color.map_or_else(|| vec![255; w as usize * h as usize * 4], |v| v.2);
        let mut normal = normal.map_or_else(
            || [128u8, 128, 255, 255].repeat(w as usize * h as usize),
            |v| v.2,
        );
        let limit = if switch { 1024 } else { 2048 };
        loop {
            let largest = w.max(h);
            if largest <= 128 {
                surfaces.push((w, h, color, normal));
                break;
            }
            let (nw, nh, tc) = import::surface_mip(w, h, &color, false);
            let (_, _, tn) = import::surface_mip(w, h, &normal, true);
            if largest <= limit {
                surfaces.push((w, h, color, normal));
            }
            (w, h, color, normal) = (nw, nh, tc, tn);
        }
        for (level, (w, h, c, n)) in surfaces.iter().enumerate() {
            for (name, bytes) in [("albedo", c), ("normal", n)] {
                parts.push(Asset {
                    id: id(name),
                    kind: Kind::Texture,
                    width: *w,
                    height: *h,
                    level: level as u32,
                    bytes,
                });
            }
        }
    }
    let pcm;
    let sums: Vec<u8>;
    if let Some(path) = p.assets.music {
        pcm = import::wav(&import::asset_path(&root, &path)?).context("music WAV")?;
        sums = pcm
            .chunks(game::PCM_BLOCK_BYTES)
            .flat_map(|b| fingerprint(b).to_le_bytes())
            .collect();
        parts.push(Asset::data("music", Kind::Music, &pcm));
        parts.push(Asset::data("music-blocks", Kind::Data, &sums));
    }
    let env_configured = p.assets.environment_resolution.is_some()
        || p.assets.environment_yaw_degrees.is_some()
        || p.assets.environment_intensity.is_some();
    ensure!(
        p.assets.environment.is_some() || !env_configured,
        "environment settings require assets.environment"
    );
    ensure!(
        p.assets.model.is_some() || p.animation.is_none(),
        "[animation] requires assets.model"
    );
    #[cfg(not(feature = "3d"))]
    ensure!(
        p.assets.model.is_none() && p.assets.environment.is_none(),
        "rebuild with the 3d feature to import a model or environment"
    );
    #[cfg(feature = "3d")]
    let (mesh, info, atlas);
    #[cfg(feature = "3d")]
    if let Some(path) = p.assets.model {
        let model = crate::model_source::load(
            &root,
            &import::asset_path(&root, &path)?,
            if switch { 1024 } else { 2048 },
        )?;
        let (data, maps, warnings) = model.cook(!surfaces.is_empty())?;
        for message in &warnings {
            eprintln!("model warning — {message}");
        }
        info = serde_json::to_vec(&crate::model_source::describe(
            &data,
            maps.as_ref(),
            &warnings,
        ))?;
        mesh = data.encode().map_err(anyhow::Error::msg)?;
        parts.push(Asset::data("model", Kind::Mesh, &mesh));
        parts.push(Asset::data("model-info", Kind::Json, &info));
        atlas = maps;
        if let Some(a) = &atlas {
            // Atlas tiles carry individual gutters. Downscaling the whole image
            // can mix unrelated tiles, so the cooker fits tiles independently.
            for (name, bytes) in [("albedo", &a.color), ("normal", &a.normal), ("aux", &a.aux)] {
                parts.push(Asset {
                    id: id(name),
                    kind: Kind::Texture,
                    width: a.width,
                    height: a.height,
                    level: 0,
                    bytes,
                });
            }
        }
    }
    #[cfg(feature = "3d")]
    let environment;
    #[cfg(feature = "3d")]
    if let Some(path) = p.assets.environment {
        let resolution = p.assets.environment_resolution.unwrap_or(128);
        ensure!(
            (32..=1024).contains(&resolution) && resolution.is_power_of_two(),
            "invalid environment_resolution"
        );
        environment = crate::environment::load(
            &import::asset_path(&root, &path)?,
            if switch {
                resolution.min(256)
            } else {
                resolution
            },
            p.assets.environment_intensity.unwrap_or(1.),
            p.assets.environment_yaw_degrees.unwrap_or(0.),
        )?
        .encode();
        parts.push(Asset::data("environment", Kind::Data, &environment));
    }
    let webp = store_webp(&mut parts, &p.assets.webp, &sources)?;
    for (i, bytes) in &webp {
        parts[*i].kind = Kind::TextureWebp;
        parts[*i].bytes = bytes;
    }
    let data = encode(&mut parts).map_err(|e| anyhow!("pack encoding failed: {e:?}"))?;
    Ok(data)
}
pub fn stream<'a>(data: &'a [u8], overrides: &Overrides) -> Result<StreamedProject<&'a [u8]>> {
    let limit = overrides
        .budget_mib
        .map_or(usize::MAX, |n| n as usize * engine::memory::MIB);
    StreamedProject::open(data, data.len(), limit).map_err(anyhow::Error::msg)
}
pub fn validate(data: &[u8], overrides: &Overrides) -> Result<Value> {
    let mut project = stream(data, overrides)?;
    let mip = project.loaded_mip();
    let surface_mip = project.surface_mip();
    let mut content = project.content().map_err(anyhow::Error::msg)?;
    overrides.apply(&mut content.config)?;
    content.validate().map_err(anyhow::Error::msg)?;
    let pack = Pack::open(data).map_err(|e| anyhow!("invalid package: {e:?}"))?;
    let model_info = pack
        .get("model-info", 0)
        .map(|(_, bytes)| serde_json::from_slice::<Value>(bytes))
        .transpose()?;
    let entries:Vec<_>=pack.directory().entries().iter().map(|e|{
        let name=["config","chart","music","music-blocks","model","background","albedo","normal","aux","environment","model-info"].into_iter().find(|s|id(s)==e.id);
        json!({"name":name,"id":format!("{:016x}",e.id),"kind":format!("{:?}",e.kind),"size":e.size,"level":e.level,"width":e.width,"height":e.height})
    }).collect();
    Ok(
        json!({"passed":true,"version":1,"title":content.config.title,"audio":content.config.audio,"render":content.config.render,
        "budget_mib":content.config.budget_mib,"adaptive_budget":content.config.adaptive_budget,"working_set_estimate":content.required_bytes(),"pack_bytes":data.len(),"loaded_mip":mip,"surface_mip":surface_mip,
        "model":model_info,"animation":content.config.animation,"display":content.config.display,"fingerprint":format!("{:016x}",fingerprint(data)),"assets":entries,"chart_id":content.chart_id(),"notes":content.chart.notes.len(),"samples":content.chart.duration}),
    )
}
pub fn embedded() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(windows)]
    let pak = exe.parent()?.join("game.pak");
    #[cfg(not(windows))]
    let pak = exe.parent()?.parent()?.join("Resources/game.pak");
    pak.is_file().then_some(pak)
}
pub fn load(
    project: Option<&Path>,
    pak: Option<&Path>,
    overrides: &Overrides,
    switch: bool,
) -> Result<Vec<u8>> {
    if let Some(file) =
        pak.map(Path::to_owned)
            .or_else(|| if project.is_none() { embedded() } else { None })
    {
        let mut data = fs::read(&file).with_context(|| file.display().to_string())?;
        let pack = Pack::open(&data).map_err(|e| anyhow!("invalid package: {e:?}"))?;
        let (entry, previous) = pack.get("config", 0).context("missing config")?;
        ensure!(entry.kind == Kind::Json, "invalid config kind");
        let mut config: Config = serde_json::from_slice(previous).context("invalid config")?;
        overrides.apply(&mut config)?;
        if switch && config.adaptive_budget {
            config.adaptive_budget = false;
            config.budget_mib = 2048;
        }
        let config = serde_json::to_vec(&config)?;
        if previous != config {
            let mut parts: Vec<_> = pack
                .directory()
                .entries()
                .iter()
                .map(|entry| Asset {
                    id: entry.id,
                    kind: entry.kind,
                    level: entry.level,
                    width: entry.width,
                    height: entry.height,
                    bytes: if entry.id == id("config") {
                        &config
                    } else {
                        &data[entry.offset..entry.offset + entry.size]
                    },
                })
                .collect();
            data = encode(&mut parts).map_err(|e| anyhow!("repack failure: {e:?}"))?;
        }
        return Ok(data);
    }
    let example;
    let dir = match project {
        Some(dir) => dir,
        None if Path::new("engine.toml").is_file() => Path::new("."),
        None => {
            example = crate::sdk_root()?.join("examples/night-relay");
            &example
        }
    };
    compile(dir, overrides, switch)
}
