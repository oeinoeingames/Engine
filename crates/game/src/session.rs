use crate::{
    music::Sound, view::View, Button, Check, Content, Event, Failure, Replay, Save, Screen,
    Simulation, Snapshot,
};
use alloc::{boxed::Box, string::String};
use engine::{
    audio::AudioRenderer,
    diagnostics::{Allocations, Detail, FrameCapture, Recorder, Timer},
    host::{Action, Application, Flow, Input, Picture},
    progress::RenderResolution,
    time::ns_to_samples,
};

pub type SaveWriter<'a> = Box<dyn FnMut(&Save) -> Result<(), String> + 'a>;
type ResolutionWriter<'a> = Box<dyn FnMut(RenderResolution) -> Result<(), String> + 'a>;

struct DisplaySettings<'a> {
    current: RenderResolution,
    draft: Option<usize>,
    write: ResolutionWriter<'a>,
    write_failed: bool,
}

impl DisplaySettings<'_> {
    fn input(&mut self, screen: Screen, action: Action) -> bool {
        let presets = RenderResolution::PRESETS;
        if let Some(index) = &mut self.draft {
            match action {
                Action::Lane0 => *index = index.saturating_sub(1),
                Action::Lane3 => *index = (*index + 1).min(presets.len() - 1),
                Action::Confirm => {
                    let resolution = presets[*index];
                    self.write_failed =
                        resolution != self.current && (self.write)(resolution).is_err();
                    if !self.write_failed {
                        self.current = resolution;
                        self.draft = None;
                    }
                }
                Action::Back => self.draft = None,
                Action::Quit | Action::Suspend | Action::Resume => return false,
                _ => {}
            }
            true
        } else if matches!(screen, Screen::Title | Screen::Paused) && action == Action::Lane3 {
            self.draft = presets.iter().position(|&preset| preset == self.current);
            self.write_failed = false;
            true
        } else {
            false
        }
    }
}

/// A complete game run. Scripted runs use a virtual clock. Live runs record the
/// presentation-clock sample used for each input, independent of display rate.
pub struct Session<'a> {
    sim: Simulation,
    source: crate::RecordingInfo,
    sound: Sound<'a>,
    view: Option<View<'a>>,
    script: Option<Replay>,
    next_event: usize,
    next_check: usize,
    origin_ns: Option<u64>,
    suspended_at: Option<u64>,
    last_ns: u64,
    finished: bool,
    recording: Option<Replay>,
    recording_limit: usize,
    pub failure: Option<Failure>,
    pub save_error: Option<String>,
    pub save_writer: Option<SaveWriter<'a>>,
    pub hide_ui: bool,
    display_settings: Option<DisplaySettings<'a>>,
    presenting: bool,
    recorder: Recorder,
    stream_ns: u64,
}
impl<'a> Session<'a> {
    pub fn new(
        mut content: Content<'a>,
        saved: &[u8],
        seed: u64,
        script: Option<Replay>,
        graphics: bool,
    ) -> Result<(Self, AudioRenderer), &'static str> {
        if let Some(info) = script.as_ref().and_then(|r| r.source.as_ref()) {
            content.config.offset_samples = info.offset_samples;
        }
        content.validate()?;
        let source = content.recording_info();
        if script
            .as_ref()
            .and_then(|r| r.source.as_ref())
            .is_some_and(|info| info.music_id != source.music_id)
        {
            return Err("replay was recorded with different music");
        }
        let required = content.required_bytes();
        let limit = content.config.budget_mib as usize * engine::memory::MIB;
        let chart_id = content.chart_id();
        if let Some(replay) = script.as_ref() {
            replay.validate(chart_id)?;
        }
        let seed = script.as_ref().map_or(seed, |r| r.seed);
        let sim = Simulation::new(&content.config, content.chart, Save::load(saved, chart_id))?;
        let (sound, audio) = Sound::new(
            &content.config,
            sim.chart.duration,
            sim.chart.beat(),
            content.music,
        );
        let view = graphics.then(|| {
            View::new(
                content.config.title,
                seed,
                limit,
                required,
                content.background,
                content.visual,
                content.config.animation,
            )
        });
        Ok((
            Self {
                sim,
                source,
                sound,
                view,
                script,
                next_event: 0,
                next_check: 0,
                origin_ns: None,
                suspended_at: None,
                last_ns: 0,
                finished: false,
                recording: None,
                recording_limit: 0,
                failure: None,
                save_error: None,
                save_writer: None,
                hide_ui: false,
                display_settings: None,
                presenting: true,
                recorder: Recorder::default(),
                stream_ns: 0,
            },
            audio,
        ))
    }
    pub fn recording_info(&self) -> &crate::RecordingInfo {
        &self.source
    }
    pub fn record(&mut self, seed: u64) {
        self.record_limited(seed, usize::MAX);
    }
    /// Drop an incomplete capture on overflow. Gameplay continues and a prior
    /// complete trace on disk is never replaced by a partial recording.
    pub fn record_limited(&mut self, seed: u64, max_events: usize) {
        self.recording_limit = max_events;
        let mut replay = Replay::empty(0, seed);
        replay.chart_id = Some(self.sim.save.chart_id);
        replay.source = Some(self.source.clone());
        self.recording = Some(replay);
    }
    pub fn take_recording(&mut self) -> Option<Replay> {
        let mut replay = self.recording.take()?;
        let s = self.sim.state;
        replay.duration = s.sample;
        replay.checks.push(Check {
            sample: s.sample,
            screen: Some(s.screen),
            score: Some(s.score),
            miss: Some(s.miss),
            perfect: Some(s.perfect),
            good: Some(s.good),
            combo: Some(s.combo),
            ..Check::default()
        });
        Some(replay)
    }
    /// Last acknowledged presentation-time anchor, excluding stale transports.
    pub fn playback(&self) -> Option<engine::audio::Playback> {
        self.sound.playback()
    }
    pub fn snapshot(&self) -> Snapshot {
        self.sim.snapshot()
    }
    pub fn checks_run(&self) -> usize {
        self.next_check
    }
    pub fn save(&self) -> Save {
        self.sim.save()
    }
    pub fn audio_underruns(&self) -> u64 {
        self.sound.underruns()
    }
    pub fn rejected_commands(&self) -> u64 {
        self.sound.rejected
    }
    pub fn cache_stats(&self) -> (usize, usize, u64) {
        self.view.as_ref().map_or((0, 0, 0), View::cache_stats)
    }
    pub fn memory_sample(&mut self, sample: engine::memory::MemorySample) {
        if let Some(view) = &mut self.view {
            view.memory(sample);
        }
    }
    pub fn view_bytes(&self) -> usize {
        self.view.as_ref().map_or(0, View::bytes)
    }
    /// Enable desktop player settings for a live session.
    pub fn enable_render_settings(
        &mut self,
        current: RenderResolution,
        write: impl FnMut(RenderResolution) -> Result<(), String> + 'a,
    ) {
        if self.view.is_some() && self.script.is_none() {
            self.display_settings = Some(DisplaySettings {
                current,
                draft: None,
                write: Box::new(write),
                write_failed: false,
            });
        }
    }
    fn render_settings(&self) -> crate::view::RenderSettings {
        let Some(settings) = &self.display_settings else {
            return crate::view::RenderSettings::Hidden;
        };
        match settings.draft {
            Some(index) => crate::view::RenderSettings::Editing {
                preset: RenderResolution::PRESETS[index],
                write_failed: settings.write_failed,
            },
            None => crate::view::RenderSettings::Available,
        }
    }
    /// Show a silent video behind the notes, timed by the song. Returns false,
    /// and keeps the still background, without graphics or a usable decoder.
    pub fn set_video(&mut self, path: &core::ffi::CStr) -> bool {
        self.view.as_mut().is_some_and(|view| view.set_video(path))
    }
    /// Show frame timing and decoder figures at the top of the screen.
    pub fn set_frame_graph(&mut self, enabled: bool) {
        if let Some(view) = &mut self.view {
            view.set_frame_graph(enabled);
        }
    }
    pub fn draw(&mut self) {
        let settings = self.render_settings();
        if let Some(view) = &mut self.view {
            view.draw(&self.sim, self.hide_ui, settings, None)
        }
    }
    /// Enable bounded update profiling. Set virtual_clock for hosts issuing extra
    /// updates at sub-frame input boundaries, such as offscreen Metal.
    pub fn enable_profile(
        &mut self,
        capacity: usize,
        selected: Option<usize>,
        virtual_clock: bool,
    ) -> Result<(), &'static str> {
        self.recorder = Recorder::new(capacity, selected, virtual_clock)?;
        Ok(())
    }
    pub fn take_profile(&mut self) -> (alloc::vec::Vec<Detail>, Option<FrameCapture>) {
        core::mem::take(&mut self.recorder).finish()
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    fn advance(&mut self, target: u64) {
        let old = self.sim.state.screen;
        self.sim.advance(target);
        self.sound
            .transition(old, self.sim.state.screen, self.sim.state.song_sample);
        if self.sim.dirty {
            if let Some(write) = &mut self.save_writer {
                if let Err(e) = write(&self.sim.save) {
                    self.save_error = Some(e)
                }
            }
            self.sim.dirty = false;
        }
    }
    fn submit(&mut self, event: Event) {
        self.advance(event.sample);
        if let Some(replay) = &mut self.recording {
            if replay.events.len() >= self.recording_limit || replay.events.try_reserve(1).is_err()
            {
                self.recording = None;
            } else {
                replay.events.push(event);
            }
        }
        let old = self.sim.state.screen;
        let hit = self.sim.apply(event);
        self.sound
            .transition(old, self.sim.state.screen, self.sim.state.song_sample);
        if hit.is_some() {
            self.sound
                .hit(event.action.lane().unwrap(), self.sim.state.song_sample);
        }
    }
    /// Consume all inputs at a sample before checking its state. No frame quantization.
    pub fn advance_script(&mut self, until: u64) -> Flow {
        if self.finished {
            return Flow::Stop;
        }
        let Some(duration) = self.script.as_ref().map(|r| r.duration) else {
            return Flow::Error;
        };
        let until = until.min(duration);
        loop {
            let r = self.script.as_ref().unwrap();
            let event = r.events.get(self.next_event).copied();
            let check = r.checks.get(self.next_check).copied();
            let e = event.map_or(u64::MAX, |e| e.sample);
            let c = check.map_or(u64::MAX, |c| c.sample);
            if e.min(c) > until {
                break;
            }
            if e <= c {
                self.submit(event.unwrap());
                self.next_event += 1;
                if self.sim.quit
                    && (e < duration
                        || self.next_event < self.script.as_ref().unwrap().events.len())
                {
                    self.finished = true;
                    self.failure = Some(Failure {
                        sample: e,
                        tick: self.sim.state.tick,
                        field: "quit",
                        expected: "end of replay".into(),
                        actual: "early exit".into(),
                    });
                    return Flow::Error;
                }
            } else {
                self.advance(c);
                self.next_check += 1;
                if let Err(fail) = self.sim.snapshot().check(check.unwrap()) {
                    self.failure = Some(fail);
                    self.finished = true;
                    return Flow::Error;
                }
            }
        }
        self.advance(until);
        let timer = Timer::start(self.recorder.enabled());
        self.sound.service(self.sim.state);
        self.stream_ns = timer.elapsed_ns();
        if self.sound.io_error {
            self.save_error = Some("failed to read streamed PCM".into());
        }
        self.finished = until >= duration || self.sim.quit;
        if self.save_error.is_some() {
            Flow::Error
        } else {
            Flow::Present
        }
    }
    fn live_time(&self, ns: u64) -> u64 {
        let s = self.sim.state;
        if s.screen == Screen::Playing {
            let sample = self
                .sound
                .playback()
                .map_or(s.song_sample, |p| p.sample_at(ns).min(p.next_sample));
            s.sample
                .saturating_add(sample.saturating_sub(s.song_sample))
        } else {
            s.sample
                .saturating_add(ns_to_samples(ns.saturating_sub(self.last_ns)))
        }
    }
    fn scripted_host(&mut self, now_ns: u64, events: &[Input]) -> Flow {
        // Hardware inputs must not change a deterministic script. The host can
        // still stop it, or suspend the transport without advancing song time.
        use engine::host::Action;
        for e in events.iter().filter(|e| e.pressed != 0) {
            let time = e.time_ns.min(now_ns).max(self.last_ns);
            match e.action() {
                Some(Action::Quit) => {
                    if !self.finished {
                        self.failure = Some(Failure {
                            sample: self.sim.state.sample,
                            tick: self.sim.state.tick,
                            field: "quit",
                            expected: "end of replay".into(),
                            actual: "host quit".into(),
                        });
                    }
                    return Flow::Stop;
                }
                Some(Action::Suspend) if self.suspended_at.is_none() => {
                    // Rendering and the output device have already stopped. Keep
                    // the script at the last simulated sample, even after sleep.
                    self.suspended_at = Some(self.last_ns);
                    if self.sim.state.screen == Screen::Playing {
                        self.sound.transition(
                            Screen::Playing,
                            Screen::Paused,
                            self.sim.state.song_sample,
                        );
                    }
                }
                Some(Action::Resume) => {
                    if let Some(start) = self.suspended_at.take() {
                        self.origin_ns = self
                            .origin_ns
                            .map(|ns| ns.saturating_add(time.saturating_sub(start)));
                        if self.sim.state.screen == Screen::Playing {
                            self.sound.transition(
                                Screen::Paused,
                                Screen::Playing,
                                self.sim.state.song_sample,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        self.last_ns = now_ns;
        if self.suspended_at.is_some() {
            return Flow::Present;
        }
        self.advance_script(ns_to_samples(
            now_ns.saturating_sub(self.origin_ns.unwrap()),
        ))
    }
    fn live(&mut self, now: u64, events: &[Input]) -> Flow {
        for input in events {
            if input.pressed == 0 {
                continue;
            }
            let Some(action) = input.action() else {
                continue;
            };
            if !self.hide_ui
                && self
                    .display_settings
                    .as_mut()
                    .is_some_and(|settings| settings.input(self.sim.state.screen, action))
            {
                continue;
            }
            let Ok(action) = Button::try_from(action) else {
                continue;
            };
            let ns = input.time_ns.min(now).max(self.last_ns);
            self.submit(Event {
                sample: self.live_time(ns),
                action,
            });
            if !matches!(self.sim.state.screen, Screen::Title | Screen::Paused) {
                if let Some(settings) = &mut self.display_settings {
                    settings.draft = None;
                }
            }
            self.last_ns = ns;
            if self.sim.quit {
                // The recorded duration ends at the input timestamp, even if
                // the native frame and later queued events are several ms late.
                self.finished = true;
                return if self.save_error.is_some() {
                    Flow::Error
                } else {
                    Flow::Stop
                };
            }
        }
        self.advance(self.live_time(now));
        self.last_ns = now;
        let timer = Timer::start(self.recorder.enabled());
        self.sound.service(self.sim.state);
        self.stream_ns = timer.elapsed_ns();
        if self.sound.io_error {
            self.save_error = Some("failed to read streamed PCM".into());
        }
        if self.save_error.is_some() {
            Flow::Error
        } else {
            Flow::Present
        }
    }
}
impl Application for Session<'_> {
    fn render_resolution(&self) -> Option<(u32, u32)> {
        self.display_settings
            .as_ref()
            .map(|settings| settings.current.dimensions())
    }
    fn set_presenting(&mut self, present: bool) {
        self.presenting = present;
    }
    fn update(&mut self, now_ns: u64, events: &[Input]) -> Flow {
        if self.origin_ns.is_none() {
            self.last_ns = now_ns;
            self.origin_ns = Some(now_ns);
        }
        let enabled = self.recorder.enabled();
        let timer = Timer::start(enabled);
        let allocations = enabled.then(Allocations::read);
        self.stream_ns = 0;
        let flow = if self.script.is_some() {
            self.scripted_host(now_ns, events)
        } else {
            self.live(now_ns, events)
        };
        if flow == Flow::Present && !self.presenting {
            if enabled {
                self.recorder.add_substep(timer.elapsed_ns());
            }
            return flow;
        }
        if flow == Flow::Present {
            if let Some(view) = &mut self.view {
                view.record_frame(now_ns);
            }
            let simulation_ns = timer.elapsed_ns().saturating_sub(self.stream_ns);
            let resources = Timer::start(enabled);
            if self
                .view
                .as_mut()
                .is_some_and(|view| view.poll(self.sim.state.sample))
            {
                self.save_error = Some("host footprint exceeds the configured memory limit".into());
                return Flow::Error;
            }
            if enabled && !self.recorder.substep(now_ns) {
                let state = self.sim.state;
                let mut d = Detail {
                    tick: state.tick,
                    sample: state.sample,
                    simulation_ns,
                    resources_ns: resources.elapsed_ns(),
                    stream_ns: self.stream_ns,
                    audio_bytes: self.sound.resident_bytes() as u64,
                    ..Default::default()
                };
                let settings = self.render_settings();
                if let Some(view) = &mut self.view {
                    view.draw(&self.sim, self.hide_ui, settings, Some(&mut d));
                    view.detail(&mut d);
                }
                if let Some(counts) = allocations {
                    counts.finish(&mut d);
                }
                let capture = if self.recorder.wants_picture() {
                    self.view.as_ref().map(View::picture)
                } else {
                    None
                };
                #[cfg(target_os = "none")]
                let capture =
                    capture.filter(|p| self.view.as_ref().is_some_and(|view| view.capture_fits(p)));
                self.recorder.record(d, capture);
            } else {
                self.draw();
                if enabled {
                    self.recorder.add_substep(timer.elapsed_ns());
                }
            }
        }
        flow
    }
    fn end_sample(&self) -> Option<u64> {
        self.script.as_ref().map(|script| script.duration)
    }
    fn next_event_sample(&self) -> Option<u64> {
        self.script
            .as_ref()?
            .events
            .get(self.next_event)
            .map(|e| e.sample)
    }
    fn picture(&self) -> Picture<'_> {
        self.view
            .as_ref()
            .map_or_else(Picture::default, View::picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{host::Action, time::samples_to_ns};
    fn start() -> (Session<'static>, AudioRenderer) {
        let (mut s, a) = Session::new(Content::demo(), &[], 42, None, false).unwrap();
        let start = Input::new(0, Action::Confirm, true);
        assert_eq!(s.update(0, &[start, start]), Flow::Present);
        (s, a)
    }
    #[test]
    fn render_settings_apply_from_title_and_cancel_without_leaving_pause() {
        use alloc::string::ToString;
        use core::cell::RefCell;
        use engine::{progress, storage::Storage};

        let store = RefCell::new(Storage::memory(1024).unwrap());
        store.borrow_mut().put("score", b"existing score").unwrap();
        let (mut session, _) = Session::new(Content::demo(), &[], 42, None, true).unwrap();
        let settings_store = &store;
        let mut preferences = progress::load_settings(&store.borrow()).value;
        session.enable_render_settings(preferences.render_resolution, move |selected| {
            preferences.render_resolution = selected;
            progress::save_settings(&mut settings_store.borrow_mut(), &preferences)
                .map_err(|error| error.to_string())
        });
        session.record(42);
        let key = |action| Input::new(0, action, true);
        let open = key(Action::Lane3);
        let confirm = key(Action::Confirm);

        assert_eq!(session.render_resolution(), Some((1280, 720)));
        assert_eq!(session.update(0, &[open, open]), Flow::Present);
        assert_eq!(session.render_resolution(), Some((1280, 720)));
        assert_eq!(session.update(0, &[confirm]), Flow::Present);
        assert_eq!(session.snapshot().screen, Screen::Title);
        assert_eq!(session.render_resolution(), Some((1920, 1080)));
        assert_eq!(
            progress::load_settings(&store.borrow())
                .value
                .render_resolution,
            RenderResolution::FullHd
        );
        assert_eq!(
            store.borrow().get("score"),
            Some(b"existing score".as_slice())
        );

        let pause = key(Action::Pause);
        assert_eq!(session.update(0, &[confirm, confirm, pause]), Flow::Present);
        let paused = session.snapshot();
        assert_eq!(paused.screen, Screen::Paused);
        assert_eq!(
            session.update(0, &[open, key(Action::Lane0), key(Action::Back)]),
            Flow::Present
        );
        assert_eq!(session.snapshot(), paused);
        assert_eq!(session.render_resolution(), Some((1920, 1080)));
        let trace = session.take_recording().unwrap();
        assert_eq!(trace.events.len(), 3);
        let (mut replay, _) = Session::new(Content::demo(), &[], 42, Some(trace), false).unwrap();
        assert_eq!(replay.advance_script(0), Flow::Present);
        assert_eq!(replay.snapshot(), paused);
    }
    #[test]
    fn audio_substeps_and_dropped_drawables_preserve_capture_index() {
        let content = Content::demo();
        let play = crate::perfect(&content, 42);
        let (mut app, _) = Session::new(content, &[], 42, Some(play), true).unwrap();
        app.enable_profile(3, Some(1), false).unwrap();
        for (sample, present) in [
            (0, true),
            (143, false),
            (800, false),
            (1600, true),
            (2400, true),
        ] {
            app.set_presenting(present);
            assert_eq!(app.update(samples_to_ns(sample), &[]), Flow::Present);
        }
        let (rows, frame) = app.take_profile();
        assert_eq!(
            rows.iter()
                .map(|r| r.sample)
                .collect::<alloc::vec::Vec<_>>(),
            [0, 1600, 2400]
        );
        let capture = frame.unwrap();
        assert_eq!((capture.index, capture.sample), (1, 1600));
        assert!(capture.overlay.is_some());
    }
    #[test]
    fn quit_before_frame_end_round_trips_at_the_event_sample() {
        let (mut live, _) = Session::new(Content::demo(), &[], 42, None, false).unwrap();
        live.record(42);
        live.update(0, &[]);
        let quit = Input::new(samples_to_ns(137), Action::Quit, true);
        let later = Input::new(samples_to_ns(220), Action::Confirm, true);
        assert_eq!(live.update(samples_to_ns(800), &[quit, later]), Flow::Stop);
        let recording = live.take_recording().unwrap();
        assert_eq!(recording.duration, 137);
        assert_eq!(recording.events.len(), 1);
        let (mut replay, _) =
            Session::new(Content::demo(), &[], 42, Some(recording), false).unwrap();
        assert_eq!(replay.advance_script(800), Flow::Present);
        assert_eq!(replay.snapshot(), live.snapshot());
        assert!(replay.failure.is_none());
    }
    #[test]
    fn scripted_host_freezes_during_sleep_and_allows_controller_exit() {
        let content = Content::demo();
        let play = crate::perfect(&content, 42);
        let (mut s, mut a) = Session::new(content, &[], 42, Some(play), false).unwrap();
        s.update(0, &[]);
        s.update(500_000_000, &[]);
        a.mix(&mut [0.; 1600], 500_000_000);
        let previous = s.snapshot();
        assert_eq!(previous.screen, Screen::Playing);
        let later = 300_000_000_000;
        s.update(later, &[Input::new(later, Action::Suspend, true)]);
        s.update(later + 1, &[Input::new(later + 1, Action::Resume, true)]);
        assert_eq!(s.snapshot(), previous);
        s.update(later + 1_000_001, &[]);
        assert_eq!(s.snapshot().song_sample, 48);
        assert_eq!(
            s.update(
                later + 2_000_000,
                &[Input::new(later + 1_000_001, Action::Quit, true)]
            ),
            Flow::Stop
        );
        assert!(!s.is_finished());
        assert_eq!(s.failure.unwrap().field, "quit");
    }
    #[test]
    fn suspend_does_not_extrapolate_stale_audio() {
        let (mut s, mut a) = start();
        let mut block = [0.; 1600];
        a.mix(&mut block, 0);
        let t = samples_to_ns(800) + 1;
        s.update(t, &[Input::new(t, Action::Suspend, true)]);
        let held = s.snapshot().song_sample;
        let later = t + 300_000_000_000;
        s.update(later, &[Input::new(later, Action::Resume, true)]);
        assert_eq!(s.snapshot().screen, Screen::Playing);
        assert_eq!(s.snapshot().song_sample, held);
        a.mix(&mut block, later);
        s.update(later + t, &[]);
        assert_eq!(s.snapshot().song_sample, 1600);
        assert_eq!(s.snapshot().miss, 0);
    }
    #[test]
    fn resume_requeues_inaudible_tail_at_the_judged_position() {
        let (mut s, mut a) = start();
        let mut block = [0.; 1600];
        a.mix(&mut block, 0);
        let stop = 10_000_000; // 480 samples reached the speaker, 320 were still queued.
        s.update(stop, &[Input::new(stop, Action::Suspend, true)]);
        let resume = stop + 60_000_000_000;
        s.update(resume, &[Input::new(resume, Action::Resume, true)]);
        assert_eq!(s.snapshot().song_sample, 480);
        let mut resumed = [0.; 1600];
        a.mix(&mut resumed, resume);
        assert_eq!(&resumed[..640], &block[960..]);
        s.update(resume + 1_000_000, &[]);
        assert_eq!(s.snapshot().song_sample, 528);
    }

    #[test]
    fn device_gap_cannot_consume_unmixed_frames() {
        let (mut s, mut a) = start();
        a.mix(&mut [0.; 1600], 0);
        s.update(300_000_000_000, &[]);
        assert_eq!(s.snapshot().song_sample, 800);
    }
    #[test]
    fn live_anchor_and_recording_preserve_input_between_video_ticks() {
        let (mut s, mut a) = Session::new(Content::demo(), &[], 42, None, false).unwrap();
        s.record(42);
        let start = Input::new(0, Action::Confirm, true);
        s.update(0, &[start, start]);
        let at = samples_to_ns(96000 + 1439) + 1;
        for i in 0..125 {
            let t = samples_to_ns(i * 800);
            a.mix(&mut [0.; 1600], t);
            let end = samples_to_ns((i + 1) * 800);
            let hit = Input::new(at, Action::Lane0, true);
            s.update(
                end,
                if t < at && at <= end {
                    core::slice::from_ref(&hit)
                } else {
                    &[]
                },
            );
        }
        assert_eq!(s.snapshot().perfect, 1);
        let trace = s.take_recording().unwrap();
        assert_eq!(trace.events[2].sample, 97439);
        let end = trace.duration;
        let (mut replay, _) = Session::new(Content::demo(), &[], 42, Some(trace), false).unwrap();
        assert_eq!(replay.advance_script(end), Flow::Present);
        assert_eq!(replay.snapshot(), s.snapshot());
    }
}
