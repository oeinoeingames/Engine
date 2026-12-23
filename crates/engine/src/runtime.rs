//! A small fixed-timestep runner for Rust games. Implement the Game trait or use
//! the lower-level host::Application directly (e.g. for an audio-master clock).
use crate::{
    diagnostics::{Allocations, Detail, FrameCapture, Marker, Recorder, Timer, Zones},
    graphics::Canvas,
    host::{Action, Application, Flow, Input, Picture},
    time::{ns_to_samples, FixedClock, SAMPLES_PER_TICK},
    world::World,
};
use alloc::vec::Vec;
use audio::{AudioControl, AudioRenderer, Mixer};

#[derive(Clone, Copy, Debug)]
pub struct GameEvent {
    pub action: Action,
    pub down: bool,
    pub sample: u64,
}
#[derive(Default, Clone, Copy)]
pub struct Buttons {
    held: u32,
    pressed: u32,
    released: u32,
}
impl Buttons {
    pub fn held(self, key: Action) -> bool {
        self.held & (1 << key as u32) != 0
    }
    pub fn pressed(self, key: Action) -> bool {
        self.pressed & (1 << key as u32) != 0
    }
    pub fn released(self, key: Action) -> bool {
        self.released & (1 << key as u32) != 0
    }
    fn push(&mut self, e: GameEvent) {
        let bit = 1 << e.action as u32;
        if e.down {
            self.pressed |= bit & !self.held;
            self.held |= bit;
        } else {
            self.released |= bit & self.held;
            self.held &= !bit;
        }
    }
}
#[derive(Clone, Copy)]
pub struct Tick<'a> {
    pub index: u64,
    pub sample: u64,
    pub buttons: Buttons,
    pub events: &'a [GameEvent],
}
pub trait Game {
    fn tick(&mut self, world: &mut World, time: Tick<'_>, audio: &mut AudioControl) -> Flow;
    /// Prepare any 3D vertices, materials or custom overlay before presentation.
    /// Rendering hooks are skipped for headless instances.
    fn prepare_render(&mut self, _world: &World, _alpha: f32) {}
    fn picture(&self) -> Picture<'_> {
        Picture::default()
    }
    /// Optional custom counters sampled on the game thread during profiling.
    fn profile(&self, _detail: &mut Detail) {}
    /// Return an initially disabled Zones::new(0) here to opt into automatic
    /// per-presentation indexing, bounded reservation and marker export.
    fn zones(&mut self) -> Option<&mut Zones> {
        None
    }
    /// Return named measurement regions after collecting the last frame.
    fn take_markers(&mut self) -> Vec<Marker> {
        self.zones().map_or_else(Vec::new, Zones::drain)
    }
    /// If a canvas is present, it supplies the overlay over the game's world.
    fn draw(&self, _world: &World, _alpha: f32, _canvas: &mut Canvas) {}
}

pub struct Runtime<G> {
    pub game: G,
    pub world: World,
    pub audio: AudioControl,
    canvas: Option<Canvas>,
    rendering: bool,
    clock: FixedClock,
    previous: Option<u64>,
    elapsed: u64,
    suspended: bool,
    input: Buttons,
    pending: Vec<GameEvent>,
    flow: Flow,
    presenting: bool,
    recorder: Recorder,
}
impl<G: Game> Runtime<G> {
    /// Pass None for a headless instance that never allocates a framebuffer.
    pub fn new(
        game: G,
        world: World,
        mixer: Mixer,
        canvas: Option<Canvas>,
    ) -> (Self, AudioRenderer) {
        let (audio, render) = mixer.split();
        (
            Self {
                game,
                world,
                audio,
                rendering: canvas.is_some(),
                canvas,
                clock: FixedClock::default(),
                previous: None,
                elapsed: 0,
                suspended: false,
                input: Buttons::default(),
                pending: Vec::new(),
                flow: Flow::Present,
                presenting: true,
                recorder: Recorder::default(),
            },
            render,
        )
    }
    /// Enable rendering without allocating a canvas, e.g. a world-only game.
    pub fn set_rendering(&mut self, enabled: bool) {
        self.rendering = enabled;
    }
    /// Enable CPU update detail for native or virtual profilers.
    pub fn enable_profile(
        &mut self,
        limit: usize,
        selected: Option<usize>,
    ) -> Result<(), &'static str> {
        self.recorder = Recorder::new(limit, selected, false)?;
        if let Some(zones) = self.game.zones() {
            *zones = Zones::new(limit.saturating_mul(4).min(200_000));
        }
        Ok(())
    }
    pub fn take_profile(&mut self) -> (Vec<Detail>, Option<FrameCapture>) {
        core::mem::take(&mut self.recorder).finish()
    }
    pub fn tick_count(&self) -> u64 {
        self.clock.tick()
    }
    fn advance_to(&mut self, time_ns: u64) {
        let previous = self.previous.unwrap_or(time_ns);
        self.previous = Some(time_ns.max(previous));
        if !self.suspended {
            self.elapsed = self
                .elapsed
                .saturating_add(time_ns.saturating_sub(previous));
        }
    }
}
impl<G: Game> Application for Runtime<G> {
    fn set_presenting(&mut self, present: bool) {
        self.presenting = present;
    }
    fn update(&mut self, now: u64, events: &[Input]) -> Flow {
        if self.flow != Flow::Present {
            return self.flow;
        }
        let recording = self.recorder.enabled() && self.presenting;
        let skipped = Timer::start(!self.presenting && self.recorder.enabled());
        if let Some(zones) = self.game.zones() {
            if recording {
                zones.begin_frame(self.recorder.frame_index())
            } else {
                zones.end_recording()
            }
        }
        let allocations = recording.then(Allocations::read);
        let simulation = Timer::start(recording);
        for event in events {
            let Some(key) = event.action() else { continue };
            self.advance_to(event.time_ns.min(now));
            match key {
                Action::Quit if event.pressed != 0 => {
                    self.flow = Flow::Stop;
                    return self.flow;
                }
                Action::Suspend => {
                    self.suspended = true;
                    self.input = Buttons::default();
                    self.pending.clear();
                    if !self.audio.set_paused(true) {
                        return Flow::Error;
                    }
                }
                Action::Resume => {
                    self.suspended = false;
                    if !self.audio.set_paused(false) {
                        return Flow::Error;
                    }
                }
                _ if !self.suspended => self.pending.push(GameEvent {
                    action: key,
                    down: event.pressed != 0,
                    sample: ns_to_samples(self.elapsed),
                }),
                _ => {}
            }
        }
        self.advance_to(now);
        let mut read = 0;
        self.clock.advance(ns_to_samples(self.elapsed), |index| {
            if self.flow != Flow::Present {
                return;
            }
            let sample = index * SAMPLES_PER_TICK;
            let first = read;
            self.input.pressed = 0;
            self.input.released = 0;
            while let Some(&e) = self.pending.get(read).filter(|e| e.sample <= sample) {
                self.input.push(e);
                read += 1;
            }
            let tick = Tick {
                index,
                sample,
                buttons: self.input,
                events: &self.pending[first..read],
            };
            self.flow = self.game.tick(&mut self.world, tick, &mut self.audio);
        });
        self.pending.drain(..read);
        if !self.presenting {
            self.recorder.add_substep(skipped.elapsed_ns());
            return self.flow;
        }
        let simulation_ns = simulation.elapsed_ns();
        let (mut scene_ns, mut ui_ns) = (0, 0);
        if self.flow == Flow::Present && self.rendering {
            let t = Timer::start(recording);
            self.game.prepare_render(&self.world, self.clock.alpha());
            scene_ns = t.elapsed_ns();
            if let Some(c) = &mut self.canvas {
                let t = Timer::start(recording);
                self.game.draw(&self.world, self.clock.alpha(), c);
                ui_ns = t.elapsed_ns();
            }
        }
        if recording && self.flow == Flow::Present {
            let mut d = Detail {
                tick: self.clock.tick(),
                sample: ns_to_samples(self.elapsed),
                simulation_ns,
                scene_ns,
                ui_ns,
                audio_bytes: self.audio.resident_bytes() as u64,
                view_bytes: self.canvas.as_ref().map_or(0, |c| c.resident_bytes()) as u64,
                ..Default::default()
            };
            let mut frame = self.game.picture();
            if let Some(canvas) = &self.canvas {
                frame.overlay = Some(canvas.texture());
            }
            #[cfg(feature = "3d")]
            {
                d.map_bytes = frame.surface.map_or(0, |m| m.resident_bytes()) as u64;
                d.environment_bytes = frame.environment.map_or(0, |m| m.resident_bytes()) as u64;
                d.vertex_bytes = frame.world.map_or(0, |(_, v)| size_of_val(v)) as u64;
                d.view_bytes += d.map_bytes + d.environment_bytes + d.vertex_bytes;
            }
            self.game.profile(&mut d);
            if let Some(allocations) = allocations {
                allocations.finish(&mut d);
            }
            self.recorder.record(d, Some(frame));
        }
        self.flow
    }
    fn picture(&self) -> Picture<'_> {
        if !self.rendering {
            return Picture::default();
        }
        let mut frame = self.game.picture();
        if let Some(c) = &self.canvas {
            frame.overlay = Some(c.texture());
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::samples_to_ns;
    use audio::Profile;
    #[derive(Default)]
    struct Counter(Vec<(u64, bool, bool, u64)>);
    impl Game for Counter {
        fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
            self.0.push((
                t.index,
                t.buttons.pressed(Action::Lane0),
                t.buttons.released(Action::Lane0),
                t.events.first().map_or(0, |e| e.sample),
            ));
            Flow::Present
        }
        fn draw(&self, _: &World, _: f32, _: &mut Canvas) {
            panic!("headless must never draw")
        }
    }
    #[test]
    fn profiling_follows_submissions_even_when_drawable_is_missing() {
        let (mut app, _) = Runtime::new(
            Counter::default(),
            World::default(),
            Mixer::new(Profile::Basic),
            None,
        );
        app.enable_profile(3, Some(1)).unwrap();
        for (i, present) in [false, true, false, false, true, true]
            .into_iter()
            .enumerate()
        {
            app.set_presenting(present);
            assert_eq!(
                app.update(samples_to_ns(i as u64 * 800), &[]),
                Flow::Present
            );
        }
        assert_eq!(app.tick_count(), 5);
        let (rows, frame) = app.take_profile();
        assert_eq!(rows.iter().map(|r| r.tick).collect::<Vec<_>>(), [1, 4, 5]);
        let capture = frame.unwrap();
        assert_eq!((capture.index, capture.sample), (1, 3200));
    }
    #[cfg(feature = "3d")]
    #[test]
    fn world_and_overlay_are_independently_optional() {
        struct Demo(scene::Stage, scene::EngineScene);
        impl Game for Demo {
            fn tick(&mut self, _: &mut World, _: Tick<'_>, _: &mut AudioControl) -> Flow {
                Flow::Present
            }
            fn prepare_render(&mut self, _: &World, _: f32) {
                self.1 = self.0.frame(0., 0., 16. / 9., false);
            }
            fn picture(&self) -> Picture<'_> {
                Picture {
                    overlay: None,
                    world: Some((&self.1, self.0.vertices())),
                    surface: Some(self.0.surface_maps()),
                    environment: None,
                }
            }
        }
        for overlay in [false, true] {
            let (mut rt, _) = Runtime::new(
                Demo(Default::default(), Default::default()),
                World::default(),
                Mixer::new(Profile::Basic),
                overlay.then(|| Canvas::new(32, 18).unwrap()),
            );
            rt.set_rendering(true);
            rt.update(0, &[]);
            let p = rt.picture();
            assert_eq!(p.overlay.is_some(), overlay);
            assert!(p.world.unwrap().0.vertex_count > 0 && p.surface.is_some());
            rt.set_rendering(false);
            assert!(rt.picture().world.is_none() && rt.picture().overlay.is_none());
        }
    }
    #[test]
    fn distributes_inputs_across_catch_up_ticks() {
        let (mut rt, _) = Runtime::new(
            Counter::default(),
            World::default(),
            Mixer::new(Profile::Basic),
            None,
        );
        rt.update(0, &[]);
        rt.update(
            samples_to_ns(2400),
            &[
                Input::new(samples_to_ns(999), Action::Lane0, true),
                Input::new(samples_to_ns(1030), Action::Lane0, false),
            ],
        );
        assert_eq!(
            rt.game.0,
            [
                (1, false, false, 0),
                (2, true, true, 999),
                (3, false, false, 0)
            ]
        );
        let gap = 3600 * 1_000_000_000;
        rt.update(
            gap + samples_to_ns(3200),
            &[
                Input::new(samples_to_ns(2400), Action::Suspend, true),
                Input::new(gap + samples_to_ns(2400), Action::Resume, true),
            ],
        );
        assert_eq!(rt.tick_count(), 4);
    }
}
