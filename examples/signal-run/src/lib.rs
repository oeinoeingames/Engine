//! A standalone game using just the public runtime, ECS, sprite and audio APIs.
#![cfg_attr(target_os = "none", no_std)]
extern crate alloc;
use alloc::{format, vec::Vec};
use engine::{
    audio::{AudioControl, AudioRenderer, ClipId, Mixer, Profile},
    graphics::{alpha, rgb, Canvas},
    host::{Action, Flow},
    runtime::{Game, Runtime, Tick},
    world::World,
};

const CENTERS: [i32; 4] = [80, 132, 184, 236];
const COLORS: [u32; 4] = [rgb(0x47d9fd), rgb(0x81f5ba), rgb(0xffc362), rgb(0xff6f85)];
const LANES: [usize; 8] = [0, 1, 3, 2, 1, 2, 0, 3];

struct Beacon {
    lane: usize,
    y: i32,
}
pub struct SignalRun {
    pub score: u32,
    pub missed: u32,
    pub lane: usize,
    frame: u64,
    paused: bool,
    next: usize,
    chime: ClipId,
    #[cfg(feature = "stage")]
    stage: Option<(engine::scene::Stage, engine::scene::EngineScene)>,
    #[cfg(feature = "stage")]
    wall: bool,
}

pub fn create(headless: bool) -> (Runtime<SignalRun>, AudioRenderer) {
    let profile = if cfg!(feature = "spatial") {
        Profile::Spatial
    } else if cfg!(feature = "rhythm") {
        Profile::Rhythm
    } else {
        Profile::Basic
    };
    let mut mixer = Mixer::new(profile);
    let sound: Vec<_> = (0..6000)
        .flat_map(|i| {
            let amp = 0.18 * (1. - i as f32 / 6000.);
            let v = (1. - ((i % 64) as f32 / 16. - 2.).abs()) * amp;
            [v, v]
        })
        .collect();
    let chime = mixer.add_clip(sound).unwrap();
    let game = SignalRun {
        score: 0,
        missed: 0,
        lane: 0,
        frame: 0,
        paused: false,
        next: 4,
        chime,
        #[cfg(feature = "stage")]
        stage: (!headless).then(Default::default),
        #[cfg(feature = "stage")]
        wall: false,
    };
    let mut world = World::default();
    for (i, lane) in LANES[..4].iter().enumerate() {
        let id = world.spawn();
        assert!(world
            .insert(
                id,
                Beacon {
                    lane: *lane,
                    y: 20 - i as i32 * 62
                }
            )
            .is_ok());
    }
    Runtime::new(
        game,
        world,
        mixer,
        (!headless).then(|| Canvas::scaled(320, 180, 4).unwrap()),
    )
}
impl Game for SignalRun {
    fn tick(&mut self, world: &mut World, t: Tick<'_>, audio: &mut AudioControl) -> Flow {
        if t.buttons.pressed(Action::Back) {
            return Flow::Stop;
        }
        if t.buttons.pressed(Action::Pause) {
            self.paused = !self.paused
        }
        if self.paused {
            return Flow::Present;
        }
        #[cfg(feature = "stage")]
        if t.buttons.pressed(Action::ToggleWall) {
            self.wall = !self.wall;
        }
        #[cfg(feature = "spatial")]
        if t.index == 1 || t.buttons.pressed(Action::ToggleWall) {
            for i in 0..4 {
                let pan = i as f32 * 0.5 - 0.75;
                #[cfg(feature = "stage")]
                let occlusion = if self.wall && i < 2 { 1.0 } else { 0.0 };
                #[cfg(not(feature = "stage"))]
                let occlusion = 0.0;
                audio.set_emitter(
                    engine::audio::Emitter::new(i).unwrap(),
                    engine::audio::Spatial {
                        distance: 0.3,
                        pan,
                        occlusion,
                    },
                );
            }
        }
        for (i, key) in [Action::Lane0, Action::Lane1, Action::Lane2, Action::Lane3]
            .iter()
            .enumerate()
        {
            if t.buttons.pressed(*key) {
                self.lane = i;
            }
        }
        self.frame += 1;
        world.each_mut::<Beacon>(|_, light| {
            light.y += 2;
            if light.y == 140 {
                if self.lane == light.lane {
                    self.score += 1;
                    #[cfg(feature = "spatial")]
                    audio.schedule_at(
                        engine::audio::Emitter::new(self.lane as u32).unwrap(),
                        self.chime,
                        t.sample,
                        0.8,
                    );
                    #[cfg(not(feature = "spatial"))]
                    audio.schedule(
                        self.chime,
                        t.sample,
                        engine::audio::Bus::Effects,
                        0.8,
                        self.lane as f32 * 0.35 - 0.5,
                    );
                } else {
                    self.missed += 1
                }
                light.y -= 62 * 4;
                light.lane = LANES[self.next % LANES.len()];
                self.next += 1;
            }
        });
        Flow::Present
    }
    #[cfg(feature = "stage")]
    fn prepare_render(&mut self, _: &World, alpha: f32) {
        if let Some((stage, packet)) = &mut self.stage {
            let t = (self.frame as f32 + alpha) / 60.;
            *packet = stage.frame(t, (t * 2.) % 1., 16. / 9., self.wall);
        }
    }
    #[cfg(feature = "stage")]
    fn picture(&self) -> engine::host::Picture<'_> {
        if let Some((stage, packet)) = &self.stage {
            engine::host::Picture {
                world: Some((packet, stage.vertices())),
                surface: Some(stage.surface_maps()),
                environment: None,
                overlay: None,
                ..Default::default()
            }
        } else {
            engine::host::Picture::default()
        }
    }
    fn draw(&self, world: &World, alpha_tick: f32, canvas: &mut Canvas) {
        let background = rgb(0x081525);
        canvas.clear(if cfg!(feature = "stage") {
            alpha(background, 130)
        } else {
            background
        });
        canvas.paint(|d| {
            let text = rgb(0xe6fff6);
            if cfg!(feature = "stage") {
                d.fill(0, 0, 320, 20, background);
                d.fill(0, 156, 320, 24, background);
            }
            d.text(10, 7, 1, "SIGNAL RUN", text);
            d.text(
                162,
                7,
                1,
                &format!("CAUGHT {:03}  LOST {:03}", self.score, self.missed),
                text,
            );
            d.clipped(engine::graphics::Rect::new(0, 20, 320, 136), |d| {
                for i in 0..80 {
                    let x = (i * 97 + 21) % 320;
                    let y = (i * 17 + (self.frame % 180) as i32) % 180;
                    d.fill(x, y, 1, 2, alpha(text, 75));
                }
                for (lane, x) in CENTERS.iter().enumerate() {
                    let a = if self.lane == lane { 56 } else { 13 };
                    d.fill(*x - 25, 20, 50, 136, alpha(COLORS[lane], a));
                    d.fill(*x - 25, 20, 50, 1, COLORS[lane]);
                }
                for (_, beacon) in world.iter::<Beacon>() {
                    let y = beacon.y + (alpha_tick * 2.) as i32;
                    let x = CENTERS[beacon.lane];
                    let c = COLORS[beacon.lane];
                    d.fill(x - 2, y - 21, 4, 15, alpha(c, 70));
                    for j in -6i32..=6 {
                        let half = 6 - j.abs();
                        d.fill(x - half, y + j, half * 2 + 1, 1, c);
                    }
                    d.fill(x - 1, y - 1, 3, 3, text);
                }
                let x = CENTERS[self.lane];
                d.fill(x - 3, 146, 6, 9, rgb(0xff7b60));
                for y in 0..13 {
                    d.fill(x - y, 134 + y, 2 * y + 1, 1, COLORS[self.lane]);
                }
                d.fill(x - 3, 140, 7, 5, text);
            });
            let labels = if cfg!(target_os = "none") {
                ["<", "UP", "X", "A"]
            } else {
                ["D", "F", "J", "K"]
            };
            for (i, x) in CENTERS.iter().enumerate() {
                d.text(*x - 3, 164, 1, labels[i], COLORS[i]);
            }
            if self.paused {
                d.fill(100, 70, 120, 32, rgb(0x081525));
                d.text(125, 79, 2, "PAUSED", text);
            }
        });
    }
}

#[cfg(target_os = "none")]
fn run() -> Result<(), i32> {
    let (mut game, mut audio) = create(false);
    engine::host::run(
        &mut game,
        &mut audio,
        engine::host::Options {
            title: c"Signal Run",
            ..Default::default()
        },
    )?;
    Ok(())
}
engine::switch_entry!(run);

#[cfg(test)]
mod tests {
    use super::*;
    use engine::host::{Application, Input};
    #[test]
    fn first_two_beacons() {
        let (mut app, _) = create(true);
        app.update(0, &[]);
        app.update(1_000_000_000, &[]);
        assert_eq!(app.game.score, 1);
        app.update(
            1_600_000_000,
            &[Input::new(1_100_000_000, Action::Lane1, true)],
        );
        assert_eq!((app.game.score, app.game.missed), (2, 0));
        assert_eq!(app.world.len(), 4);
        assert!(app.picture().overlay.is_none());
    }
}
