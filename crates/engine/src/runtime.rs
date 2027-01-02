//! A small fixed-timestep runner for Rust games. Implement the Game trait or use
//! the lower-level host::Application directly (e.g. for an audio-master clock).
use crate::{
    actions::{ActionChange, PhysicalInput, TimedActionChange, FULL_SCALE},
    diagnostics::{Allocations, Detail, FrameCapture, Marker, Recorder, Timer, Zones},
    graphics::Canvas,
    host::{Action, Application, Cursor, Flow, Input, Picture, UiInput},
    time::{ns_to_samples, samples_to_ns, FixedClock, SAMPLES_PER_TICK},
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
    /// Host monotonic time of this update, on the same axis as `Playback::playback_ns`.
    /// `audio.playback()?.sample_at(time_ns)` is the song sample audible now; `Playback::sample`
    /// alone leads it by the render-ahead and output latency. Catch-up ticks in one update
    /// share this value, and it differs between a live run and its replay.
    pub time_ns: u64,
    pub buttons: Buttons,
    pub events: &'a [GameEvent],
    pub ui: &'a [UiInput],
    /// Ordered physical events for games that opt in. Includes legacy fallback events.
    pub physical: &'a [PhysicalInput],
    /// Mapped changes when replaying normalized input. Some(empty) still means replay.
    pub replayed_actions: Option<&'a [ActionChange]>,
}
pub trait Game {
    fn tick(&mut self, world: &mut World, time: Tick<'_>, audio: &mut AudioControl) -> Flow;
    /// Request physical keyboard, pointer and gamepad events instead of legacy gameplay buttons.
    /// Return false from `pointer_captured` to also receive the absolute cursor as
    /// `PhysicalInput::Pointer`, in `render_resolution` coordinates (without one,
    /// the canvas size). Touch contacts arrive in the same coordinates.
    fn physical_input(&self) -> bool {
        false
    }
    /// Report the ordered changes consumed by the game during its last tick.
    fn action_changes(&self) -> &[ActionChange] {
        &[]
    }
    /// Prepare any 3D vertices, materials or custom overlay before presentation.
    /// Rendering hooks are skipped for headless instances.
    fn prepare_render(&mut self, _world: &World, _alpha: f32) {}
    fn picture(&self) -> Picture<'_> {
        Picture::default()
    }
    /// Return the cursor to display in the game window on Windows and macOS.
    fn cursor(&self) -> Cursor {
        Cursor::Arrow
    }
    /// Return false to release mouse look and receive normal pointer events.
    /// This applies to interactive Windows and macOS hosts with mouse look enabled.
    fn pointer_captured(&self) -> bool {
        true
    }
    /// Set a live macOS or Windows game's internal render extent. Sizes and
    /// canvas shape are documented on `Application::render_resolution`.
    fn render_resolution(&self) -> Option<(u32, u32)> {
        None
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

/// Ticks one update may catch up by default. See [`Runtime::set_max_catch_up`].
pub const DEFAULT_MAX_CATCH_UP: u32 = 4;

pub struct Runtime<G> {
    #[cfg(feature = "3d")]
    configured_scene: Option<scene::EngineScene>,
    pub game: G,
    pub world: World,
    pub audio: AudioControl,
    canvas: Option<Canvas>,
    rendering: bool,
    clock: FixedClock,
    previous: Option<u64>,
    elapsed: u64,
    max_catch_up: Option<u32>,
    suspended: bool,
    input: Buttons,
    pending: Vec<GameEvent>,
    pending_physical: Vec<(u64, PhysicalInput)>,
    tick_physical: Vec<PhysicalInput>,
    action_replay: Option<Vec<TimedActionChange>>,
    replay_read: usize,
    tick_replay: Vec<ActionChange>,
    action_recording: Option<Vec<TimedActionChange>>,
    ui_density: u16,
    pending_ui: Vec<(u64, UiInput)>,
    tick_ui: Vec<UiInput>,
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
                #[cfg(feature = "3d")]
                configured_scene: None,
                rendering: canvas.is_some(),
                canvas,
                clock: FixedClock::default(),
                previous: None,
                elapsed: 0,
                max_catch_up: Some(DEFAULT_MAX_CATCH_UP),
                suspended: false,
                input: Buttons::default(),
                pending: Vec::new(),
                pending_physical: Vec::new(),
                tick_physical: Vec::new(),
                action_replay: None,
                replay_read: 0,
                tick_replay: Vec::new(),
                action_recording: None,
                ui_density: 0,
                pending_ui: Vec::new(),
                tick_ui: Vec::new(),
                flow: Flow::Present,
                presenting: true,
                recorder: Recorder::default(),
            },
            render,
        )
    }
    /// Opt in to timed host UI input and overlay resizing. Set Options::ui on
    /// the native host too. Headless games receive the same logical sizes.
    pub fn enable_ui(&mut self, density: u16) {
        assert!((1..=8).contains(&density));
        self.ui_density = density;
    }
    /// Supply ordered normalized changes before the first update.
    /// An empty list enables replay mode with all actions initially neutral.
    pub fn set_action_replay(
        &mut self,
        changes: Vec<TimedActionChange>,
    ) -> Result<(), &'static str> {
        if self.previous.is_some() {
            return Err("action replay must be configured before the first update");
        }
        if changes.iter().any(|e| e.change.value < -FULL_SCALE)
            || changes
                .windows(2)
                .any(|pair| pair[0].sample > pair[1].sample)
        {
            return Err("action replay changes must be normalized and sorted by sample");
        }
        self.action_replay = Some(changes);
        Ok(())
    }

    /// Whether every queued normalized change has reached a game tick.
    pub fn action_replay_complete(&self) -> bool {
        self.action_replay
            .as_ref()
            .is_none_or(|changes| self.replay_read == changes.len())
    }

    /// Record mapped changes at tick boundaries, starting with the next tick.
    /// Start from a fresh game state for a standalone replay.
    pub fn start_action_recording(&mut self) {
        self.action_recording = Some(Vec::new());
    }

    /// Stop recording and return the changes collected so far.
    pub fn take_action_recording(&mut self) -> Vec<TimedActionChange> {
        self.action_recording.take().unwrap_or_default()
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
    /// Limit the ticks one update runs after a slow frame or a stall. Time past
    /// the limit is skipped, so the game slows down instead of each late frame
    /// making the next one later. `Tick::sample` then trails the host clock:
    /// a game that follows music should read `audio.playback()`. `None` runs
    /// every tick.
    pub fn set_max_catch_up(&mut self, ticks: Option<u32>) {
        self.max_catch_up = ticks.map(|ticks| ticks.max(1));
    }
    /// Forget the time before the last `max_catch_up` ticks up to `now`.
    fn skip_stall(&mut self, now: u64) {
        let (Some(ticks), Some(previous), false) =
            (self.max_catch_up, self.previous, self.suspended)
        else {
            return;
        };
        let most = samples_to_ns(u64::from(ticks) * SAMPLES_PER_TICK);
        let excess = now.saturating_sub(previous).saturating_sub(most);
        self.previous = Some(previous.saturating_add(excess));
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
    fn physical_input(&self) -> bool {
        self.game.physical_input()
    }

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
        self.skip_stall(now);
        let physical = self.game.physical_input() && self.action_replay.is_none();
        let extent = physical
            .then(|| {
                let canvas = || self.canvas.as_ref().map(Canvas::logical_size);
                self.game.render_resolution().or_else(canvas)
            })
            .flatten()
            .unwrap_or_default();
        for event in events {
            if physical && !self.suspended {
                if let Some(input) = event
                    .physical()
                    .or_else(|| event.pointer(extent.0, extent.1))
                {
                    self.advance_to(event.time_ns.min(now));
                    self.pending_physical
                        .push((ns_to_samples(self.elapsed), input));
                }
                if let Some(motion) = event.physical_motion() {
                    self.advance_to(event.time_ns.min(now));
                    let sample = ns_to_samples(self.elapsed);
                    self.pending_physical
                        .extend(motion.map(|input| (sample, input)));
                }
            }
            if self.ui_density != 0 && !self.suspended {
                if let Some(ui) = event.ui() {
                    self.advance_to(event.time_ns.min(now));
                    self.pending_ui.push((ns_to_samples(self.elapsed), ui));
                    continue;
                }
            }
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
                    self.pending_ui.clear();
                    self.pending_physical.clear();
                    if physical {
                        self.pending_physical
                            .push((ns_to_samples(self.elapsed), PhysicalInput::Reset));
                    }
                    if self.ui_density != 0 {
                        self.pending_ui
                            .push((ns_to_samples(self.elapsed), UiInput::Cancel));
                    }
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
                _ if !self.suspended => {
                    let sample = ns_to_samples(self.elapsed);
                    let down = event.pressed != 0;
                    self.pending.push(GameEvent {
                        action: key,
                        down,
                        sample,
                    });
                    if physical {
                        self.pending_physical
                            .push((sample, PhysicalInput::legacy(key as u32, down)));
                    }
                }
                _ => {}
            }
        }
        self.advance_to(now);
        let mut ui_read = 0;
        let mut physical_read = 0;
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
            self.tick_ui.clear();
            while let Some(&(_, mut ui)) = self.pending_ui.get(ui_read).filter(|e| e.0 <= sample) {
                ui_read += 1;
                if let UiInput::Resize { width, height } = ui {
                    // Keep the native overlay within the host's pixel budget.
                    if u32::from(width) * u32::from(height) > 2560 * 1440
                        || width > 16384
                        || height > 16384
                    {
                        continue;
                    }
                    let density = self.ui_density;
                    let width = (width / density).max(1);
                    let height = (height / density).max(1);
                    if let Some(canvas) = &mut self.canvas {
                        if canvas.width() != u32::from(width * density)
                            || canvas.height() != u32::from(height * density)
                        {
                            let Some(resized) =
                                Canvas::scaled(width.into(), height.into(), density.into())
                            else {
                                self.flow = Flow::Error;
                                return;
                            };
                            *canvas = resized;
                        }
                    }
                    ui = UiInput::Resize { width, height };
                }
                self.tick_ui.push(ui);
            }
            self.tick_physical.clear();
            while let Some(&(_, input)) = self
                .pending_physical
                .get(physical_read)
                .filter(|e| e.0 <= sample)
            {
                physical_read += 1;
                self.tick_physical.push(input);
            }
            self.tick_replay.clear();
            if let Some(replay) = &self.action_replay {
                while let Some(event) = replay.get(self.replay_read).filter(|e| e.sample <= sample)
                {
                    self.replay_read += 1;
                    self.tick_replay.push(event.change);
                }
            }
            let tick = Tick {
                physical: &self.tick_physical,
                replayed_actions: self
                    .action_replay
                    .as_ref()
                    .map(|_| self.tick_replay.as_slice()),
                ui: &self.tick_ui,
                index,
                sample,
                time_ns: now,
                buttons: self.input,
                events: &self.pending[first..read],
            };
            self.flow = self.game.tick(&mut self.world, tick, &mut self.audio);
            if let Some(recording) = &mut self.action_recording {
                recording.extend(
                    self.game
                        .action_changes()
                        .iter()
                        .map(|&change| TimedActionChange { sample, change }),
                );
            }
        });
        self.pending.drain(..read);
        self.pending_ui.drain(..ui_read);
        self.pending_physical.drain(..physical_read);
        if !self.presenting {
            self.recorder.add_substep(skipped.elapsed_ns());
            return self.flow;
        }
        let simulation_ns = simulation.elapsed_ns();
        let (mut scene_ns, mut ui_ns) = (0, 0);
        if self.flow == Flow::Present && self.rendering {
            let t = Timer::start(recording);
            self.game.prepare_render(&self.world, self.clock.alpha());
            #[cfg(feature = "3d")]
            {
                self.configured_scene = self.world.aa.and_then(|mode| {
                    let mut scene = *self.game.picture().world?.0;
                    scene.set_anti_aliasing(mode);
                    Some(scene)
                });
            }
            scene_ns = t.elapsed_ns();
            if let Some(c) = &mut self.canvas {
                let t = Timer::start(recording);
                // Some hosts draw the commands on the GPU.
                c.set_deferred(crate::host::gpu_quads());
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
            #[cfg(feature = "3d")]
            if let (Some(scene), Some((_, vertices))) = (&self.configured_scene, frame.world) {
                frame.world = Some((scene, vertices));
            }
            if let Some(canvas) = &self.canvas {
                frame.overlay = Some(canvas.texture());
                frame.quads = canvas.quads();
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
    fn cursor(&self) -> Cursor {
        self.game.cursor()
    }
    fn pointer_captured(&self) -> bool {
        self.game.pointer_captured()
    }
    fn render_resolution(&self) -> Option<(u32, u32)> {
        self.game.render_resolution()
    }
    fn picture(&self) -> Picture<'_> {
        if !self.rendering {
            return Picture::default();
        }
        let mut frame = self.game.picture();
        #[cfg(feature = "3d")]
        if let (Some(scene), Some((_, vertices))) = (&self.configured_scene, frame.world) {
            frame.world = Some((scene, vertices));
        }
        if let Some(c) = &self.canvas {
            frame.overlay = Some(c.texture());
            frame.quads = c.quads();
        }
        frame
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::samples_to_ns;
    use audio::Profile;
    #[test]
    fn application_reads_the_current_game_render_resolution() {
        struct Probe(Option<(u32, u32)>);
        impl Game for Probe {
            fn tick(&mut self, _: &mut World, _: Tick<'_>, _: &mut AudioControl) -> Flow {
                self.0 = Some((3840, 2160));
                Flow::Present
            }

            fn render_resolution(&self) -> Option<(u32, u32)> {
                self.0
            }
        }

        let (mut app, _) = Runtime::new(
            Probe(None),
            World::default(),
            Mixer::new(Profile::Basic),
            None,
        );
        assert_eq!(app.render_resolution(), None);
        assert_eq!(app.update(0, &[]), Flow::Present);
        assert_eq!(app.update(samples_to_ns(1600), &[]), Flow::Present);
        assert_eq!(app.render_resolution(), Some((3840, 2160)));
        assert!(app.picture().overlay.is_none());
    }

    #[test]
    fn ticks_carry_the_host_time_of_their_update() {
        #[derive(Default)]
        struct Probe(Vec<u64>);
        impl Game for Probe {
            fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
                self.0.push(t.time_ns);
                Flow::Present
            }
        }
        let (mut app, _) = Runtime::new(
            Probe::default(),
            World::default(),
            Mixer::new(Profile::Basic),
            None,
        );
        // A nonzero origin, as a real host clock has.
        let start = 7_000_000_000;
        app.update(start, &[]);
        app.game.0.clear();
        let now = start + samples_to_ns(1600);
        app.update(now, &[]);
        assert!(app.game.0.len() > 1);
        assert!(app.game.0.iter().all(|&time| time == now));
    }

    #[test]
    fn absolute_pointer_uses_the_render_resolution() {
        struct Probe(Option<(u32, u32)>, Vec<PhysicalInput>);
        impl Game for Probe {
            fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
                self.1.extend_from_slice(t.physical);
                Flow::Present
            }
            fn physical_input(&self) -> bool {
                true
            }
            fn render_resolution(&self) -> Option<(u32, u32)> {
                self.0
            }
        }
        let event = |code, pressed| Input {
            time_ns: 1,
            code,
            pressed,
        };
        // The canvas size applies only without a render resolution.
        for (resolution, center) in [(Some((1920, 1080)), (960, 540)), (None, (320, 180))] {
            let (mut app, _) = Runtime::new(
                Probe(resolution, Vec::new()),
                World::default(),
                Mixer::new(Profile::Basic),
                Canvas::scaled(640, 360, 2),
            );
            app.update(0, &[]);
            app.update(
                1,
                &[
                    event(0x0207_0000, 32768 | (32768 << 16)),
                    event(0x0201_0000, 1),
                    event(0x0208_0000, 0),
                ],
            );
            app.update(samples_to_ns(1600), &[]);
            let (x, y) = center;
            assert_eq!(
                app.game.1,
                [
                    PhysicalInput::Pointer { x, y },
                    event(0x0201_0000, 1).physical().unwrap(),
                    PhysicalInput::PointerLeft,
                ]
            );
        }
    }

    #[test]
    fn ui_input_follows_the_tick_clock_and_resizes_logical_space() {
        #[derive(Default)]
        struct Probe(Vec<UiInput>);
        impl Game for Probe {
            fn tick(&mut self, _: &mut World, t: Tick<'_>, _: &mut AudioControl) -> Flow {
                self.0.extend_from_slice(t.ui);
                Flow::Present
            }
        }
        let (mut app, _) = Runtime::new(
            Probe::default(),
            World::default(),
            Mixer::new(Profile::Basic),
            Canvas::new(1, 1),
        );
        app.enable_ui(2);
        app.update(0, &[]);
        let event = |code, pressed| Input {
            time_ns: 1,
            code,
            pressed,
        };
        app.update(
            1,
            &[
                event(0x1000009, 960 | (720 << 16)),
                event(0x1000301, 121 | (345 << 16)),
                event(0x1000004, 1),
                event(0x1000008, 1),
            ],
        );
        assert!(app.game.0.is_empty());
        app.update(samples_to_ns(1600), &[]);
        assert_eq!(
            app.game.0,
            [
                UiInput::Resize {
                    width: 480,
                    height: 360
                },
                UiInput::Pointer {
                    id: 3,
                    phase: crate::host::PointerPhase::Down,
                    x: 121,
                    y: 345
                },
                UiInput::Navigate(crate::host::Direction::Left),
                UiInput::Activate
            ]
        );
        assert_eq!(
            app.picture().overlay.unwrap().bounds(),
            crate::graphics::Rect::new(0, 0, 960, 720)
        );
    }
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
                    quads: None,
                    overlay: None,
                    world: Some((&self.1, self.0.vertices())),
                    surface: Some(self.0.surface_maps()),
                    environment: None,
                    ..Default::default()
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
            use scene::AntiAliasing::*;
            for mode in [Msaa4x, Fxaa, Msaa2x, Off] {
                rt.world.set_anti_aliasing(mode);
                for _ in 0..2 {
                    rt.update(0, &[]);
                    assert_eq!(rt.picture().world.unwrap().0.anti_aliasing(), mode);
                }
            }
            rt.set_rendering(false);
            assert!(rt.picture().world.is_none() && rt.picture().overlay.is_none());
        }
    }
    #[test]
    fn a_stall_catches_up_only_so_far() {
        let (mut rt, _) = Runtime::new(
            Counter::default(),
            World::default(),
            Mixer::new(Profile::Basic),
            None,
        );
        rt.update(0, &[]);
        let second = 1_000_000_000;
        rt.update(second, &[]);
        assert_eq!(rt.tick_count(), u64::from(DEFAULT_MAX_CATCH_UP));
        // Time carries on from there instead of owing the rest.
        rt.update(second + samples_to_ns(800), &[]);
        assert_eq!(rt.tick_count(), u64::from(DEFAULT_MAX_CATCH_UP) + 1);
        rt.set_max_catch_up(None);
        rt.update(2 * second + samples_to_ns(800), &[]);
        assert_eq!(rt.tick_count(), u64::from(DEFAULT_MAX_CATCH_UP) + 61);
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
