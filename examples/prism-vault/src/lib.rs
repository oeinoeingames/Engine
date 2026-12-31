//! A first-person exploration game built with the public Relay SDK.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;

mod bindings;
mod content;
#[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
mod native;
#[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
pub use native::run_native;
mod view;

use bindings::*;
use content::{Vault, FILTER};
use core::cell::Cell;
use engine::{
    actions::{ActionChange, ActionId, ActionMapper, FULL_SCALE},
    audio::{AudioControl, AudioRenderer, Bus, ClipId, Mixer, Profile},
    diagnostics::{Detail, Zones},
    graphics::Canvas,
    host::{Action, Flow, Picture, UiInput},
    menus::{Command, Menu, MenuInput, Screen},
    progress::{self, LoadStatus},
    runtime::{Game, Runtime, Tick},
    scene::{
        Aabb, CharacterController, EngineScene, OrbitCamera, PhysicsBody, Repeat, SceneBuilder,
        TriggerPhase, TriggerTracker, Vec3,
    },
    storage::Storage,
    world::World,
};
use serde::{Deserialize, Serialize};

const STEP: f32 = 1.0 / 60.0;
const EYE: Vec3 = Vec3(0., 0.82, 0.);
const GATE_OPEN_TICKS: u32 = 72;
const CHECKPOINT_SCHEMA: u32 = 1;
const STORAGE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    scene: alloc::string::String,
    aligned: u8,
    center: [f32; 3],
    yaw: f32,
    pitch: f32,
}

impl Checkpoint {
    fn valid(&self, vault: &Vault) -> bool {
        let location: Vec3 = self.center.into();
        self.scene == vault.id
            && (1..=3).contains(&self.aligned)
            && location.is_finite()
            && Aabb::new(Vec3(-6., 0.7, -7.), Vec3(6., 0.75, 7.)).contains(location)
            && self.yaw.is_finite()
            && self.pitch.is_finite()
            && self.pitch.abs() <= 1.05
    }
}

#[derive(Clone, Copy)]
enum Notice {
    Saved,
    Restored,
    WrongOrder,
    SaveFailed,
    Opening,
}

struct Sounds {
    align: ClipId,
    gate: ClipId,
    blocked: ClipId,
    ambience: ClipId,
}

impl Sounds {
    fn new(mixer: &mut Mixer) -> Self {
        let sound = |mixer: &mut Mixer, frames, shape: fn(f32) -> f32| {
            let pcm = (0..frames)
                .flat_map(|sample| {
                    let value = shape(sample as f32 / 48_000.);
                    [value, value]
                })
                .collect();
            mixer.add_clip(pcm).expect("vault sound")
        };
        fn wave(hz: f32, time: f32) -> f32 {
            libm::sinf(core::f32::consts::TAU * hz * time)
        }
        let align = sound(mixer, 24_000, |t| {
            let pulse = (t * 140.).min(1.) * libm::expf(-t * 9.) * (1. - t * 2.);
            (wave(620., t) + wave(1033., t) * 0.29) * pulse * 0.18
        });
        let gate = sound(mixer, 57_600, |t| {
            (wave(51., t) * 0.73 + wave(106., t) * 0.27) * wave(0.4166667, t).abs() * 0.22
        });
        let blocked = sound(mixer, 7_200, |t| {
            wave(97., t) * (t * 220.).min(1.) * (1. - t / 0.15) * 0.15
        });
        let ambience = sound(mixer, 192_000, |t| {
            let swell = 0.5 - wave(0.25, t + 1.0) * 0.5;
            (wave(49.25, t) + wave(82.75, t) * 0.36 + wave(113.25, t) * 0.13) * swell * 0.065
        });
        Self {
            align,
            gate,
            blocked,
            ambience,
        }
    }
}

pub struct PrismVault {
    vault: Vault,
    mapper: ActionMapper,
    menu: Menu,
    storage: Storage,
    checkpoint: Option<Checkpoint>,
    settings_status: LoadStatus,
    checkpoint_status: LoadStatus,
    storage_ok: bool,
    persistent_store: bool,
    sounds: Sounds,
    controls_live: bool,
    resize: (i32, i32),
    menu_overlay_dirty: Cell<bool>,
    body: PhysicsBody,
    camera: OrbitCamera,
    triggers: TriggerTracker,
    aligned: u8,
    gate_ticks: u32,
    play_ticks: u32,
    notice: Option<(Notice, u32)>,
    scene: SceneBuilder,
    frame: EngineScene,
    zones: Zones,
    #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
    native_replay: Option<native::Replay>,
}

impl PrismVault {
    fn switch_progress(&mut self, checkpoint: Option<Checkpoint>) {
        let (center, yaw, pitch, aligned) = checkpoint
            .as_ref()
            .map_or((self.vault.spawn, 0., -0.04, 0), |saved| {
                (saved.center.into(), saved.yaw, saved.pitch, saved.aligned)
            });
        self.body.center = center;
        self.body.velocity = Vec3::ZERO;
        self.camera.yaw = yaw;
        self.camera.pitch = pitch;
        self.aligned = aligned;
        self.play_ticks = 0;
        self.triggers = TriggerTracker::default();
        self.notice = checkpoint.as_ref().map(|_| (Notice::Restored, 180));
        for (index, receiver) in self.vault.receivers.iter_mut().enumerate() {
            let animation = &mut receiver.display.animation;
            let name = if index < usize::from(aligned) {
                "Aligned"
            } else {
                "Idle"
            };
            animation.play(name).expect("receiver animation");
        }
        self.gate_ticks = if aligned == 3 { GATE_OPEN_TICKS } else { 0 };
        self.vault
            .gate
            .animation
            .play("Open")
            .expect("iris animation");
        self.vault.gate.animation.set_repeat(Repeat::Once);
        self.seek_gate();
        self.update_gate_collider();
    }

    fn update_gate_collider(&mut self) {
        let bounds = if self.gate_ticks >= GATE_OPEN_TICKS {
            Aabb::new(Vec3(0., 5., 0.), Vec3(0., 5., 0.))
        } else {
            self.vault.gate_bounds
        };
        self.vault
            .physics
            .set_collider(self.vault.gate_collider, bounds);
    }

    fn seek_gate(&mut self) {
        let anim = &mut self.vault.gate.animation;
        let seconds = anim.duration() * self.gate_ticks as f32 / GATE_OPEN_TICKS as f32;
        anim.seek(seconds).expect("iris pose");
    }

    fn save(&mut self) {
        let checkpoint = Checkpoint {
            scene: self.vault.id.clone(),
            aligned: self.aligned,
            center: self.body.center.to_array(),
            yaw: self.camera.yaw,
            pitch: self.camera.pitch,
        };
        let result = progress::save_checkpoint(&mut self.storage, CHECKPOINT_SCHEMA, &checkpoint);
        self.storage_ok = self.persistent_store && result.is_ok();
        self.checkpoint = Some(checkpoint);
    }

    fn menu_input(&mut self, time: Tick<'_>, audio: &mut AudioControl) {
        let can_continue = self.checkpoint.is_some();
        let command = if self.menu.is_capturing() {
            if !time.physical.is_empty() {
                self.menu_overlay_dirty.set(true);
            }
            time.physical
                .iter()
                .find_map(|&event| {
                    let command = self.menu.capture(event, &self.mapper);
                    (command != Command::None || !self.menu.is_capturing()).then_some(command)
                })
                .unwrap_or(Command::None)
        } else {
            let direction = |action| {
                self.mapper
                    .changes()
                    .iter()
                    .rev()
                    .find(|change| change.action == action && change.value != 0)
                    .map_or_else(|| self.mapper.value(action), |change| change.value)
            };
            let mapped = if self.mapper.pressed(PAUSE) {
                Some(MenuInput::Pause)
            } else if self.mapper.pressed(BACK) {
                Some(MenuInput::Back)
            } else if self.mapper.pressed(CONFIRM) {
                Some(MenuInput::Confirm)
            } else if self.mapper.pressed(SELECT) {
                Some(if direction(SELECT) < 0 {
                    MenuInput::Up
                } else {
                    MenuInput::Down
                })
            } else if self.mapper.pressed(ADJUST) {
                Some(if direction(ADJUST) < 0 {
                    MenuInput::Left
                } else {
                    MenuInput::Right
                })
            } else {
                None
            };
            mapped.map_or(Command::None, |input| {
                self.menu_overlay_dirty.set(true);
                self.menu.handle(input, can_continue)
            })
        };

        match command {
            Command::Start | Command::Retry => {
                self.storage_ok =
                    progress::clear_checkpoint(&mut self.storage).is_ok() && self.persistent_store;
                self.checkpoint = None;
                self.switch_progress(None);
            }
            Command::Continue => self.switch_progress(self.checkpoint.clone()),
            Command::SettingsChanged => {
                self.menu.apply_audio(audio);
                let bindings = self
                    .mapper
                    .apply_unique_overrides(&self.menu.settings.rebindings);
                self.storage_ok = self.persistent_store
                    && bindings.is_ok()
                    && progress::save_settings(&mut self.storage, &self.menu.settings).is_ok();
            }
            Command::None | Command::Title => {}
        }
    }

    fn direction(&self) -> Vec3 {
        self.camera.movement(0., 1.)
    }

    fn focused_receiver(&self) -> Option<usize> {
        let direction = self.direction() * libm::cosf(self.camera.pitch)
            + Vec3::Y * libm::sinf(self.camera.pitch);
        let eye = self.body.center + EYE;
        self.vault
            .receivers
            .iter()
            .enumerate()
            .filter_map(|(index, receiver)| {
                let delta = receiver.origin - self.body.center;
                let horizontal = Vec3(delta.0, 0., delta.2);
                let distance = horizontal.length();
                let target = receiver.origin + Vec3(0., 0.58, 0.);
                let sightline = target - eye;
                if distance > 2.12 || direction.dot(sightline) < sightline.length() * 0.55 {
                    return None;
                }
                let visible = self
                    .vault
                    .physics
                    .raycast_filtered(eye, target, FILTER)
                    .is_none_or(|hit| hit.collider == Some(receiver.collider));
                visible.then_some((index, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|item| item.0)
    }

    fn walk(&mut self, time: Tick<'_>, audio: &mut AudioControl) {
        let value = |action: ActionId| f32::from(self.mapper.value(action)) / f32::from(FULL_SCALE);
        let turn = value(TURN) * 0.04 + f32::from(self.mapper.value(MOUSE_X)) * 0.003;
        let tilt = value(LOOK) * 0.023 - f32::from(self.mapper.value(MOUSE_Y)) * 0.003;
        self.camera.yaw = (self.camera.yaw - turn) % core::f32::consts::TAU;
        self.camera.pitch = (self.camera.pitch + tilt).clamp(-1.05, 1.05);
        let move_direction = self.camera.movement(value(STRAFE), value(MOVE));
        CharacterController {
            filter: FILTER,
            speed: 3.6,
        }
        .step(&self.vault.physics, &mut self.body, move_direction, STEP);

        if self.mapper.pressed(INTERACT) {
            if let Some(index) = self.focused_receiver() {
                if index == usize::from(self.aligned) {
                    self.aligned += 1;
                    self.vault.receivers[index]
                        .display
                        .animation
                        .play("Aligned")
                        .expect("aligned animation");
                    self.save();
                    let notice = if !self.storage_ok {
                        Notice::SaveFailed
                    } else if self.aligned == 3 {
                        Notice::Opening
                    } else {
                        Notice::Saved
                    };
                    self.notice = Some((notice, 155));
                    let _ = audio.schedule(self.sounds.align, time.sample, Bus::Effects, 1., 0.);
                    if self.aligned == 3 {
                        let _ = audio.schedule(self.sounds.gate, time.sample, Bus::Effects, 1., 0.);
                    }
                } else if index > usize::from(self.aligned) {
                    self.notice = Some((Notice::WrongOrder, 125));
                    let _ = audio.schedule(self.sounds.blocked, time.sample, Bus::Effects, 1., 0.);
                }
            }
        }

        if self.aligned == 3 && self.gate_ticks < GATE_OPEN_TICKS {
            self.gate_ticks += 1;
            self.seek_gate();
            if self.gate_ticks == GATE_OPEN_TICKS {
                self.update_gate_collider();
            }
        }

        let entered = self
            .triggers
            .update(&self.vault.physics, self.body.bounds(), FILTER)
            .iter()
            .any(|event| event.collider == self.vault.exit && event.phase != TriggerPhase::Exit);
        if self.gate_ticks == GATE_OPEN_TICKS && entered {
            self.storage_ok =
                progress::clear_checkpoint(&mut self.storage).is_ok() && self.persistent_store;
            if self.storage_ok {
                self.checkpoint = None;
            }
            self.menu.show_results();
            self.menu_overlay_dirty.set(true);
        }

        self.play_ticks = self.play_ticks.saturating_add(1);
        self.notice = self.notice.and_then(|(notice, ticks)| {
            ticks.checked_sub(1).filter(|&n| n > 0).map(|n| (notice, n))
        });
        for receiver in &mut self.vault.receivers {
            receiver
                .display
                .animation
                .update(STEP)
                .expect("receiver pose");
        }
    }
}

impl Game for PrismVault {
    fn tick(&mut self, _: &mut World, time: Tick<'_>, audio: &mut AudioControl) -> Flow {
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        if self
            .native_replay
            .as_ref()
            .is_some_and(|replay| time.index > replay.end)
        {
            return Flow::Stop;
        }
        if time.buttons.pressed(Action::Quit) {
            return Flow::Stop;
        }
        if time.index == 1 || time.index % 240 == 1 {
            let _ = audio.schedule(self.sounds.ambience, time.sample, Bus::Music, 1., 0.);
        }
        for &event in time.ui {
            if let UiInput::Resize { width, height } = event {
                let size = (i32::from(width), i32::from(height));
                if size != self.resize {
                    self.resize = size;
                    self.menu_overlay_dirty.set(true);
                }
            }
        }
        let started_playing = self.menu.screen() == Screen::Playing;
        self.mapper
            .set_context(Some(if started_playing { PLAY } else { MENU }));
        self.mapper
            .update_tick(time.physical, time.replayed_actions);
        self.menu_input(time, audio);
        if started_playing && self.menu.screen() == Screen::Playing {
            self.walk(time, audio);
        }
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        self.check_native_replay(time.index);
        Flow::Present
    }

    fn physical_input(&self) -> bool {
        true
    }

    fn render_resolution(&self) -> Option<(u32, u32)> {
        cfg!(any(target_os = "macos", windows, target_family = "wasm"))
            .then(|| self.menu.settings.render_resolution.dimensions())
    }

    fn action_changes(&self) -> &[ActionChange] {
        self.mapper.changes()
    }

    fn pointer_captured(&self) -> bool {
        self.controls_live && self.menu.screen() == Screen::Playing
    }

    fn zones(&mut self) -> Option<&mut Zones> {
        Some(&mut self.zones)
    }

    fn profile(&self, detail: &mut Detail) {
        let instance_bytes = self
            .vault
            .scenery
            .iter()
            .map(|display| display.animation.resident_bytes())
            .chain(
                self.vault
                    .receivers
                    .iter()
                    .map(|receiver| receiver.display.animation.resident_bytes()),
            )
            .sum::<usize>()
            + self.vault.gate.animation.resident_bytes();
        detail.model_bytes = (self.vault.model_bytes + instance_bytes) as u64;
        detail.scene_bytes = self.scene.resident_bytes() as u64;
        detail.view_bytes +=
            detail.model_bytes + detail.scene_bytes.saturating_sub(detail.vertex_bytes);
    }

    fn prepare_render(&mut self, _: &World, _: f32) {
        self.prepare_view();
    }

    fn picture(&self) -> Picture<'_> {
        Picture {
            world: Some((&self.frame, self.scene.vertices())),
            surface: self.vault.surfaces.maps.as_ref(),
            environment: self.vault.surfaces.environment.as_ref(),
            overlay: None,
            ..Default::default()
        }
    }

    fn draw(&self, _: &World, _: f32, canvas: &mut Canvas) {
        self.draw_view(canvas);
    }
}

fn store(replay: bool) -> (Storage, bool) {
    #[cfg(not(target_os = "none"))]
    if let Some(path) = std::env::var_os("RELAY_STORAGE_DIR") {
        return match Storage::directory(path, STORAGE_LIMIT) {
            Ok(storage) => (storage, true),
            Err(_) => (
                Storage::memory(STORAGE_LIMIT).expect("memory storage"),
                false,
            ),
        };
    }

    if replay {
        return (
            Storage::memory(STORAGE_LIMIT).expect("replay storage"),
            true,
        );
    }
    match Storage::open("prism-vault", STORAGE_LIMIT) {
        Ok(storage) => (storage, true),
        Err(_) => (
            Storage::memory(STORAGE_LIMIT).expect("memory storage"),
            false,
        ),
    }
}

fn create(headless: bool, replay: bool) -> (Runtime<PrismVault>, AudioRenderer) {
    let (storage, persistent_store) = store(replay);
    let mut settings = progress::load_settings(&storage);
    let saved = progress::load_checkpoint::<Checkpoint>(&storage, CHECKPOINT_SCHEMA);
    let mut world = World::default();
    let vault = Vault::load(&mut world);
    let has_checkpoint = saved.value.is_some();
    let checkpoint = saved.value.filter(|checkpoint| checkpoint.valid(&vault));
    let checkpoint_status = if has_checkpoint && checkpoint.is_none() {
        LoadStatus::Corrupt
    } else {
        saved.status
    };
    let mut mixer = Mixer::new(Profile::Basic);
    let sounds = Sounds::new(&mut mixer);
    let mut mapper = bindings::mapper();
    if mapper
        .apply_unique_overrides(&settings.value.rebindings)
        .is_err()
    {
        settings.value.rebindings.clear();
        settings.status = LoadStatus::Corrupt;
    }
    let mut game = PrismVault {
        vault,
        mapper,
        menu: Menu::new(settings.value)
            .with_bindings(REBIND_TARGETS)
            .with_render_resolution(),
        storage,
        checkpoint,
        settings_status: settings.status,
        checkpoint_status,
        storage_ok: persistent_store,
        persistent_store,
        sounds,
        controls_live: !replay,
        resize: (640, 360),
        menu_overlay_dirty: Cell::new(true),
        body: PhysicsBody {
            center: Vec3::ZERO,
            half_size: Vec3(0.24, 0.72, 0.24),
            velocity: Vec3::ZERO,
        },
        camera: OrbitCamera {
            yaw: 0.,
            pitch: 0.,
            distance: 0.0,
        },
        triggers: TriggerTracker::default(),
        aligned: 0,
        gate_ticks: 0,
        play_ticks: 0,
        notice: None,
        scene: SceneBuilder::with_capacity(if headless { 0 } else { 32_000 }),
        frame: EngineScene::default(),
        zones: Zones::new(0),
        #[cfg(any(target_os = "macos", windows, target_family = "wasm"))]
        native_replay: None,
    };
    game.switch_progress(None);
    let (mut runtime, audio) = Runtime::new(
        game,
        world,
        mixer,
        (!headless).then(|| Canvas::scaled(640, 360, 2).expect("vault overlay")),
    );
    runtime.enable_ui(2);
    runtime.game.menu.apply_audio(&mut runtime.audio);
    (runtime, audio)
}

#[cfg(not(target_os = "none"))]
pub fn create_replay(_seed: u64, headless: bool) -> (Runtime<PrismVault>, AudioRenderer) {
    create(headless, true)
}

#[cfg(not(target_os = "none"))]
impl PrismVault {
    pub fn observation(&self) -> serde_json::Value {
        fn status(status: LoadStatus) -> &'static str {
            match status {
                LoadStatus::Current => "current",
                LoadStatus::Missing => "missing",
                LoadStatus::Migrated => "migrated",
                LoadStatus::Corrupt => "corrupt",
                LoadStatus::UnsupportedVersion(_) => "unsupported",
            }
        }
        let screen = match self.menu.screen() {
            Screen::Title => "title",
            Screen::Playing => "playing",
            Screen::Paused => "paused",
            Screen::Settings => "settings",
            Screen::Rebind => "rebind",
            Screen::Results => "results",
        };
        let gate = if self.gate_ticks == 0 {
            "sealed"
        } else if self.gate_ticks < GATE_OPEN_TICKS {
            "opening"
        } else {
            "open"
        };
        let notice = self.notice.map(|(notice, _)| match notice {
            Notice::Saved => "saved",
            Notice::Restored => "restored",
            Notice::WrongOrder => "wrong_order",
            Notice::SaveFailed => "save_failed",
            Notice::Opening => "opening",
        });
        let percentage = |value: f32| (value * 100. + 0.5) as u32;
        serde_json::json!({
            "scene": self.vault.id, "screen": screen, "aligned": self.aligned, "gate": gate,
            "play_ticks": self.play_ticks, "can_continue": self.checkpoint.is_some(),
            "settings_load": status(self.settings_status), "checkpoint_load": status(self.checkpoint_status),
            "storage_ok": self.storage_ok, "storage_recovered": self.storage.recovered(),
            "render_resolution": self.menu.settings.render_resolution,
            "x": self.body.center.0, "z": self.body.center.2, "yaw": self.camera.yaw,
            "focused": self.focused_receiver(), "notice": notice,
            "settings": {
                "music_percent": percentage(self.menu.settings.music_volume),
                "effects_percent": percentage(self.menu.settings.effects_volume),
                "text_percent": percentage(self.menu.settings.text_scale),
                "locale": self.menu.settings.locale,
                "rebindings": self.menu.settings.rebindings.len(),
            }
        })
    }
}

#[cfg(any(
    target_os = "macos",
    windows,
    target_family = "wasm",
    target_os = "none"
))]
pub fn run() -> Result<(), i32> {
    let (mut game, mut audio) = create(false, false);
    engine::host::run(
        &mut game,
        &mut audio,
        engine::host::Options {
            title: c"Prism Vault",
            ui: true,
            keypad: true,
            mouse_look: true,
            ..Default::default()
        },
    )?;
    Ok(())
}

engine::switch_entry!(run);
