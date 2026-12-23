//! Pure sample-domain game rules, independent of rendering and device availability.
use crate::chart::*;
use alloc::{format, string::String, vec, vec::Vec};
use engine::time::SAMPLES_PER_TICK;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Judgment {
    #[default]
    Pending,
    Perfect,
    Good,
    Miss,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Save {
    pub version: u32,
    pub chart_id: u64,
    pub best: u32,
}
impl Save {
    pub fn for_chart(chart_id: u64) -> Self {
        Self {
            version: 1,
            chart_id,
            best: 0,
        }
    }
    pub fn load(data: &[u8], chart_id: u64) -> Self {
        serde_json::from_slice::<Self>(data)
            .ok()
            .filter(|s| s.version == 1 && s.chart_id == chart_id)
            .unwrap_or_else(|| Self::for_chart(chart_id))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Snapshot {
    pub screen: Screen,
    pub sample: u64,
    pub tick: u64,
    pub song_sample: u64,
    pub score: u32,
    pub combo: u32,
    pub max_combo: u32,
    pub perfect: u32,
    pub good: u32,
    pub miss: u32,
    pub best: u32,
    pub wall: bool,
    pub render: Render,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub sample: u64,
    pub tick: u64,
    pub field: &'static str,
    pub expected: String,
    pub actual: String,
}
impl Snapshot {
    pub fn check(self, expected: Check) -> Result<(), Failure> {
        macro_rules! compare {
            ($($field:ident),+) => {
                $(if let Some(value)=expected.$field{
                    if self.$field!=value{return Err(Failure{sample:self.sample,tick:self.tick,field:stringify!($field),expected:format!("{:?}",value),actual:format!("{:?}",self.$field)})}
                })+
            };
        }
        compare!(
            screen,
            score,
            combo,
            max_combo,
            render,
            perfect,
            good,
            miss,
            best,
            song_sample,
            wall
        );
        Ok(())
    }
}

pub struct Simulation {
    pub(crate) chart: Chart,
    pub(crate) state: Snapshot,
    pub(crate) notes: Vec<Judgment>,
    pub(crate) hit_flash: [Option<u64>; 4],
    pub(crate) recent: Option<(Judgment, u64)>,
    pub(crate) save: Save,
    pub(crate) dirty: bool,
    pub(crate) quit: bool,
    first_pending: usize,
    offset: i32,
    auto_paused: bool,
}
impl Simulation {
    pub fn new(config: &Config, chart: Chart, save: Save) -> Result<Self, &'static str> {
        chart.validate()?;
        config.validate()?;
        let state = Snapshot {
            screen: Screen::Title,
            sample: 0,
            tick: 0,
            song_sample: 0,
            score: 0,
            combo: 0,
            max_combo: 0,
            perfect: 0,
            good: 0,
            miss: 0,
            best: save.best,
            wall: false,
            render: config.render,
        };
        Ok(Self {
            notes: vec![Judgment::Pending; chart.notes.len()],
            chart,
            state,
            save,
            hit_flash: [None; 4],
            recent: None,
            first_pending: 0,
            offset: config.offset_samples,
            auto_paused: false,
            dirty: false,
            quit: false,
        })
    }
    pub fn snapshot(&self) -> Snapshot {
        self.state
    }
    pub fn chart(&self) -> &Chart {
        &self.chart
    }
    pub fn save(&self) -> Save {
        self.save
    }
    pub fn judgments(&self) -> &[Judgment] {
        &self.notes
    }
    fn restart(&mut self) {
        self.notes.fill(Judgment::Pending);
        self.first_pending = 0;
        self.hit_flash = [None; 4];
        self.recent = None;
        self.auto_paused = false;
        self.state = Snapshot {
            screen: Screen::Playing,
            song_sample: 0,
            score: 0,
            combo: 0,
            max_combo: 0,
            perfect: 0,
            good: 0,
            miss: 0,
            ..self.state
        };
    }
    fn adjusted(&self) -> u64 {
        self.state
            .song_sample
            .saturating_add_signed(self.offset as i64)
    }
    pub fn advance(&mut self, now: u64) {
        let dt = now.saturating_sub(self.state.sample);
        self.state.sample = self.state.sample.max(now);
        self.state.tick = self.state.sample / SAMPLES_PER_TICK;
        if self.state.screen != Screen::Playing {
            return;
        }
        self.state.song_sample = self
            .chart
            .duration
            .min(self.state.song_sample.saturating_add(dt));
        let t = self.adjusted();
        let finished = self.state.song_sample >= self.chart.duration;
        while self.first_pending < self.notes.len() {
            let i = self.first_pending;
            if self.notes[i] == Judgment::Pending {
                if !finished && self.chart.notes[i].0 + GOOD >= t {
                    break;
                }
                self.notes[i] = Judgment::Miss;
                self.state.miss += 1;
                self.state.combo = 0;
                self.recent = Some((Judgment::Miss, self.state.song_sample));
            }
            self.first_pending += 1;
        }
        if finished {
            self.state.screen = Screen::Results;
            if self.state.score > self.state.best {
                self.state.best = self.state.score;
                self.save.best = self.state.best;
                self.dirty = true;
            }
        }
    }
    fn hit(&mut self, lane: u8) -> Option<Judgment> {
        self.hit_flash[lane as usize] = Some(self.state.song_sample);
        let t = self.adjusted();
        let (error, i) = self
            .chart
            .notes
            .iter()
            .enumerate()
            .skip(self.first_pending)
            .take_while(|(_, n)| n.0 <= t + GOOD)
            .filter(|(i, n)| self.notes[*i] == Judgment::Pending && n.1 == lane)
            .map(|(i, n)| (n.0.abs_diff(t), i))
            .min()?;
        let result = if error <= PERFECT {
            self.state.score += 1000;
            self.state.perfect += 1;
            Judgment::Perfect
        } else if error <= GOOD {
            self.state.score += 500;
            self.state.good += 1;
            Judgment::Good
        } else {
            return None;
        };
        self.notes[i] = result;
        self.state.combo += 1;
        self.state.max_combo = self.state.max_combo.max(self.state.combo);
        self.recent = Some((result, self.state.song_sample));
        Some(result)
    }
    pub fn apply(&mut self, event: Event) -> Option<Judgment> {
        self.advance(event.sample);
        use Button::*;
        use Screen::*;
        match event.action {
            Quit => self.quit = true,
            ToggleWall => self.state.wall = !self.state.wall,
            ToggleStage => {
                #[cfg(feature = "3d")]
                {
                    self.state.render = match self.state.render {
                        Render::Flat => Render::Stage,
                        Render::Stage => Render::Flat,
                    };
                }
            }
            Suspend if self.state.screen == Playing => {
                self.auto_paused = true;
                self.state.screen = Paused;
            }
            Resume if self.auto_paused => {
                self.auto_paused = false;
                self.state.screen = Playing;
            }
            Pause | Confirm if self.state.screen == Paused && !self.auto_paused => {
                self.state.screen = Playing
            }
            Pause if self.state.screen == Playing => self.state.screen = Paused,
            Confirm => match self.state.screen {
                Title | Results => self.state.screen = Select,
                Select => self.restart(),
                _ => {}
            },
            Back => {
                self.auto_paused = false;
                match self.state.screen {
                    Title => self.quit = true,
                    Select => self.state.screen = Title,
                    _ => self.state.screen = Select,
                }
            }
            button if self.state.screen == Playing => return self.hit(button.lane()?),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn playing() -> Simulation {
        let mut s = Simulation::new(&Config::default(), Chart::demo(), Save::for_chart(1)).unwrap();
        for _ in 0..2 {
            s.apply(Event {
                sample: 0,
                action: Button::Confirm,
            });
        }
        s
    }
    #[test]
    fn exact_boundaries() {
        for (delay, grade) in [
            (0, Some(Judgment::Perfect)),
            (PERFECT, Some(Judgment::Perfect)),
            (PERFECT + 1, Some(Judgment::Good)),
            (GOOD, Some(Judgment::Good)),
            (GOOD + 1, None),
        ] {
            let mut s = playing();
            assert_eq!(
                s.apply(Event {
                    sample: 96000 + delay,
                    action: Button::Lane0
                }),
                grade
            );
            assert_eq!(
                s.apply(Event {
                    sample: 96000 + delay,
                    action: Button::Lane0
                }),
                None
            );
        }
    }
    #[test]
    fn suspend_preserves_user_pause() {
        let mut s = playing();
        for action in [Button::Pause, Button::Suspend, Button::Resume] {
            s.apply(Event {
                sample: 123,
                action,
            });
        }
        s.advance(48000);
        assert_eq!(s.state.song_sample, 123);
        assert_eq!(s.state.screen, Screen::Paused);
        s.apply(Event {
            sample: 48000,
            action: Button::Pause,
        });
        s.apply(Event {
            sample: 49000,
            action: Button::Suspend,
        });
        s.apply(Event {
            sample: 70000,
            action: Button::Resume,
        });
        s.advance(71000);
        assert_eq!(s.state.song_sample, 2123);
    }
    #[test]
    fn result_and_restart() {
        let mut s = playing();
        s.apply(Event {
            sample: 96000,
            action: Button::Lane0,
        });
        s.advance(s.chart.duration);
        assert_eq!(s.state.miss, s.notes.len() as u32 - 1);
        assert_eq!(s.state.best, 1000);
        for _ in 0..2 {
            s.apply(Event {
                sample: s.state.sample,
                action: Button::Confirm,
            });
        }
        assert_eq!(
            (s.state.score, s.state.best, s.state.song_sample),
            (0, 1000, 0)
        );
    }
}
