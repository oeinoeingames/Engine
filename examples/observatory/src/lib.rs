//! Inspect an animated Blender export using just the public game SDK.
//! The same cooked data and game loop run on Metal, deko3d and virtual ticks.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;
use core::fmt::Write;
use engine::{
    animation::{Clip, Keyframe, Playback, Playhead},
    audio::{AudioControl, AudioRenderer, Mixer, Profile},
    diagnostics::{Detail, Zones},
    graphics::{alpha, rgb, text_width, Canvas, TextBuffer},
    host::{Action, Flow, Picture},
    model_asset::ModelAsset,
    runtime::{Game, Runtime, Tick},
    scene::{
        Animator, Camera, DirectionalLight, EngineScene, Mat4, PointLight, SceneBuilder, Vec3,
    },
    world::World,
};

const RATES: [u64; 4] = [400, 800, 1600, 3200];
const LABELS: [&str; 4] = ["0.5X", "1X", "2X", "4X"];
const KEY: [&str; 3] = ["STUDIO", "TWILIGHT", "ECLIPSE"];
const ASSET: &[u8] = include_bytes!("../assets/transit.rmodel");

pub struct Observatory {
    pub angle: i32,
    pub light: usize,
    pub speed: usize,
    pub hud: bool,
    pub clock: Playhead,
    pulse: Clip<f32>,
    asset: ModelAsset,
    player: Animator,
    root: Mat4,
    scene: SceneBuilder,
    frame: EngineScene,
    zones: Zones,
}
impl Observatory {
    pub fn flare(&self) -> f32 {
        self.asset
            .model
            .nodes()
            .iter()
            .enumerate()
            .find_map(|(node, _)| self.player.morph_weights(node).first().copied())
            .unwrap_or(0.)
    }
    pub fn clip_time(&self) -> f32 {
        self.player.position()
    }
    fn reset(&mut self) {
        self.angle = 24;
        self.speed = 1;
        self.light = 0;
        self.clock = Playhead::default();
        self.hud = true;
    }
}
pub fn create(headless: bool) -> (Runtime<Observatory>, AudioRenderer) {
    let asset = ModelAsset::decode(ASSET).expect("cooked Transit asset");
    let mut player = asset.model.instantiate();
    player.play("Transit").unwrap();
    let root = player.fit_pose(1.14);
    let capacity = if headless {
        0
    } else {
        asset.model.triangle_count() * 3
    };
    let mut game = Observatory {
        angle: 0,
        light: 0,
        speed: 0,
        hud: true,
        clock: Playhead::default(),
        pulse: Clip::new(
            [Keyframe::new(0.0, 28000), Keyframe::new(1.0, 40000)],
            Playback::Loop,
        )
        .unwrap(),
        asset,
        player,
        root,
        scene: SceneBuilder::with_capacity(capacity),
        frame: EngineScene::default(),
        zones: Zones::new(0),
    };
    game.reset();
    Runtime::new(
        game,
        World::default(),
        Mixer::new(Profile::Basic),
        (!headless).then(|| Canvas::scaled(640, 360, 2).unwrap()),
    )
}

impl Game for Observatory {
    fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
        let keys = t.buttons;
        if keys.pressed(Action::Back) {
            return Flow::Stop;
        }
        if keys.pressed(Action::ToggleStage) {
            self.hud = !self.hud
        }
        if keys.pressed(Action::ToggleWall) {
            self.light = (self.light + 1) % KEY.len()
        }
        if keys.pressed(Action::Lane1) {
            self.speed = self.speed.saturating_sub(1)
        }
        if keys.pressed(Action::Lane2) {
            self.speed = (self.speed + 1).min(RATES.len() - 1)
        }
        let turn = i32::from(keys.held(Action::Lane3)) - i32::from(keys.held(Action::Lane0));
        self.angle = (self.angle + turn * 2).rem_euclid(360);
        if keys.pressed(Action::Pause) {
            if self.clock.paused() {
                self.clock.resume()
            } else {
                self.clock.pause()
            }
        }
        if keys.pressed(Action::Confirm) {
            self.reset()
        } else {
            self.clock.advance(RATES[self.speed]);
        }
        // The authored loop spans exactly six seconds. Bound the integer cursor before
        // conversion to keep its phase stable across long sessions.
        let period = (self.player.duration() * 48_000. + 0.5) as u64;
        let time = (self.clock.time() % period) as f32 / 48_000.;
        let result = self
            .zones
            .measure("Transit / pose", || self.player.seek(time));
        if result.is_ok() {
            Flow::Present
        } else {
            Flow::Error
        }
    }
    fn zones(&mut self) -> Option<&mut Zones> {
        Some(&mut self.zones)
    }
    fn profile(&self, d: &mut Detail) {
        d.model_bytes = (self.asset.model.resident_bytes() + self.player.resident_bytes()) as u64;
        d.scene_bytes = self.scene.resident_bytes() as u64;
        d.view_bytes += d.model_bytes + d.scene_bytes.saturating_sub(d.vertex_bytes);
    }
    fn prepare_render(&mut self, _: &World, _: f32) {
        let camera = Camera {
            eye: Mat4::rotation(Vec3::Y, (self.angle as f32).to_radians())
                .transform_point(Vec3(0., 1.12, 4.13)),
            target: Vec3::ZERO,
            up: Vec3::Y,
            aspect: 16. / 9.,
            vertical_fov: 40f32.to_radians(),
            near: 0.08,
            far: 24.,
        };
        let (direction, color, intensity, ambient, clear) = match self.light {
            1 => (
                Vec3(0.9, 0.4, -0.6),
                Vec3(1., 0.46, 0.16),
                4.6,
                0.08,
                Vec3(0.043, 0.023, 0.057),
            ),
            2 => (
                Vec3(-0.6, -0.8, -0.7),
                Vec3(0.17, 0.43, 1.),
                5.0,
                0.04,
                Vec3(0.011, 0.017, 0.035),
            ),
            _ => (
                Vec3(-0.45, 0.85, 0.60),
                Vec3(1., 0.94, 0.86),
                3.6,
                0.36,
                Vec3(0.025, 0.039, 0.064),
            ),
        };
        let light = DirectionalLight {
            to_light: direction,
            color,
            intensity,
            shadow_center: Vec3::ZERO,
            shadow_radius: 1.7,
            shadow_size: if cfg!(target_os = "none") { 512 } else { 1024 },
        };
        self.scene.begin(camera, light, ambient, clear);
        if self.light != 0 {
            let pulse = self.pulse.at(self.clock.time()).smooth();
            self.scene.set_point_lights([
                PointLight {
                    position: [-1.7, 0.3, 0.5],
                    color: [0.1, 0.52, 1.0],
                    radius: 3.6,
                    intensity: 1.9 + pulse * 1.5,
                },
                PointLight {
                    position: [0.9, 0., 0.8],
                    color: [1., 0.4, 0.12],
                    radius: 2.8,
                    intensity: 0.65,
                },
            ]);
        }
        self.zones.measure("Transit / skin + submit", || {
            self.player.submit(&mut self.scene, self.root)
        });
        self.frame = self.scene.frame();
    }
    fn picture(&self) -> Picture<'_> {
        Picture {
            world: Some((&self.frame, self.scene.vertices())),
            surface: self.asset.maps.as_ref(),
            environment: if self.light == 2 {
                None
            } else {
                self.asset.environment.as_ref()
            },
            overlay: None,
            ..Default::default()
        }
    }
    fn draw(&self, _: &World, _: f32, canvas: &mut Canvas) {
        canvas.clear(0);
        if !self.hud {
            return;
        }
        let mint = rgb(0x85edda);
        let gold = rgb(0xffca75);
        let text = rgb(0xf7f3de);
        let sub = rgb(0x9eafc6);
        let rules = rgb(0x253444);
        let k = self.pulse.at(self.clock.time()).smooth();
        let pos = self.player.position();
        let mut label = TextBuffer::<64>::default();
        canvas.paint(|d| {
            // Tiny animated astrolabe mark, drawn by the same 2D API as a flat game.
            d.fill(23, 17, 1, 15, mint);
            d.fill(16, 24, 15, 1, mint);
            d.fill(21, 22, 5, 5, mint);
            d.fill(22, 23, 3, 3, rgb(0x102333));
            d.fill(28, 18, 2, 2, alpha(gold, (120. + k * 135.) as u8));
            d.text(39, 18, 2, "OBSERVATORY", text);
            d.text(40, 39, 1, "01  /  CELESTIAL MECHANICS", sub);
            d.text(530, 20, 1, "LIGHT", sub);
            d.text(530, 34, 1, KEY[self.light], mint);
            for j in 0..3 {
                d.fill(
                    530 + j * 20,
                    50,
                    16,
                    2,
                    if j == self.light as i32 { mint } else { rules },
                )
            }
            for i in 0..21 {
                let major = i % 5 == 0;
                let len = if major { 8 } else { 3 };
                let col = if major { sub } else { rules };
                d.fill(19, 84 + i * 9, len, 1, col);
                d.fill(621 - len, 84 + i * 9, len, 1, col);
            }
            d.text(39, 152, 1, "AZIMUTH", sub);
            let _ = write!(label, "{:03}", self.angle);
            d.text(39, 168, 2, &label, text);
            d.text(79, 168, 1, "DEG", mint);
            d.text(536, 152, 1, "RATE", sub);
            d.text(536, 168, 2, LABELS[self.speed], text);
            d.text(
                537,
                192,
                1,
                if self.clock.paused() {
                    "PAUSED"
                } else {
                    "PLAYING"
                },
                gold,
            );
            d.text(20, 285, 1, "TRANSIT", mint);
            label.clear();
            let _ = write!(label, "{:.2} / {:.2} S", pos, self.player.duration());
            d.text(530, 285, 1, &label, sub);
            let x = (600. * pos / self.player.duration()) as i32;
            d.fill(20, 303, 600, 2, rules);
            d.fill(20, 303, x, 2, mint);
            d.fill(19 + x, 300, 3, 8, text);
            for i in 0..7 {
                d.fill(20 + i * 100, 310, 1, 3, sub)
            }
            let controls = if cfg!(target_os = "none") {
                ["LEFT  A", "UP  X", "-", "ZL", "ZR", "+"]
            } else {
                ["D  K", "F  J", "SPACE", "W", "TAB", "ENTER"]
            };
            for (i, caption) in ["ORBIT", "RATE", "PAUSE", "LIGHT", "HUD", "RESET"]
                .iter()
                .enumerate()
            {
                let x = [20, 125, 225, 333, 430, 534][i];
                d.text(x, 333, 1, controls[i], gold);
                d.text(x + text_width(controls[i], 1) + 8, 333, 1, caption, sub);
            }
        });
    }
}
#[cfg(any(
    target_os = "macos",
    windows,
    target_family = "wasm",
    target_os = "none"
))]
pub fn run() -> Result<(), i32> {
    let (mut game, mut audio) = create(false);
    engine::host::run(
        &mut game,
        &mut audio,
        engine::host::Options {
            title: c"Observatory",
            ..Default::default()
        },
    )?;
    Ok(())
}
engine::switch_entry!(run);
