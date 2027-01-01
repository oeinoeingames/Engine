//! A two-level overhead adventure with data-authored tile layers and checkpoints.
#![cfg_attr(target_os = "none", no_std)]

extern crate alloc;

mod art;
mod levels;

use alloc::{collections::BTreeSet, string::String, vec::Vec};
use engine::{
    actions::{
        ActionChange, ActionId, ActionMapper, AxisDirection, Binding, BindingSource, ContextId,
        Control, FULL_SCALE,
    },
    audio::{AudioControl, AudioRenderer, Bus, ClipId, Mixer, Profile},
    diagnostics::Detail,
    graphics::Canvas,
    host::{Action, Flow, GamepadAxis, GamepadButton, Key, Picture},
    menus::{Command, Menu, MenuInput, RebindTarget, Screen, Text},
    progress::{self, LoadStatus, RenderResolution},
    runtime::{Game, Runtime, Tick},
    storage::Storage,
    world::World,
};
use levels::{Kind, Map, Trail, PLAYER, PLAYER_SIZE};
use scene::{
    Camera2d, CharacterController, PhysicsBody, PhysicsWorld, TriggerPhase, TriggerTracker, Vec2,
    Vec3,
};
use serde::{Deserialize, Serialize};

pub const STORAGE_BUDGET: usize = 64 * 1024;
const CHECKPOINT_VERSION: u32 = 1;
const PLAY: ContextId = ContextId(1);
const MENU: ContextId = ContextId(2);
const UP: ActionId = ActionId(1);
const DOWN: ActionId = ActionId(2);
const LEFT: ActionId = ActionId(3);
const RIGHT: ActionId = ActionId(4);
const CONFIRM: ActionId = ActionId(5);
const BACK: ActionId = ActionId(6);
const PAUSE: ActionId = ActionId(7);

const REBIND: [RebindTarget; 4] = [
    movement(Text::new("Walk north", "위로 이동"), UP, Key::W),
    movement(Text::new("Walk south", "아래로 이동"), DOWN, Key::S),
    movement(Text::new("Walk west", "왼쪽으로 이동"), LEFT, Key::A),
    movement(Text::new("Walk east", "오른쪽으로 이동"), RIGHT, Key::D),
];
const fn digital(action: ActionId, control: Control) -> BindingSource {
    match action {
        DOWN | LEFT => BindingSource::negative_button(control),
        _ => BindingSource::button(control),
    }
}

const fn movement(label: Text, action: ActionId, key: Key) -> RebindTarget {
    RebindTarget {
        label,
        context: PLAY,
        action,
        slot: 0,
        default: digital(action, Control::Keyboard(key as u16)),
    }
}

fn mapper() -> ActionMapper {
    let mut bindings = Vec::new();
    for context in [MENU, PLAY] {
        for (i, (key, arrow, pad, axis, direction, legacy)) in [
            (
                Key::W,
                Key::ArrowUp,
                GamepadButton::DpadUp,
                GamepadAxis::LeftY,
                AxisDirection::Positive,
                Action::MoveUp,
            ),
            (
                Key::S,
                Key::ArrowDown,
                GamepadButton::DpadDown,
                GamepadAxis::LeftY,
                AxisDirection::Negative,
                Action::MoveDown,
            ),
            (
                Key::A,
                Key::ArrowLeft,
                GamepadButton::DpadLeft,
                GamepadAxis::LeftX,
                AxisDirection::Negative,
                Action::MoveLeft,
            ),
            (
                Key::D,
                Key::ArrowRight,
                GamepadButton::DpadRight,
                GamepadAxis::LeftX,
                AxisDirection::Positive,
                Action::MoveRight,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let action = ActionId(i as u32 + 1);
            for (slot, source) in [
                digital(action, Control::Keyboard(key as u16)),
                digital(action, Control::Keyboard(arrow as u16)),
                digital(action, Control::GamepadButton(pad as u8)),
                BindingSource::axis(Control::GamepadAxis(axis as u8), direction, 8000),
                digital(action, Control::Legacy(legacy as u32)),
            ]
            .into_iter()
            .enumerate()
            {
                bindings.push(Binding {
                    context,
                    action,
                    slot: slot as u16,
                    source,
                });
            }
        }
        for (action, key, pad, legacy) in [
            (CONFIRM, Key::Enter, GamepadButton::South, Action::Confirm),
            (BACK, Key::Escape, GamepadButton::East, Action::Back),
            (PAUSE, Key::P, GamepadButton::Start, Action::Pause),
        ] {
            for (slot, control) in [
                Control::Keyboard(key as u16),
                Control::GamepadButton(pad as u8),
                Control::Legacy(legacy as u32),
            ]
            .into_iter()
            .enumerate()
            {
                bindings.push(Binding {
                    context,
                    action,
                    slot: slot as u16,
                    source: BindingSource::button(control),
                });
            }
        }
    }
    ActionMapper::new(bindings)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    scene: String,
    spawn: String,
    at_waystone: bool,
    collected: BTreeSet<String>,
    completed: u32,
    carried: u32,
}

impl Checkpoint {
    fn start(trail: &Trail) -> Self {
        Self {
            scene: trail.start.scene.clone(),
            spawn: trail.start.spawn.clone(),
            at_waystone: false,
            collected: BTreeSet::new(),
            completed: 0,
            carried: 0,
        }
    }

    fn center(&self, trail: &Trail) -> Option<Vec3> {
        let room = trail.maps.get(&self.scene)?;
        if self.collected.iter().any(|id| {
            !room
                .features
                .iter()
                .any(|f| f.kind == Kind::Ember && &f.id == id)
        }) {
            return None;
        }
        if self.at_waystone {
            room.features
                .iter()
                .find(|f| f.kind == Kind::Waystone && f.id == self.spawn)
                .map(|f| f.center)
        } else {
            room.spawns.get(&self.spawn).copied()
        }
    }

    fn sparks(&self) -> u32 {
        self.carried.saturating_add(self.collected.len() as u32)
    }
}

#[derive(Clone, Copy)]
enum Notice {
    Save,
    MissingEmbers,
    Recovery,
    SaveFailed,
    NewRoom,
}

impl Notice {
    fn text(self) -> Text {
        match self {
            Self::Save => Text::new("Waystone saved", "이정표에 저장됨"),
            Self::MissingEmbers => Text::new("Gather the remaining sparks", "남은 불씨를 모으세요"),
            Self::Recovery => {
                Text::new("Recovered available progress", "사용 가능한 진행 상태 복원")
            }
            Self::SaveFailed => {
                Text::new("Progress could not be saved", "진행 상태를 저장할 수 없음")
            }
            Self::NewRoom => Text::new("A new waystone is waiting", "새 이정표가 기다리고 있어요"),
        }
    }
}

pub struct LanternTrail {
    trail: Trail,
    physics: PhysicsWorld,
    body: PhysicsBody,
    previous: Vec3,
    triggers: TriggerTracker,
    progress: Checkpoint,
    saved: Option<Checkpoint>,
    store: Storage,
    menu: Menu,
    mapper: ActionMapper,
    audio_ready: bool,
    spark_effect: ClipId,
    save_effect: ClipId,
    tick: u64,
    moving: bool,
    facing_left: bool,
    notice: Option<(Notice, u64)>,
    reveal_until: u64,
    art: Option<art::Art>,
    canvas: Option<Canvas>,
    canvas_resolution: RenderResolution,
}

pub fn create(
    headless: bool,
    store: Storage,
) -> Result<(Runtime<LanternTrail>, AudioRenderer), String> {
    let trail = Trail::load()?;
    let progress = Checkpoint::start(&trail);
    let position = progress
        .center(&trail)
        .ok_or_else(|| String::from("invalid starting checkpoint"))?;
    let physics = trail.maps[&progress.scene].physics();
    let settings = progress::load_settings(&store);
    let checkpoint = progress::load_checkpoint::<Checkpoint>(&store, CHECKPOINT_VERSION);
    let saved = checkpoint.value.filter(|p| p.center(&trail).is_some());
    let mut mapper = mapper();
    let mut settings_value = settings.value;
    let valid_bindings = mapper
        .apply_unique_overrides(&settings_value.rebindings)
        .is_ok();
    if !valid_bindings {
        settings_value.rebindings.clear();
    }
    let recovery = !valid_bindings
        || store.recovered()
        || !matches!(
            settings.status,
            LoadStatus::Current | LoadStatus::Missing | LoadStatus::Migrated
        )
        || !matches!(checkpoint.status, LoadStatus::Current | LoadStatus::Missing)
        || (checkpoint.status == LoadStatus::Current && saved.is_none());
    let menu = Menu::new(settings_value)
        .with_bindings(&REBIND)
        .with_render_resolution();
    let canvas_resolution = menu.settings.render_resolution;
    let canvas = if headless {
        None
    } else {
        Some(
            trail_canvas(canvas_resolution)
                .ok_or_else(|| String::from("could not allocate trail canvas"))?,
        )
    };
    let mut mixer = Mixer::new(Profile::Basic);
    let spark_effect = mixer
        .add_clip(effect(65, 4800))
        .expect("valid spark effect");
    let save_effect = mixer
        .add_clip(effect(119, 6000))
        .expect("valid waystone effect");
    let game = LanternTrail {
        trail,
        physics,
        body: PhysicsBody {
            center: position,
            half_size: PLAYER_SIZE,
            velocity: Vec3::ZERO,
        },
        previous: position,
        triggers: TriggerTracker::default(),
        progress,
        saved,
        store,
        menu,
        mapper,
        audio_ready: false,
        spark_effect,
        save_effect,
        tick: 0,
        moving: false,
        facing_left: false,
        notice: recovery.then_some((Notice::Recovery, 240)),
        reveal_until: 0,
        art: (!headless).then(art::Art::new),
        canvas,
        canvas_resolution,
    };
    let (mut app, audio) = Runtime::new(game, World::default(), mixer, None);
    app.set_rendering(!headless);
    Ok((app, audio))
}

fn trail_density(resolution: RenderResolution) -> i32 {
    if !cfg!(any(target_os = "macos", windows, target_family = "wasm")) {
        return 3;
    }
    match resolution {
        RenderResolution::Sd => 2,
        RenderResolution::Hd => 3,
        RenderResolution::FullHd | RenderResolution::Qhd | RenderResolution::Uhd => 5,
    }
}

fn trail_canvas(resolution: RenderResolution) -> Option<Canvas> {
    Canvas::scaled(art::WIDTH, art::HEIGHT, trail_density(resolution))
}

// Short synthesized event effects. Each has a fast attack and a quiet tail.
fn effect(period: u32, length: u32) -> Vec<f32> {
    (0..length)
        .flat_map(|i| {
            let wave = 1. - (i as f32 % period as f32 * 4. / period as f32 - 2.).abs();
            let envelope = (i.min(48) as f32 / 48.) * (1. - i as f32 / length as f32);
            let value = wave * envelope * envelope * 0.14;
            [value, value]
        })
        .collect()
}

impl LanternTrail {
    fn map(&self) -> &Map {
        &self.trail.maps[&self.progress.scene]
    }

    fn restore(&mut self, point: Checkpoint) {
        let position = point.center(&self.trail).expect("validated checkpoint");
        self.progress = point;
        self.physics = self.map().physics();
        self.body.center = position;
        self.body.velocity = Vec3::ZERO;
        self.previous = position;
        self.triggers = TriggerTracker::default();
        self.moving = false;
        self.facing_left = false;
        self.reveal_until = self.tick + 14;
    }

    fn inform(&mut self, notice: Notice) {
        self.notice = Some((notice, self.tick + 132));
    }

    fn save(
        &mut self,
        checkpoint: Checkpoint,
        success: Notice,
        sample: u64,
        audio: &mut AudioControl,
    ) {
        if progress::save_checkpoint(&mut self.store, CHECKPOINT_VERSION, &checkpoint).is_ok() {
            self.saved = Some(checkpoint);
            self.inform(success);
            audio.schedule(self.save_effect, sample, Bus::Effects, 0.8, 0.);
        } else {
            self.inform(Notice::SaveFailed);
        }
    }

    fn handle(&mut self, command: Command, audio: &mut AudioControl) {
        match command {
            Command::None | Command::Title => {}
            Command::Start | Command::Retry => {
                if progress::clear_checkpoint(&mut self.store).is_err() {
                    self.inform(Notice::SaveFailed);
                } else {
                    self.notice = None;
                }
                self.saved = None;
                self.restore(Checkpoint::start(&self.trail));
            }
            Command::Continue => {
                if let Some(point) = &self.saved {
                    self.restore(point.clone());
                    self.inform(Notice::Save);
                }
            }
            Command::SettingsChanged => {
                self.audio_ready = self.menu.apply_audio(audio);
                if self
                    .mapper
                    .apply_unique_overrides(&self.menu.settings.rebindings)
                    .is_err()
                    || progress::save_settings(&mut self.store, &self.menu.settings).is_err()
                {
                    self.inform(Notice::SaveFailed);
                }
            }
        }
    }

    fn sensor(&mut self, index: usize, sample: u64, audio: &mut AudioControl) {
        let feature = &self.map().features[index];
        let id = feature.id.clone();
        match feature.kind {
            Kind::Ruin => {}
            Kind::Ember => {
                if self.progress.collected.insert(id) {
                    audio.schedule(self.spark_effect, sample, Bus::Effects, 1., 0.);
                }
            }
            Kind::Waystone => {
                let mut point = self.progress.clone();
                point.at_waystone = true;
                point.spawn = id;
                if progress_differs(self.saved.as_ref(), &point) {
                    self.save(point, Notice::Save, sample, audio);
                }
            }
            Kind::Gate => {
                let next = feature.next.clone();
                if self.progress.collected.len() < self.map().ember_count {
                    self.inform(Notice::MissingEmbers);
                    return;
                }
                self.progress.completed = self.progress.completed.saturating_add(1);
                if let Some(target) = next {
                    let point = Checkpoint {
                        scene: target.scene,
                        spawn: target.spawn,
                        at_waystone: false,
                        collected: BTreeSet::new(),
                        completed: self.progress.completed,
                        carried: self.progress.sparks(),
                    };
                    self.restore(point.clone());
                    self.save(point, Notice::NewRoom, sample, audio);
                } else {
                    if progress::clear_checkpoint(&mut self.store).is_ok() {
                        self.saved = None;
                        self.notice = None;
                    } else {
                        self.inform(Notice::SaveFailed);
                    }
                    self.menu.show_results();
                    self.moving = false;
                    audio.schedule(self.save_effect, sample, Bus::Effects, 1., 0.);
                }
            }
        }
    }

    fn camera(&self, center: Vec3) -> Camera2d {
        let viewport = Vec2(art::WIDTH as f32, art::HEIGHT as f32);
        let mut camera = Camera2d {
            center: Vec2(center.0, center.1),
            viewport,
            zoom: 1.,
        };
        camera.follow(Vec2(center.0, center.1), Some(self.map().bounds()));
        camera
    }

    #[cfg(not(target_os = "none"))]
    pub fn inspect(&self) -> serde_json::Value {
        let state = match self.menu.screen() {
            Screen::Title => "title",
            Screen::Playing => "playing",
            Screen::Paused => "paused",
            Screen::Settings => "settings",
            Screen::Rebind => "rebind",
            Screen::Results => "results",
        };
        serde_json::json!({
            "screen": state,
            "scene": &self.progress.scene,
            "position": [self.body.center.0.round() as i32, self.body.center.1.round() as i32],
            "completed": self.progress.completed,
            "sparks": self.progress.sparks(),
            "local_sparks": self.progress.collected.len(),
            "can_continue": self.saved.is_some(),
            "checkpoint": self.saved,
            "music_volume": self.menu.settings.music_volume,
            "effects_volume": self.menu.settings.effects_volume,
            "text_scale": self.menu.settings.text_scale,
            "render_resolution": self.menu.settings.render_resolution,
            "rebindings": self.menu.settings.rebindings,
        })
    }
}

fn progress_differs(before: Option<&Checkpoint>, after: &Checkpoint) -> bool {
    before.is_none_or(|saved| {
        saved.scene != after.scene
            || saved.spawn != after.spawn
            || saved.at_waystone != after.at_waystone
            || saved.collected != after.collected
            || saved.completed != after.completed
            || saved.carried != after.carried
    })
}

impl Game for LanternTrail {
    fn tick(&mut self, _: &mut World, t: Tick<'_>, audio: &mut AudioControl) -> Flow {
        self.tick = t.index;
        if !self.audio_ready {
            self.audio_ready = self.menu.apply_audio(audio);
        }
        let was_playing = self.menu.screen() == Screen::Playing;
        self.mapper
            .set_context(Some(if was_playing { PLAY } else { MENU }));
        self.mapper.update_tick(t.physical, t.replayed_actions);

        if self.menu.is_capturing() {
            for &event in t.physical {
                let command = self.menu.capture(event, &self.mapper);
                self.handle(command, audio);
                if !self.menu.is_capturing() {
                    break;
                }
            }
            if self.menu.is_capturing() && self.mapper.pressed(BACK) {
                let command = self.menu.handle(MenuInput::Back, self.saved.is_some());
                self.handle(command, audio);
            }
        } else {
            for (action, input) in [
                (BACK, MenuInput::Back),
                (PAUSE, MenuInput::Pause),
                (UP, MenuInput::Up),
                (DOWN, MenuInput::Down),
                (LEFT, MenuInput::Left),
                (RIGHT, MenuInput::Right),
                (CONFIRM, MenuInput::Confirm),
            ] {
                if self.mapper.pressed(action)
                    && (!was_playing || matches!(input, MenuInput::Back | MenuInput::Pause))
                {
                    let command = self.menu.handle(input, self.saved.is_some());
                    self.handle(command, audio);
                    break;
                }
            }
        }
        if !was_playing || self.menu.screen() != Screen::Playing {
            self.previous = self.body.center;
            return Flow::Present;
        }
        let amount = |action| f32::from(self.mapper.value(action).abs()) / f32::from(FULL_SCALE);
        let direction = Vec3(amount(RIGHT) - amount(LEFT), amount(DOWN) - amount(UP), 0.);
        self.previous = self.body.center;
        CharacterController {
            filter: PLAYER,
            speed: 150.,
        }
        .step(&self.physics, &mut self.body, direction, 1. / 60.);
        self.moving = self.body.center != self.previous;
        if direction.0 != 0. {
            self.facing_left = direction.0 < 0.;
        }

        let mut entered = self
            .triggers
            .update(&self.physics, self.body.bounds(), PLAYER)
            .iter()
            .filter_map(|event| {
                (event.phase == TriggerPhase::Enter).then_some(event.collider.index())
            })
            .collect::<Vec<_>>();
        // Resolve embers before a gate if authored sensors touch.
        entered.sort_by_key(|&index| match self.map().features[index].kind {
            Kind::Ember => 0,
            Kind::Waystone => 1,
            _ => 2,
        });
        for index in entered {
            self.sensor(index, t.sample, audio);
            if self.reveal_until == self.tick + 14 || self.menu.screen() == Screen::Results {
                break;
            }
        }
        Flow::Present
    }

    fn render_resolution(&self) -> Option<(u32, u32)> {
        cfg!(any(target_os = "macos", windows, target_family = "wasm"))
            .then(|| self.menu.settings.render_resolution.dimensions())
    }

    fn physical_input(&self) -> bool {
        true
    }

    fn action_changes(&self) -> &[ActionChange] {
        self.mapper.changes()
    }

    fn prepare_render(&mut self, _: &World, fraction: f32) {
        let Some(mut canvas) = self.canvas.take() else {
            return;
        };
        let resolution = self.menu.settings.render_resolution;
        if resolution != self.canvas_resolution {
            self.canvas_resolution = resolution;
            let width = art::WIDTH * trail_density(resolution) as u32;
            if canvas.width() != width {
                if let Some(resized) = trail_canvas(resolution) {
                    canvas = resized;
                }
            }
        }
        if let Some(art) = &self.art {
            // The Switch and macOS hosts draw the commands on the GPU.
            canvas.set_deferred(engine::host::GPU_QUADS);
            art.draw(self, fraction, &mut canvas);
        }
        self.canvas = Some(canvas);
    }

    fn picture(&self) -> Picture<'_> {
        self.canvas
            .as_ref()
            .map_or_else(Picture::default, |canvas| Picture {
                quads: canvas.quads(),
                ..Picture::overlay(canvas.texture())
            })
    }

    fn profile(&self, detail: &mut Detail) {
        if let Some(canvas) = &self.canvas {
            detail.view_bytes += canvas.resident_bytes() as u64;
        }
    }
}

#[cfg(target_os = "none")]
fn run() -> Result<(), i32> {
    let store = Storage::open("lantern-trail", STORAGE_BUDGET)
        .or_else(|_| Storage::memory(STORAGE_BUDGET))
        .map_err(|_| 1)?;
    let (mut game, mut audio) = create(false, store).map_err(|_| 1)?;
    engine::host::run(
        &mut game,
        &mut audio,
        engine::host::Options {
            title: c"Lantern Trail",
            ..Default::default()
        },
    )?;
    Ok(())
}
engine::switch_entry!(run);

#[cfg(test)]
mod tests;
