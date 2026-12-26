use alloc::{string::String, vec::Vec};
use engine::{audio::Profile, host::Action};
use serde::{Deserialize, Serialize};
pub const PERFECT: u64 = 1_440; // 30 ms
pub const GOOD: u64 = 4_800; // 100 ms
pub const RATE: u64 = 48_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Render {
    #[serde(rename = "2d")]
    Flat,
    #[serde(rename = "3d")]
    Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Audio {
    Basic,
    Spatial,
    Rhythm,
}
impl From<Audio> for Profile {
    fn from(value: Audio) -> Self {
        match value {
            Audio::Basic => Profile::Basic,
            Audio::Spatial => Profile::Spatial,
            Audio::Rhythm => Profile::Rhythm,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Display {
    pub hdr: engine::host::HdrMode,
    pub exposure_ev: f32,
    pub view: String,
}
impl Default for Display {
    fn default() -> Self {
        Self {
            hdr: engine::host::HdrMode::Auto,
            exposure_ev: 0.,
            view: "lit".into(),
        }
    }
}
impl Display {
    pub fn view_id(&self) -> Option<u32> {
        engine::host::DEBUG_VIEWS
            .iter()
            .position(|&name| self.view == name)
            .map(|i| i as u32)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Animation {
    pub clip: Option<String>,
    pub speed: f32,
    pub start_seconds: f32,
    pub repeat: String,
}
impl Default for Animation {
    fn default() -> Self {
        Self {
            clip: None,
            speed: 1.,
            start_seconds: 0.,
            repeat: "loop".into(),
        }
    }
}
impl Animation {
    #[cfg(feature = "3d")]
    pub fn player(
        &self,
        model: engine::scene::Model,
    ) -> Result<engine::scene::Animator, &'static str> {
        use engine::scene::Repeat;
        let mut player = model.into_player();
        player.set_speed(self.speed)?;
        player.set_repeat(match self.repeat.as_str() {
            "once" => Repeat::Once,
            "ping_pong" => Repeat::PingPong,
            _ => Repeat::Loop,
        });
        if let Some(name) = &self.clip {
            player.play(name)?;
        } else if !player.model().clips().is_empty() {
            player.play_index(0)?;
        }
        player.seek(self.start_seconds)?;
        Ok(player)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub title: String,
    pub render: Render,
    pub audio: Audio,
    pub budget_mib: u32,
    /// True when the desktop pack left the memory cap up to the running host.
    #[serde(default)]
    pub adaptive_budget: bool,
    pub offset_samples: i32,
    pub volume: f32,
    #[serde(default)]
    pub animation: Animation,
    #[serde(default)]
    pub display: Display,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            title: "Night Relay".into(),
            render: Render::Flat,
            audio: Audio::Rhythm,
            budget_mib: 2048,
            adaptive_budget: false,
            offset_samples: 0,
            volume: 0.75,
            animation: Animation::default(),
            display: Display::default(),
        }
    }
}
impl Config {
    pub(crate) fn resolve_budget(&mut self) {
        if self.adaptive_budget {
            use engine::memory::{Budget, MemorySample, MIB};
            // A desktop pack can also be opened on a freestanding host. Its
            // loader applies its own measured heap cap after this fallback.
            let physical = if cfg!(target_os = "none") {
                0
            } else {
                MemorySample::current().map_or(0, |sample| sample.physical)
            };
            self.budget_mib = (Budget::adaptive(physical).limit / MIB) as u32;
        }
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        let a = &self.animation;
        if !matches!(a.repeat.as_str(), "loop" | "once" | "ping_pong")
            || !(-128.0..=128.0).contains(&a.speed)
            || !(-86400.0..=86400.0).contains(&a.start_seconds)
            || a.clip.as_ref().is_some_and(|x| x.is_empty())
        {
            return Err("invalid clip or animation playback settings");
        }
        if !(-16.0..=16.0).contains(&self.display.exposure_ev) || self.display.view_id().is_none() {
            return Err("invalid display view or exposure");
        }
        if self.audio == Audio::Spatial && !engine::audio::SPATIAL_AVAILABLE {
            return Err("this build excludes spatial DSP");
        }
        if self.version != 1 {
            return Err("unsupported engine config version");
        }
        if self.title.trim().is_empty()
            || self.title.len() > 96
            || self.title.chars().any(char::is_control)
        {
            return Err("title must be 1..96 bytes with no control characters");
        }
        if !(16..=65536).contains(&self.budget_mib) {
            return Err("budget_mib must be between 16 and 65536");
        }
        if !(-24000..=24000).contains(&self.offset_samples) {
            return Err("offset_samples must be within +/- 500 ms");
        }
        if !(0.0..=1.0).contains(&self.volume) {
            return Err("volume must be between 0 and 1");
        }
        #[cfg(not(feature = "3d"))]
        if self.render == Render::Stage {
            return Err("this build excludes 3D");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub version: u32,
    pub name: String,
    pub artist: String,
    pub bpm: u32,
    pub duration: u64,
    /// Absolute sample and lane, sorted by sample.
    pub notes: Vec<(u64, u8)>,
}
impl Chart {
    pub fn demo() -> Self {
        serde_json::from_slice(include_bytes!(
            "../../../examples/night-relay/assets/chart.json"
        ))
        .expect("bundled chart")
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1 {
            return Err("unsupported chart version");
        }
        if self.name.trim().is_empty()
            || self.name.len() > 96
            || self.artist.len() > 96
            || self
                .name
                .chars()
                .chain(self.artist.chars())
                .any(char::is_control)
        {
            return Err("invalid chart name or artist");
        }
        if !(30..=300).contains(&self.bpm) {
            return Err("bpm must be between 30 and 300");
        }
        if !(RATE..=RATE * 60 * 30).contains(&self.duration) {
            return Err("duration must be 1s to 30min at 48 kHz");
        }
        if self.notes.is_empty() || self.notes.len() > 100_000 {
            return Err("chart needs 1..100000 notes");
        }
        let mut last = [None; 4];
        let mut prev = 0;
        for &(sample, lane) in &self.notes {
            if lane > 3 {
                return Err("note lane out of range");
            }
            if sample < prev || sample > self.duration - GOOD {
                return Err("note times must be sorted and leave a final hit window");
            }
            if last[lane as usize] == Some(sample) {
                return Err("duplicate note at the same lane and sample");
            }
            prev = sample;
            last[lane as usize] = Some(sample);
        }
        Ok(())
    }
    pub fn beat(&self) -> u64 {
        RATE * 60 / self.bpm as u64
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Lane0,
    Lane1,
    Lane2,
    Lane3,
    Confirm,
    Back,
    Pause,
    ToggleStage,
    Quit,
    Suspend,
    Resume,
    ToggleWall,
}
impl TryFrom<Action> for Button {
    type Error = ();
    fn try_from(a: Action) -> Result<Self, ()> {
        Ok(match a {
            Action::Lane0 => Self::Lane0,
            Action::Lane1 => Self::Lane1,
            Action::Lane2 => Self::Lane2,
            Action::Lane3 => Self::Lane3,
            Action::Confirm => Self::Confirm,
            Action::Back => Self::Back,
            Action::Pause => Self::Pause,
            Action::ToggleStage => Self::ToggleStage,
            Action::Quit => Self::Quit,
            Action::Suspend => Self::Suspend,
            Action::Resume => Self::Resume,
            Action::ToggleWall => Self::ToggleWall,
            _ => return Err(()),
        })
    }
}
impl Button {
    pub fn lane(self) -> Option<u8> {
        match self {
            Self::Lane0 => Some(0),
            Self::Lane1 => Some(1),
            Self::Lane2 => Some(2),
            Self::Lane3 => Some(3),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Screen {
    Title,
    Select,
    Playing,
    Paused,
    Results,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub sample: u64,
    pub action: Button,
}
#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub sample: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<Screen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combo: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_combo: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render: Option<Render>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub perfect: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub good: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub best: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub song_sample: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall: Option<bool>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingInfo {
    pub engine: String,
    pub music_id: u64,
    pub offset_samples: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replay {
    pub version: u32,
    pub seed: u64,
    pub duration: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<RecordingInfo>,
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub checks: Vec<Check>,
}
impl Replay {
    pub fn empty(duration: u64, seed: u64) -> Self {
        Self {
            version: 1,
            seed,
            duration,
            chart_id: None,
            source: None,
            events: Vec::new(),
            checks: Vec::new(),
        }
    }
    pub fn validate(&self, chart_id: u64) -> Result<(), &'static str> {
        if self.version != 1 {
            return Err("unsupported replay version");
        }
        if self.chart_id.is_some_and(|id| id != chart_id) {
            return Err("replay was recorded against a different chart");
        }
        if self.duration > RATE * 60 * 60 * 24 {
            return Err("replay exceeds 24 hours");
        }
        if self.events.iter().any(|e| e.sample > self.duration)
            || self.events.windows(2).any(|w| w[0].sample > w[1].sample)
        {
            return Err("replay events must be sorted and within duration");
        }
        if self.checks.iter().any(|e| e.sample > self.duration)
            || self.checks.windows(2).any(|w| w[0].sample > w[1].sample)
        {
            return Err("replay checks must be sorted and within duration");
        }
        Ok(())
    }
}

pub fn perfect(content: &crate::Content<'_>, seed: u64) -> Replay {
    let chart = &content.chart;
    let start = RATE / 2;
    let end = chart.duration + start;
    let mut replay = Replay::empty(end + RATE / 2, seed);
    replay.chart_id = Some(content.chart_id());
    replay.source = Some(content.recording_info());
    replay.events.extend([
        Event {
            sample: 0,
            action: Button::Confirm,
        },
        Event {
            sample: start,
            action: Button::Confirm,
        },
    ]);
    for &(sample, lane) in &chart.notes {
        let sample = sample.saturating_add_signed(-(content.config.offset_samples as i64));
        replay.events.push(Event {
            sample: start + sample,
            action: [Button::Lane0, Button::Lane1, Button::Lane2, Button::Lane3][lane as usize],
        });
    }
    let n = chart.notes.len() as u32;
    replay.checks.push(Check {
        sample: end,
        screen: Some(Screen::Results),
        score: Some(n * 1000),
        perfect: Some(n),
        miss: Some(0),
        ..Check::default()
    });
    replay
}
