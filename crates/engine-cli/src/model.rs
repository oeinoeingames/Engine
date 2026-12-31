//! Inspect a Blender export independently of a game. Preview uses the same
//! serialized model, animation player and material maps as a packaged game.
use crate::{display, environment, import, model_source, parent};
use anyhow::{ensure, Context, Result};
use clap::Args;
use engine::{
    assets::{encode, id, Asset, Kind, Pack},
    host::{Action, Application, Flow, Input, Picture},
    model_asset::ModelAsset,
    scene::{
        Animator, Camera, DebugSettings, DirectionalLight, EngineScene, Mat4, ReferenceRenderer,
        SceneBuilder, Vec3,
    },
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub(crate) struct Arguments {
    /// GLB, glTF, OBJ with MTL, or a cooked .rmodel.
    source: PathBuf,
    /// Allowed directory for relative textures (defaults to the model's directory).
    #[arg(long)]
    root: Option<PathBuf>,
    /// Write one self-contained cooked model with textures and clips.
    #[arg(long, value_name = "FILE.rmodel")]
    out: Option<PathBuf>,
    /// Use the smaller Switch texture limit.
    #[arg(long, value_parser = ["macos", "windows", "switch"], default_value = crate::DESKTOP_TARGET)]
    target: String,
    /// Equirectangular HDR, EXR, JPEG or PNG lighting image.
    #[arg(long)]
    environment: Option<PathBuf>,
    #[arg(long, default_value_t = 1.)]
    intensity: f32,
    #[arg(long, default_value_t = 0., allow_hyphen_values = true)]
    yaw: f32,
    #[arg(long)]
    clip: Option<String>,
    #[arg(long, default_value_t = 0., allow_hyphen_values = true)]
    time: f32,
    #[arg(long, default_value_t = 1., allow_hyphen_values = true)]
    speed: f32,
    #[arg(long,default_value="loop",value_parser=["once","loop","ping_pong"])]
    repeat: String,
    /// Camera angle in degrees.
    #[arg(long, default_value_t = 24., allow_hyphen_values = true)]
    angle: f32,
    #[arg(long, default_value_t = 15., allow_hyphen_values = true)]
    elevation: f32,
    /// Write a preview PNG.
    #[arg(long)]
    capture: Option<PathBuf>,
    /// Interactive model preview. D/K orbit, F/J cycle clips, space pauses.
    #[arg(long,conflicts_with_all=["offscreen","capture","hdr_capture"])]
    play: bool,
    #[arg(long)]
    offscreen: bool,
    #[arg(long)]
    frames: Option<u32>,
    #[command(flatten)]
    display: display::Settings,
}
pub(crate) fn run(mut args: Arguments) -> Result<Value> {
    let path = args.source.canonicalize().context("missing model")?;
    ensure!(
        args.angle.is_finite()
            && (-89.0..=89.0).contains(&args.elevation)
            && args.time.is_finite()
            && args.speed.is_finite(),
        "invalid camera or playback settings"
    );
    ensure!(
        args.frames != Some(0) && (args.play || args.offscreen || args.frames.is_none()),
        "--frames requires --play or --offscreen and a positive count"
    );
    let software = !(args.play || args.offscreen);
    args.display.resolve(&Default::default(), software)?;
    if let Some(capture) = &args.capture {
        ensure!(
            capture
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png")),
            "preview must be a PNG"
        );
        parent(capture)?;
    }
    let cooked = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("rmodel"));
    let bytes = if cooked {
        ensure!(
            args.environment.is_none(),
            "supply environment when cooking the source model"
        );
        ensure!(
            path.metadata()?.len() <= 192 << 20,
            "model package exceeds limit"
        );
        fs::read(&path)?
    } else {
        let root = args
            .root
            .as_deref()
            .unwrap_or_else(|| path.parent().unwrap())
            .canonicalize()?;
        let limit = if args.target == "switch" { 1024 } else { 2048 };
        let environment = args
            .environment
            .as_deref()
            .map(|file| {
                environment::load(file, 128, args.intensity, args.yaw).map(|env| env.encode())
            })
            .transpose()?;
        cook(&root, &path, limit, environment.as_deref())?
    };
    let asset = ModelAsset::decode(&bytes).map_err(anyhow::Error::msg)?;
    let pack = Pack::open(&bytes).map_err(|_| anyhow::anyhow!("invalid model package"))?;
    let info = pack
        .get("model-info", 0)
        .map(|(_, b)| serde_json::from_slice::<Value>(b))
        .transpose()?;
    let mut player = asset.model.instantiate();
    player.set_speed(args.speed).map_err(anyhow::Error::msg)?;
    use engine::scene::Repeat;
    player.set_repeat(match args.repeat.as_str() {
        "once" => Repeat::Once,
        "ping_pong" => Repeat::PingPong,
        _ => Repeat::Loop,
    });
    if let Some(name) = &args.clip {
        player.play(name).map_err(anyhow::Error::msg)?;
    } else if !asset.model.clips().is_empty() {
        player.play_index(0).map_err(anyhow::Error::msg)?;
    }
    player.seek(args.time).map_err(anyhow::Error::msg)?;
    // The camera orbits at distance 4.4 with a 40-degree vertical field.
    // Leave a margin inside the inscribed radius 4.4 * sin(20 degrees).
    let root = player.fit_pose(1.25);
    let mut preview = Preview {
        builder: SceneBuilder::with_capacity(asset.model.triangle_count() * 3),
        frame: EngineScene::default(),
        player,
        asset,
        root,
        angle: args.angle.to_radians(),
        elevation: args.elevation.to_radians(),
        last: None,
    };
    let mut display = Value::Null;
    if software {
        preview.draw();
        if let Some(png) = &args.capture {
            let mut renderer = ReferenceRenderer::default();
            let pixels = renderer
                .render_debug(
                    &preview.frame,
                    preview.builder.vertices(),
                    960,
                    720,
                    DebugSettings {
                        maps: preview.asset.maps.as_ref(),
                        environment: preview.asset.environment.as_ref(),
                        view: args.display.debug(),
                        exposure_ev: args.display.ev(),
                    },
                )
                .map_err(|e| anyhow::anyhow!("render failed ({e:?})"))?;
            import::write_png(png, 960, 720, pixels)?;
        }
    } else {
        #[cfg(all(feature = "host", any(target_os = "macos", windows)))]
        {
            let paths = display::Paths::new(args.capture.as_deref(), &args.display)?;
            let options = engine::host::Options {
                title: c"Relay Model Viewer",
                width: 960,
                height: 720,
                offscreen: args.offscreen,
                max_frames: args.frames.unwrap_or(if args.play { 0 } else { 1 }),
                ..paths.options(&args.display)
            };
            use engine::audio::{Mixer, Profile};
            let (_control, mut audio) = Mixer::new(Profile::Basic).split();
            let stats = engine::host::run(&mut preview, &mut audio, options)
                .map_err(|n| anyhow::anyhow!("native model viewer failed ({n})"))?;
            display = display::Paths::stats(&stats);
        }
        #[cfg(not(all(feature = "host", any(target_os = "macos", windows))))]
        anyhow::bail!("use --capture for a headless preview on this host");
    }
    if let Some(out) = &args.out {
        ensure!(
            out.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("rmodel")),
            "expected a .rmodel file"
        );
        ensure!(
            !out.exists() || out.canonicalize()? != path,
            "source and output must differ"
        );
        parent(out)?;
        engine::storage::replace_file(out, &bytes)?;
    }
    let p = &preview.player;
    Ok(
        json!({"passed":true,"model":info,"source":path,"output":args.out,"bytes":bytes.len(),
        "resident_bytes":preview.asset.resident_bytes()+p.resident_bytes(),"display":display,
        "active_clip":p.clip_index().map(|i|&p.model().clips()[i].name),"time":p.position(),"capture":args.capture,
        "view":args.display.view,"submitted_triangles":preview.frame.vertex_count/3,"hdr_capture":args.display.hdr_capture}),
    )
}
pub(crate) fn cook(
    root: &Path,
    path: &Path,
    limit: u32,
    environment: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let model = model_source::load(root, path, limit)?;
    let (data, atlas, warnings) = model.cook(false)?;
    let info = serde_json::to_vec(&model_source::describe(&data, atlas.as_ref(), &warnings))?;
    let mesh = data.encode().map_err(anyhow::Error::msg)?;
    let mut parts = vec![
        Asset::data("model", Kind::Mesh, &mesh),
        Asset::data("model-info", Kind::Json, &info),
    ];
    if let Some(a) = &atlas {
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
    if let Some(bytes) = environment {
        parts.push(Asset::data("environment", Kind::Data, bytes));
    }
    encode(&mut parts).map_err(|e| anyhow::anyhow!("model packaging failed ({e:?})"))
}

struct Preview {
    builder: SceneBuilder,
    frame: EngineScene,
    asset: ModelAsset,
    player: Animator,
    root: Mat4,
    angle: f32,
    elevation: f32,
    last: Option<u64>,
}
impl Preview {
    fn draw(&mut self) {
        let (s, c) = self.angle.sin_cos();
        let (pitch, r) = self.elevation.sin_cos();
        let camera = Camera {
            eye: Vec3(s * r, pitch, c * r) * 4.4,
            target: Vec3::ZERO,
            up: Vec3::Y,
            aspect: 4. / 3.,
            vertical_fov: 40f32.to_radians(),
            near: 0.05,
            far: 100.,
        };
        let light = DirectionalLight {
            to_light: Vec3(-0.45, 0.85, 0.6),
            color: Vec3(1., 0.94, 0.86),
            intensity: 3.6,
            shadow_center: Vec3::ZERO,
            shadow_radius: 2.5,
            shadow_size: 1024,
        };
        self.builder
            .begin(camera, light, 0.36, Vec3(0.024, 0.033, 0.052));
        self.player.submit(&mut self.builder, self.root);
        self.frame = self.builder.frame();
    }
}
impl Application for Preview {
    fn update(&mut self, now: u64, events: &[Input]) -> Flow {
        let dt = now.saturating_sub(self.last.replace(now).unwrap_or(now)) as f32 * 1e-9;
        for event in events.iter().filter(|e| e.pressed != 0) {
            match event.action() {
                Some(Action::Quit | Action::Back) => return Flow::Stop,
                Some(Action::Pause) => {
                    if self.player.playing() {
                        self.player.pause()
                    } else {
                        self.player.resume()
                    }
                }
                Some(Action::Lane0) => self.angle -= 0.25,
                Some(Action::Lane3) => self.angle += 0.25,
                Some(action @ (Action::Lane1 | Action::Lane2)) => {
                    let n = self.asset.model.clips().len();
                    if n > 0 {
                        let idx = (self.player.clip_index().unwrap_or(0)
                            + if action == Action::Lane1 { n - 1 } else { 1 })
                            % n;
                        let _ = self.player.cross_fade(idx, 0.24);
                    }
                }
                Some(Action::Confirm) => {
                    let _ = self.player.seek(0.);
                }
                _ => {}
            }
        }
        if self.player.update(dt.min(0.1)).is_err() {
            return Flow::Error;
        }
        self.draw();
        Flow::Present
    }
    fn picture(&self) -> Picture<'_> {
        Picture {
            quads: None,
            overlay: None,
            world: Some((&self.frame, self.builder.vertices())),
            surface: self.asset.maps.as_ref(),
            environment: self.asset.environment.as_ref(),
            ..Default::default()
        }
    }
}
