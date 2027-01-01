use crate::{art::*, Judgment, Render, Screen, Simulation, RATE};
use alloc::string::String;
#[cfg(feature = "3d")]
use engine::memory::MIB;
use engine::memory::{Budget, Cache, MemorySample, Pressure};
#[cfg(feature = "3d")]
use engine::scene::{EngineScene, Stage, StageQuality};
use engine::{
    graphics::{alpha, fit_text, rgb, text_width, texture_key, Canvas, DrawList, Rect, Texture},
    host::Picture,
    progress::RenderResolution,
};

// HUD labels interpolate bounded game counters and short button names.
macro_rules! hud {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let mut label=engine::graphics::TextBuffer::<128>::default();
        write!(&mut label,$($arg)*).expect("HUD counter text fits 128 bytes");
        label
    }}
}
const KEYS: [&str; 4] = if cfg!(target_os = "none") {
    ["<", "UP", "X", "A"]
} else {
    ["D", "F", "J", "K"]
};
const START: &str = if cfg!(target_os = "none") {
    "+ START"
} else {
    "RETURN"
};
const MODE: &str = if cfg!(target_os = "none") {
    "ZR"
} else {
    "TAB"
};
const WALL: &str = if cfg!(target_os = "none") { "ZL" } else { "W" };
const PAUSE: &str = if cfg!(target_os = "none") {
    "-"
} else {
    "SPACE"
};
const BACK: &str = if cfg!(target_os = "none") { "B" } else { "ESC" };
const LANE: [u32; 4] = [TEAL, rgb(0xff637d), rgb(0xff637d), TEAL];
const MUTED: u32 = rgb(0xb1aacd);
const BOARD: u32 = rgb(0x12112b);

pub(crate) enum RenderSettings {
    Hidden,
    Available,
    Editing {
        preset: RenderResolution,
        write_failed: bool,
    },
}

// Only inactive resources participate in eviction. Commands never retain borrowed
// textures from a previous frame, so scene transitions are safe eviction points.
enum Inactive {
    Sky(Canvas),
    #[cfg(feature = "3d")]
    Stage(alloc::boxed::Box<Stage>),
}
pub(crate) struct View<'a> {
    cache: Cache<Inactive>,
    budget: Budget,
    pressure: Pressure,
    required: usize,
    next_poll: u64,
    over_limit: bool,
    frame: Canvas,
    sky: Option<Canvas>,
    background: Option<Texture<'a>>,
    video: Option<engine::video::Video>,
    graph: Option<engine::framegraph::FrameGraph>,
    car: Canvas,
    /// Identities of the still images, so a GPU host uploads each once.
    car_key: u64,
    sky_key: u64,
    seed: u64,
    title: String,
    show: bool,
    #[cfg(feature = "3d")]
    stage: Option<Stage>,
    #[cfg(feature = "3d")]
    packet: EngineScene,
    #[cfg(feature = "3d")]
    visual: crate::content::Visual<'a>,
    #[cfg(feature = "3d")]
    animation: crate::Animation,
}
impl<'a> View<'a> {
    pub fn new(
        title: String,
        seed: u64,
        limit: usize,
        required: usize,
        background: Option<Texture<'a>>,
        _visual: crate::content::Visual<'a>,
        _animation: crate::Animation,
    ) -> Self {
        let budget = Budget::new(limit);
        let mut frame = Canvas::scaled(W as u32, H as u32, 2).unwrap();
        // The Switch and macOS hosts draw the commands on the GPU.
        frame.set_deferred(engine::host::GPU_QUADS);
        Self {
            cache: Cache::new(budget.cache.min(budget.usable().saturating_sub(required))),
            budget,
            pressure: Pressure::Normal,
            required,
            next_poll: 0,
            over_limit: false,
            frame,
            sky: None,
            background: background.map(|image| image.keyed(texture_key(), 0)),
            video: None,
            graph: None,
            car: coupe(),
            car_key: texture_key(),
            sky_key: texture_key(),
            seed,
            title,
            show: true,
            #[cfg(feature = "3d")]
            stage: None,
            #[cfg(feature = "3d")]
            packet: EngineScene::default(),
            #[cfg(feature = "3d")]
            visual: _visual,
            #[cfg(feature = "3d")]
            animation: _animation,
        }
    }
    pub fn cache_stats(&self) -> (usize, usize, u64) {
        (
            self.cache.used(),
            self.cache.limit(),
            self.cache.evictions(),
        )
    }
    #[cfg(target_os = "none")]
    pub fn capture_fits(&self, picture: &engine::host::Picture<'_>) -> bool {
        let bytes = engine::diagnostics::FrameCapture::estimated_peak(picture);
        MemorySample::current()
            .is_some_and(|m| bytes <= m.available && self.budget.fits(m.footprint, bytes))
    }
    pub fn memory(&mut self, sample: MemorySample) {
        self.pressure = sample.pressure(&self.budget);
        let occupied = sample
            .footprint
            .saturating_sub(self.cache.used())
            .max(self.required);
        let cap = self
            .budget
            .update(occupied, sample.available, self.pressure);
        self.cache.resize(cap);
        self.over_limit = occupied > self.budget.limit;
    }
    pub fn poll(&mut self, t: u64) -> bool {
        if t >= self.next_poll {
            self.next_poll = t.saturating_add(RATE);
            if let Some(sample) = MemorySample::current() {
                self.memory(sample);
            }
        }
        self.over_limit
    }
    pub fn picture(&self) -> Picture<'_> {
        Picture {
            overlay: self.show.then(|| self.frame.texture()),
            quads: self.frame.quads(),
            #[cfg(feature = "3d")]
            surface: self.stage.as_ref().map(Stage::surface_maps),
            #[cfg(feature = "3d")]
            environment: self.stage.as_ref().and_then(Stage::environment),
            #[cfg(feature = "3d")]
            world: self
                .stage
                .as_ref()
                .map(|stage| (&self.packet, stage.vertices())),
            #[cfg(feature = "3d")]
            effects: &[],
            #[cfg(feature = "3d")]
            fixed: None,
        }
    }
    pub fn bytes(&self) -> usize {
        let size = self.cache.used()
            + self.frame.resident_bytes()
            + self.sky.as_ref().map_or(0, Canvas::resident_bytes)
            + self.car.resident_bytes();
        #[cfg(feature = "3d")]
        let size = size
            + self.visual.prepared_bytes()
            + self.stage.as_ref().map_or(0, Stage::resident_bytes);
        size
    }
    pub fn detail(&self, d: &mut engine::diagnostics::Detail) {
        d.view_bytes = self.bytes() as u64;
        d.cache_bytes = self.cache.used() as u64;
        d.cache_limit = self.cache.limit() as u64;
        d.evictions = self.cache.evictions();
        #[cfg(feature = "3d")]
        if let Some(stage) = &self.stage {
            d.scene_bytes = stage.resident_bytes() as u64;
            d.vertex_bytes = size_of_val(stage.vertices()) as u64;
            d.map_bytes = stage.surface_maps().resident_bytes() as u64;
            d.environment_bytes = stage.environment().map_or(0, |v| v.resident_bytes()) as u64;
            d.model_bytes = stage
                .model()
                .map_or(0, |v| v.resident_bytes() + v.model().resident_bytes())
                as u64;
        }
    }
    /// Play a file behind the notes. Keeps the still picture if it cannot open.
    pub fn set_video(&mut self, path: &core::ffi::CStr) -> bool {
        self.video = engine::video::Video::open(path, self.frame.width(), self.frame.height());
        self.video.is_some()
    }
    pub fn set_frame_graph(&mut self, enabled: bool) {
        self.graph = enabled.then(Default::default);
    }
    /// Call once per presented frame.
    pub fn record_frame(&mut self, now_ns: u64) {
        if let Some(graph) = &mut self.graph {
            graph.push(now_ns);
        }
    }
    pub fn draw(
        &mut self,
        sim: &Simulation,
        hide_ui: bool,
        settings: RenderSettings,
        mut detail: Option<&mut engine::diagnostics::Detail>,
    ) {
        use engine::diagnostics::Timer;
        let scene_timer = Timer::start(detail.is_some());
        let s = sim.state;
        let stage = s.render == Render::Stage;
        let time = if matches!(s.screen, Screen::Playing | Screen::Paused) {
            s.song_sample
        } else {
            s.sample
        };
        if stage {
            if let Some(sky) = self.sky.take() {
                let n = sky.resident_bytes();
                let _ = self.cache.insert(1, Inactive::Sky(sky), n, false);
            }
        }
        #[cfg(feature = "3d")]
        if stage {
            let stage = self.stage.get_or_insert_with(|| {
                if let Some(Inactive::Stage(previous)) = self.cache.remove(2) {
                    return *previous;
                }
                self.visual.stage(&self.animation).expect(
                    "immutable assets and playback settings validated before creating a session",
                )
            });
            let quality = if self.pressure != Pressure::Normal || self.budget.limit < 384 * MIB {
                StageQuality::Low
            } else if !cfg!(target_os = "none") && self.cache.limit() >= 256 * MIB {
                StageQuality::High
            } else {
                StageQuality::Standard
            };
            stage.set_quality(quality);
            let beat = sim.chart.beat();
            self.packet = stage.frame(
                time as f32 / RATE as f32,
                (time % beat) as f32 / beat as f32,
                W as f32 / H as f32,
                s.wall,
            );
        } else if let Some(old) = self.stage.take() {
            let bytes = old.resident_bytes();
            let _ = self.cache.insert(
                2,
                Inactive::Stage(alloc::boxed::Box::new(old)),
                bytes,
                false,
            );
        }
        if let Some(d) = detail.as_mut() {
            d.scene_ns = scene_timer.elapsed_ns();
        }
        let ui_timer = Timer::start(detail.is_some());
        self.show = !(stage && hide_ui);
        if !self.show {
            return;
        }
        self.frame.clear(0);
        // The background animation follows the song, so pause and restart need
        // no separate handling. The 3D stage is its own background.
        let playing = matches!(s.screen, Screen::Playing | Screen::Paused);
        let mut animated = false;
        if let Some(video) = self.video.as_mut().filter(|_| !stage && !playing) {
            // Have the opening frame decoded before the song starts.
            let _ = video.frame_at(0);
        }
        if !stage && playing {
            if let Some(video) = &mut self.video {
                let time_ns =
                    u64::try_from(u128::from(s.song_sample) * 1_000_000_000 / u128::from(RATE))
                        .unwrap_or(u64::MAX);
                animated = video.frame_at(time_ns).is_some();
            }
        }
        let footage = self.video.as_ref().filter(|_| animated);
        // SAFETY: the pixels belong to the video, which changes them only in the
        // next draw, after the host has consumed this frame.
        let footage = footage
            .and_then(engine::video::Video::texture)
            .map(|texture| unsafe { texture.retained() });
        let sky = (!stage && !animated && self.background.is_none()).then(|| {
            let sky = self.sky.get_or_insert_with(|| match self.cache.remove(1) {
                Some(Inactive::Sky(previous)) => previous,
                _ => city(self.seed),
            });
            sky.texture().keyed(self.sky_key, 0)
        });
        let car = self.car.texture().keyed(self.car_key, 0);
        let graph = self.graph.as_ref();
        let video_stats = self.video.as_ref().map(|video| video.stats());
        let commands = self.frame.paint(|d| {
            if let Some(base) = footage.or(sky) {
                d.image(base, Rect::new(0, 0, W, H));
            }
            if animated {
                // Keep notes readable over bright footage.
                d.fill(0, 0, W, H, alpha(INK, 110));
            } else if !stage {
                if let Some(source) = self.background {
                    d.image(source, Rect::new(0, 0, W, H))
                } else {
                    animate(d, car, time)
                }
            }
            if hide_ui {
                return;
            }
            match s.screen {
                Screen::Title => title(d, &self.title, stage, s.sample, s.best),
                Screen::Select => select(d, sim),
                Screen::Playing | Screen::Paused => highway(d, sim, stage),
                Screen::Results => results(d, sim),
            }
            if let RenderSettings::Editing {
                preset,
                write_failed,
            } = settings
            {
                render_settings(d, preset, write_failed);
            } else if s.screen == Screen::Paused {
                d.fill(0, 0, W, H, alpha(INK, 205));
                centered(d, 320, 143, 5, "PAUSED", CREAM);
                centered(
                    d,
                    320,
                    201,
                    2,
                    &hud!("{PAUSE}  RESUME     {BACK}  LEAVE"),
                    TEAL,
                );
                if matches!(settings, RenderSettings::Available) {
                    centered(d, 320, 231, 2, "K / Y   SETTINGS", CREAM);
                }
            } else if s.screen == Screen::Title && matches!(settings, RenderSettings::Available) {
                d.text(40, 303, 2, "K / Y   SETTINGS", TEAL);
            }
            if let Some(graph) = graph {
                graph.draw(d, (W - engine::framegraph::WIDTH) / 2, 0, video_stats);
            }
        });
        if let Some(d) = detail {
            d.ui_ns = ui_timer.elapsed_ns();
            d.ui_commands = commands as u64;
        }
    }
}
fn centered(d: &mut DrawList<'_, '_>, x: i32, y: i32, size: i32, text: &str, c: u32) {
    d.text(x - text_width(text, size) / 2, y, size, text, c);
}
fn render_settings(d: &mut DrawList<'_, '_>, preset: RenderResolution, write_failed: bool) {
    let (width, height) = preset.dimensions();
    d.fill(0, 0, W, H, alpha(INK, 225));
    d.fill(60, 70, 520, 220, BOARD);
    centered(d, 320, 97, 4, "SETTINGS", CREAM);
    centered(d, 320, 143, 2, "RENDER RESOLUTION", TEAL);
    centered(d, 320, 171, 3, &hud!("<  {width} X {height}  >"), GOLD);
    centered(d, 320, 212, 2, "D / X  LOWER      K / Y  HIGHER", CREAM);
    centered(
        d,
        320,
        237,
        2,
        "RETURN / START  APPLY    ESC / VIEW  BACK",
        CREAM,
    );
    if write_failed {
        centered(d, 320, 266, 2, "COULD NOT SAVE SETTINGS", PINK);
    }
}
fn animate<'a>(d: &mut DrawList<'_, 'a>, sprite: Texture<'a>, time: u64) {
    let tick = (time / 800) as i32;
    for i in 0..15 {
        let x = 365 + (i * 61 + tick / 2) % 172;
        let y = 236 + (i * 113) % 53;
        d.fill(x, y, 6 + i % 17, 1, alpha(GOLD, 115));
    }
    let x = 393 + (libm::sinf(tick as f32 * 0.018) * 20.) as i32;
    for i in 0..6 {
        let length = 25 + (i * 13 + tick * 5) % 65;
        d.fill(
            x - length,
            288 + i * 2,
            length,
            1,
            alpha(if i % 2 == 0 { PINK } else { GOLD }, 165),
        );
    }
    d.image(sprite, Rect::new(x, 263 + (tick / 13) % 2, 134, 46));
    for i in 0..10 {
        d.fill(i * 70 - (tick * 6) % 70, 320, 38, 2, rgb(0x957398));
    }
}
fn tag(d: &mut DrawList<'_, '_>, x: i32, y: i32, label: &str, color: u32) {
    d.fill(x, y, 5, 7, color);
    d.fill(x + 7, y, 2, 7, color);
    d.text(x + 15, y, 1, label, color);
}
fn prompt(d: &mut DrawList<'_, '_>, x: i32, y: i32, t: u64, label: &str) {
    let w = text_width(label, 2) + 42;
    d.fill(x + 3, y + 4, w, 27, INK);
    d.fill(x, y, w, 27, GOLD);
    d.text(x + 10, y + 7, 2, label, INK);
    d.text(x + w - 23 + ((t / 9000) % 2) as i32 * 2, y + 7, 2, ">", INK);
}
fn title(d: &mut DrawList<'_, '_>, title: &str, stage: bool, t: u64, best: u32) {
    if stage {
        d.fill(21, 46, 299, 234, alpha(INK, 160));
    }
    tag(d, 39, 62, "RHYTHM  /  01", TEAL);
    let mut parts = title.splitn(2, ' ');
    let top = parts.next().unwrap_or("");
    let bottom = parts.next().unwrap_or("");
    for (line, y, c) in [(top, 88, CREAM), (bottom, 154, PINK)] {
        let size = (3..=9)
            .rev()
            .find(|&s| text_width(line, s) <= 270)
            .unwrap_or(3);
        let line = fit_text(line, size, 270);
        d.text(43, y + 5, size, line, INK);
        d.text(
            40,
            y + 3,
            size,
            line,
            if y == 88 {
                rgb(0x886dbd)
            } else {
                rgb(0x81215b)
            },
        );
        d.text(39, y, size, line, c);
    }
    prompt(d, 39, 238, t, &hud!("PLAY  {START}"));
    if best > 0 {
        d.text(40, 278, 1, &hud!("PERSONAL BEST   {best:07}"), CREAM);
    }
    footer(d, stage, false);
}
fn footer(d: &mut DrawList<'_, '_>, stage: bool, wall: bool) {
    d.fill(0, 333, W, 27, alpha(INK, 220));
    d.text(
        23,
        343,
        1,
        &hud!(
            "{}   {}   {}   {}    /    LANES",
            KEYS[0],
            KEYS[1],
            KEYS[2],
            KEYS[3]
        ),
        CREAM,
    );
    if cfg!(feature = "3d") {
        centered(
            d,
            320,
            343,
            1,
            &hud!("{MODE}   /   {} VIEW", if stage { "2D" } else { "3D" }),
            TEAL,
        );
    }
    let help = if stage {
        hud!("{WALL}   /   WALL {}", if wall { "ON" } else { "OFF" })
    } else {
        hud!("{PAUSE}   /   PAUSE")
    };
    d.text(W - 23 - text_width(&help, 1), 343, 1, &help, MUTED);
}
fn select(d: &mut DrawList<'_, '_>, sim: &Simulation) {
    let s = sim.state;
    d.fill(28, 38, 336, 255, alpha(INK, 235));
    d.fill(28, 38, 5, 255, TEAL);
    tag(d, 51, 59, "SELECT TRACK", CREAM);
    let size = if text_width(&sim.chart.name, 4) > 288 {
        2
    } else {
        4
    };
    d.text(50, 86, size, fit_text(&sim.chart.name, size, 288), GOLD);
    d.text(51, 125, 2, fit_text(&sim.chart.artist, 2, 280), MUTED);
    let sec = sim.chart.duration / RATE;
    d.text(
        51,
        162,
        1,
        &hud!(
            "{} BPM   /   {}:{:02}   /   {} NOTES",
            sim.chart.bpm,
            sec / 60,
            sec % 60,
            sim.chart.notes.len()
        ),
        CREAM,
    );
    d.text(51, 185, 1, &hud!("BEST   {:07}", s.best), TEAL);
    prompt(d, 51, 225, s.sample, &hud!("START  {START}"));
    d.text(51, 269, 1, &hud!("{BACK}  BACK"), MUTED);
    footer(d, s.render == Render::Stage, s.wall);
}
fn highway(d: &mut DrawList<'_, '_>, sim: &Simulation, stage: bool) {
    let s = sim.state;
    let t = s.song_sample;
    let left = 200;
    let top = if stage { 158 } else { 35 };
    let target = 286;
    let lookahead = 64800u64;
    let y_at = |sample: u64| {
        target - ((sample as i64 - t as i64) * (target - top) as i64 / lookahead as i64) as i32
    };
    d.fill(0, 0, W, 28, alpha(INK, 226));
    d.fill(0, 28, W, 3, alpha(INK, 200));
    d.fill(0, 28, ((W as u64 * t) / sim.chart.duration) as i32, 3, TEAL);
    tag(d, 17, 10, fit_text(&sim.chart.name, 1, 232), CREAM);
    centered(
        d,
        320,
        10,
        1,
        &hud!(
            "{:02}:{:02} / {:02}:{:02}",
            t / RATE / 60,
            t / RATE % 60,
            sim.chart.duration / RATE / 60,
            sim.chart.duration / RATE % 60
        ),
        MUTED,
    );
    d.text(508, 10, 1, &hud!("BEST  {:07}", s.best), GOLD);
    d.fill(
        left - 4,
        top,
        248,
        327 - top,
        alpha(BOARD, if stage { 186 } else { 227 }),
    );
    d.fill(left - 4, top, 2, 327 - top, TEAL);
    d.fill(left + 242, top, 2, 327 - top, TEAL);
    for (i, &color) in LANE.iter().enumerate() {
        let x = left + i as i32 * 60;
        d.fill(x, top, 59, target - top, alpha(color, 13));
        if let Some(delta) = sim.hit_flash[i]
            .map(|hit| t.saturating_sub(hit))
            .filter(|delta| *delta < 7200)
        {
            d.fill(
                x,
                top,
                59,
                target - top,
                alpha(color, (112 - 112 * delta / 7200) as u8),
            );
        }
        d.fill(x, target + 9, 59, 28, alpha(color, 58));
        centered(d, x + 29, target + 16, 2, KEYS[i], color);
    }
    d.clipped(Rect::new(left, top, 240, target - top + 9), |d| {
        let beat = sim.chart.beat();
        for k in t / beat..=(t + lookahead) / beat {
            d.fill(
                left,
                y_at(k * beat),
                240,
                1,
                alpha(CREAM, if k % 4 == 0 { 103 } else { 45 }),
            );
        }
        let from = sim.chart.notes.partition_point(|n| n.0 + 4800 < t);
        for (i, &(when, lane)) in sim
            .chart
            .notes
            .iter()
            .enumerate()
            .skip(from)
            .take_while(|(_, n)| n.0 <= t + lookahead)
        {
            if sim.notes[i] != Judgment::Pending {
                continue;
            }
            let x = left + lane as i32 * 60 + 4;
            let y = y_at(when);
            let c = LANE[lane as usize];
            d.fill(x, y - 5, 51, 12, INK);
            d.fill(x, y - 5, 51, 9, c);
            d.fill(x + 2, y - 4, 47, 2, CREAM);
            d.fill(x + 20, y + 1, 11, 2, alpha(INK, 100));
        }
    });
    d.fill(left - 6, target + 5, 252, 3, GOLD);
    d.fill(15, 47, 158, 58, alpha(INK, 208));
    tag(d, 25, 57, "SCORE", TEAL);
    d.text(25, 74, 3, &hud!("{:07}", s.score), CREAM);
    d.fill(467, 47, 158, 58, alpha(INK, 208));
    tag(d, 478, 57, "COMBO", GOLD);
    d.text(478, 74, 3, &hud!("{:03}", s.combo), CREAM);
    if let Some((grade, hit)) = sim.recent.filter(|(_, hit)| t.saturating_sub(*hit) < 16000) {
        let (text, c) = match grade {
            Judgment::Perfect => ("PERFECT", TEAL),
            Judgment::Good => ("GOOD", GOLD),
            _ => ("MISS", PINK),
        };
        let y = target - 50 - ((t - hit) / 1500) as i32;
        centered(d, 321, y + 2, 2, text, INK);
        centered(d, 320, y, 2, text, c);
    }
    footer(d, stage, s.wall);
}
fn results(d: &mut DrawList<'_, '_>, sim: &Simulation) {
    let s = sim.state;
    d.fill(0, 0, W, H, alpha(INK, 116));
    d.fill(132, 43, 376, 273, alpha(INK, 243));
    d.fill(132, 43, 376, 4, GOLD);
    centered(d, 320, 65, 2, "TRACK COMPLETE", TEAL);
    centered(d, 320, 98, 6, &hud!("{:07}", s.score), CREAM);
    for (i, (msg, num, color)) in [
        ("PERFECT", s.perfect, TEAL),
        ("GOOD", s.good, GOLD),
        ("MISS", s.miss, PINK),
    ]
    .iter()
    .enumerate()
    {
        let x = 211 + i as i32 * 109;
        centered(d, x, 164, 1, msg, *color);
        centered(d, x, 181, 3, &hud!("{num}"), CREAM);
    }
    centered(
        d,
        320,
        222,
        1,
        &hud!("MAX COMBO  {}     BEST  {:07}", s.max_combo, s.best),
        MUTED,
    );
    centered(d, 320, 269, 2, &hud!("{START}   SELECT TRACK"), GOLD);
}
