//! Fixed 60 Hz simulation with absolute sample time for sub-tick input.
pub const SAMPLE_RATE: u64 = 48_000;
pub const TICK_RATE: u64 = 60;
pub const SAMPLES_PER_TICK: u64 = SAMPLE_RATE / TICK_RATE;
pub fn samples_to_ns(sample: u64) -> u64 {
    ((sample as u128 * 1_000_000_000 / SAMPLE_RATE as u128).min(u64::MAX as u128)) as u64
}
pub fn ns_to_samples(ns: u64) -> u64 {
    ((ns as u128 * SAMPLE_RATE as u128 + 500_000_000) / 1_000_000_000) as u64
}
#[derive(Default, Clone, Copy, Debug)]
pub struct FixedClock {
    tick: u64,
    sample: u64,
}
impl FixedClock {
    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn sample(&self) -> u64 {
        self.sample
    }
    pub fn alpha(&self) -> f32 {
        (self.sample % SAMPLES_PER_TICK) as f32 / SAMPLES_PER_TICK as f32
    }
    pub fn advance(&mut self, sample: u64, mut step: impl FnMut(u64)) {
        self.sample = self.sample.max(sample);
        while self.tick < self.sample / SAMPLES_PER_TICK {
            self.tick += 1;
            step(self.tick);
        }
    }
}
/// The original stream, kept so existing art and replays do not change.
/// New code should use [`crate::random::Rng`], which has ranges without modulo bias.
#[derive(Clone)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    pub fn next_u32(&mut self) -> u32 {
        let mut s = self.0;
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        self.0 = s;
        (s >> 32) as u32
    }
    pub fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_frame_drift() {
        let mut clock = FixedClock::default();
        let mut steps = 0;
        for i in 0..60 * 60 * 10 + 1 {
            let s = i * 800;
            let t = ns_to_samples(samples_to_ns(s));
            assert_eq!(s, t);
            clock.advance(t, |_| steps += 1);
        }
        assert_eq!(steps, 36000);
        clock.advance(0, |_| panic!());
    }
}
