//! A walkable room that exercises the engine's physics.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;

mod room;
mod view;

use engine::{
    actions::{
        ActionChange, ActionId, ActionMapper, AxisDirection, Binding, BindingSource, ContextId,
        Control, FULL_SCALE,
    },
    audio::{AudioControl, AudioRenderer, Mixer, Profile},
    graphics::Canvas,
    host::{Action, Flow, GamepadAxis, GamepadButton, Key, Picture},
    runtime::{Game, Runtime, Tick},
    scene::{CharacterInput, EngineScene, OrbitCamera, SceneBuilder},
    world::World,
};
use room::Room;

const STEP: f32 = 1.0 / 60.0;
const PLAY: ContextId = ContextId(1);
const MOVE: ActionId = ActionId(1);
const STRAFE: ActionId = ActionId(2);
const TURN: ActionId = ActionId(3);
const JUMP: ActionId = ActionId(4);
const CROUCH: ActionId = ActionId(5);
const EXPLODE: ActionId = ActionId(6);
const DEBUG: ActionId = ActionId(7);
const RESET: ActionId = ActionId(8);

fn mapper() -> ActionMapper {
    use BindingSource as Source;
    let key = |key: Key| Control::Keyboard(key as u16);
    let pad = |button: GamepadButton| Control::GamepadButton(button as u8);
    let stick = |axis: GamepadAxis, direction| {
        Source::axis(Control::GamepadAxis(axis as u8), direction, 5000)
    };
    let actions = [
        (
            MOVE,
            alloc::vec![
                Source::button(key(Key::W)),
                Source::negative_button(key(Key::S)),
                stick(GamepadAxis::LeftY, AxisDirection::Full),
            ],
        ),
        (
            STRAFE,
            alloc::vec![
                Source::button(key(Key::D)),
                Source::negative_button(key(Key::A)),
                stick(GamepadAxis::LeftX, AxisDirection::Full),
            ],
        ),
        (
            TURN,
            alloc::vec![
                Source::button(key(Key::E)),
                Source::negative_button(key(Key::Q)),
                stick(GamepadAxis::RightX, AxisDirection::Full),
            ],
        ),
        (
            JUMP,
            alloc::vec![
                Source::button(key(Key::Space)),
                Source::button(pad(GamepadButton::South))
            ],
        ),
        (
            CROUCH,
            alloc::vec![
                Source::button(key(Key::C)),
                Source::button(pad(GamepadButton::East))
            ],
        ),
        (EXPLODE, alloc::vec![Source::button(key(Key::F))]),
        (DEBUG, alloc::vec![Source::button(key(Key::G))]),
        (RESET, alloc::vec![Source::button(key(Key::R))]),
    ];
    let mut bindings = alloc::vec::Vec::new();
    for (action, sources) in actions {
        bindings.extend(
            sources
                .into_iter()
                .enumerate()
                .map(|(slot, source)| Binding {
                    context: PLAY,
                    action,
                    slot: slot as u16,
                    source,
                }),
        );
    }
    ActionMapper::new(bindings)
}

pub struct PhysicsLab {
    room: Room,
    mapper: ActionMapper,
    camera: OrbitCamera,
    debug: bool,
    scene: SceneBuilder,
    frame: EngineScene,
    meshes: view::Meshes,
}

impl Game for PhysicsLab {
    fn tick(&mut self, _: &mut World, time: Tick<'_>, _: &mut AudioControl) -> Flow {
        if time.buttons.pressed(Action::Quit) {
            return Flow::Stop;
        }
        self.mapper.set_context(Some(PLAY));
        self.mapper
            .update_tick(time.physical, time.replayed_actions);
        let value = |action| f32::from(self.mapper.value(action)) / f32::from(FULL_SCALE);
        self.camera.yaw = (self.camera.yaw - value(TURN) * 0.04) % core::f32::consts::TAU;
        let input = CharacterInput {
            direction: self.camera.movement(value(STRAFE), value(MOVE)),
            jump_pressed: self.mapper.pressed(JUMP),
            jump_held: self.mapper.held(JUMP),
            crouch: self.mapper.held(CROUCH),
            drop_down: false,
        };
        if self.mapper.pressed(RESET) {
            self.room = Room::new();
        }
        if self.mapper.pressed(DEBUG) {
            self.debug = !self.debug;
        }
        if self.mapper.pressed(EXPLODE) {
            self.room.explode();
        }
        self.room.step(input, STEP);
        Flow::Present
    }

    fn physical_input(&self) -> bool {
        true
    }

    fn action_changes(&self) -> &[ActionChange] {
        self.mapper.changes()
    }

    fn prepare_render(&mut self, _: &World, _: f32) {
        self.prepare_view();
    }

    fn picture(&self) -> Picture<'_> {
        Picture {
            world: Some((&self.frame, self.scene.vertices())),
            surface: None,
            environment: None,
            overlay: None,
            ..Default::default()
        }
    }

    fn draw(&self, _: &World, _: f32, canvas: &mut Canvas) {
        self.draw_hud(canvas);
    }
}

#[cfg(not(target_os = "none"))]
impl PhysicsLab {
    /// State checked by the replays under `replays/`.
    pub fn observation(&self) -> serde_json::Value {
        let room = &self.room;
        let state = room.hero.state();
        let feet = room.hero.feet();
        let round = |v: f32| libm::roundf(v * 100.0) / 100.0;
        serde_json::json!({
            "x": round(feet.0), "y": round(feet.1), "z": round(feet.2),
            "grounded": state.grounded, "crouching": state.crouching,
            "on_platform": room.on_platform(),
            "platform_x": round(room.position("platform").0),
            "crates_standing": room.crates_standing(),
            "door_angle": round(room.door_angle()),
            "door_opened": libm::fabsf(room.door_angle()) > 0.3,
            "ragdoll_height": round(room.ragdoll_height()),
            "cork_height": round(room.position("cork").1),
            "stone_height": round(room.position("stone").1),
            "explosions": room.explosions,
            "debug": self.debug,
        })
    }
}

/// `headless` skips rendering resources.
pub fn create(headless: bool) -> (Runtime<PhysicsLab>, AudioRenderer) {
    let game = PhysicsLab {
        room: Room::new(),
        mapper: mapper(),
        camera: OrbitCamera {
            yaw: 0.0,
            pitch: 0.85,
            distance: 13.5,
        },
        debug: false,
        scene: SceneBuilder::with_capacity(if headless { 0 } else { 120_000 }),
        frame: EngineScene::default(),
        meshes: view::Meshes::new(),
    };
    Runtime::new(
        game,
        World::default(),
        Mixer::new(Profile::Basic),
        (!headless).then(|| Canvas::scaled(640, 360, 2).expect("lab overlay")),
    )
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
            title: c"Physics Lab",
            keypad: true,
            ..Default::default()
        },
    )?;
    Ok(())
}

engine::switch_entry!(run);
