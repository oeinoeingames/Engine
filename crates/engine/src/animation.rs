//! Discrete timelines for sprite sheets, UI, scalar properties and gameplay
//! cues. All durations in one clip use the same integer clock chosen by the
//! game, e.g. 60 Hz ticks or audio samples. Sampling never allocates.
use crate::graphics::{Atlas, Rect};
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playback {
    Once,
    Loop,
    /// Forward and back, with each endpoint held only for its own duration.
    PingPong,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keyframe<T> {
    pub value: T,
    pub duration: u32,
    pub cue: Option<u32>,
}
impl<T> Keyframe<T> {
    pub const fn new(value: T, duration: u32) -> Self {
        Self {
            value,
            duration,
            cue: None,
        }
    }
    /// A game-defined event ID fired when playback enters this frame.
    pub const fn with_cue(mut self, id: u32) -> Self {
        self.cue = Some(id);
        self
    }
}
#[derive(Debug, Clone)]
pub struct Clip<T> {
    frames: Vec<Keyframe<T>>,
    starts: Vec<(u64, usize)>,
    cues: Vec<(u64, u32)>,
    mode: Playback,
    duration: u64,
}
#[derive(Debug, Clone, Copy)]
pub struct Sample<'a, T> {
    pub index: usize,
    pub value: &'a T,
    pub next: &'a T,
    pub elapsed: u32,
    pub duration: u32,
    pub finished: bool,
}
impl<T> Sample<'_, T> {
    pub fn phase(&self) -> f32 {
        self.elapsed as f32 / self.duration as f32
    }
}
impl Sample<'_, f32> {
    pub fn linear(&self) -> f32 {
        self.blend(self.phase())
    }
    pub fn smooth(&self) -> f32 {
        let u = self.phase();
        self.blend(u * u * (3. - 2. * u))
    }
    fn blend(&self, t: f32) -> f32 {
        *self.value * (1. - t) + *self.next * t
    }
}
impl<T> Clip<T> {
    pub fn new(frames: impl Into<Vec<Keyframe<T>>>, mode: Playback) -> Result<Self, &'static str> {
        let frames = frames.into();
        if frames.is_empty() {
            return Err("an animation needs a frame");
        }
        let n = frames.len();
        let mut starts = Vec::with_capacity(n);
        let mut cues = Vec::new();
        let mut duration = 0u64;
        let end = if mode == Playback::PingPong { n - 1 } else { 0 };
        for i in (0..n).chain((1..end).rev()) {
            let frame = &frames[i];
            if frame.duration == 0 {
                return Err("animation duration must be positive");
            }
            starts.push((duration, i));
            if let Some(id) = frame.cue {
                cues.push((duration, id))
            }
            duration = duration
                .checked_add(u64::from(frame.duration))
                .ok_or("animation duration overflow")?;
        }
        Ok(Self {
            frames,
            starts,
            cues,
            mode,
            duration,
        })
    }
    pub fn duration(&self) -> u64 {
        self.duration
    }
    pub fn frames(&self) -> &[Keyframe<T>] {
        &self.frames
    }
    pub fn at(&self, time: u64) -> Sample<'_, T> {
        let once = self.mode == Playback::Once;
        let t = if once {
            time.min(self.duration)
        } else {
            time % self.duration
        };
        let pos = self.starts.partition_point(|(s, _)| *s <= t) - 1;
        let (start, index) = self.starts[pos];
        let frame = &self.frames[index];
        let next = self
            .starts
            .get(pos + 1)
            .map_or(if once { index } else { 0 }, |e| e.1);
        Sample {
            index,
            value: &frame.value,
            next: &self.frames[next].value,
            elapsed: (t - start) as u32,
            duration: frame.duration,
            finished: once && time >= self.duration,
        }
    }
    /// Entered cues in the half-open interval (previous, now], including
    /// skipped frames and wraps. Use frames()[0].cue at initial play. Seeking
    /// backwards fires no cues. Iteration is lazy even for large time jumps.
    pub fn cues_between(&self, previous: u64, now: u64) -> impl Iterator<Item = (u64, u32)> + '_ {
        let mut cursor = previous;
        core::iter::from_fn(move || {
            if cursor >= now || self.cues.is_empty() {
                return None;
            }
            let looping = self.mode != Playback::Once;
            let offset = if looping {
                cursor % self.duration
            } else {
                cursor
            };
            let mut base = cursor - offset;
            let i = self.cues.partition_point(|(t, _)| *t <= offset);
            let &(when, id) = match self.cues.get(i) {
                Some(v) => v,
                None if looping => {
                    base = base.checked_add(self.duration)?;
                    &self.cues[0]
                }
                _ => return None,
            };
            cursor = base.checked_add(when)?;
            (cursor <= now).then_some((cursor, id))
        })
    }
}
pub type SpriteClip = Clip<u32>;
impl SpriteClip {
    /// Returns None for an out-of-range sprite cell, just like Atlas::cell.
    pub fn sprite(&self, atlas: Atlas<'_>, time: u64) -> Option<Rect> {
        atlas.cell(*self.at(time).value)
    }
}
/// An optional reusable clock for pausing, seeking and synchronizing clips.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Playhead {
    time: u64,
    paused: bool,
}
impl Playhead {
    pub fn time(&self) -> u64 {
        self.time
    }
    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn pause(&mut self) {
        self.paused = true
    }
    pub fn resume(&mut self) {
        self.paused = false
    }
    pub fn seek(&mut self, time: u64) {
        self.time = time
    }
    /// Returns the interval to pass to Clip::cues_between.
    pub fn advance(&mut self, delta: u64) -> (u64, u64) {
        let before = self.time;
        if !self.paused {
            self.time = self.time.saturating_add(delta)
        }
        (before, self.time)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::Texture;
    #[test]
    fn sprite_sheet_bounds_and_reverse_cues() {
        let c = SpriteClip::new(
            [
                Keyframe::new(0, 2).with_cue(1),
                Keyframe::new(3, 1).with_cue(4),
                Keyframe::new(1, 4),
                Keyframe::new(2, 1).with_cue(3),
            ],
            Playback::PingPong,
        )
        .unwrap();
        assert_eq!(c.duration(), 13);
        let frames: Vec<_> = (0..14).map(|t| *c.at(t).value).collect();
        assert_eq!(frames, [0, 0, 3, 1, 1, 1, 1, 2, 1, 1, 1, 1, 3, 0]);
        assert_eq!(
            c.cues_between(1, 15).collect::<Vec<_>>(),
            [(2, 4), (7, 3), (12, 4), (13, 1), (15, 4)]
        );
        let atlas = Atlas::new(Texture::new(4, 2, &[0; 32]).unwrap(), 2, 1).unwrap();
        assert_eq!(c.sprite(atlas, 2), Some(Rect::new(2, 1, 2, 1)));
        assert_eq!(c.cues_between(10, 3).count(), 0);
        assert_eq!(c.cues_between(u64::MAX - 1, u64::MAX).count(), 1);
    }
    #[test]
    fn once_holds_end_and_skips_no_cues() {
        let c = Clip::new(
            [Keyframe::new(0., 4), Keyframe::new(8., 3).with_cue(9)],
            Playback::Once,
        )
        .unwrap();
        assert_eq!(c.at(1).linear(), 2.);
        assert_eq!(c.at(1).smooth(), 1.25);
        assert_eq!(c.at(2).smooth(), 4.);
        assert!(!c.at(6).finished);
        assert!(c.at(7).finished);
        assert_eq!(c.at(u64::MAX).smooth(), 8.);
        assert_eq!(c.cues_between(0, u64::MAX).collect::<Vec<_>>(), [(4, 9)]);
        assert!(SpriteClip::new([], Playback::Loop).is_err());
        assert!(SpriteClip::new([Keyframe::new(0, 0)], Playback::Loop).is_err());
    }
    #[test]
    fn playhead_advances_only_when_playing() {
        let mut t = Playhead::default();
        assert_eq!(t.advance(4), (0, 4));
        t.pause();
        assert_eq!(t.advance(12), (4, 4));
        t.seek(17);
        t.resume();
        assert_eq!(t.advance(2), (17, 19));
        let c = Clip::new([Keyframe::new("A", 3).with_cue(7)], Playback::Loop).unwrap();
        assert_eq!(c.cues_between(3, 10).collect::<Vec<_>>(), [(6, 7), (9, 7)]);
        assert_eq!(c.at(100).value, &"A");
    }
}
