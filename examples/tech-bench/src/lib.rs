//! Stress cases for the engine's game techniques, and two scenes that draw them.
extern crate alloc;

pub mod scenes;
pub mod suite;

/// Deterministic values for placing things.
pub struct Rand(pub u64);

impl Rand {
    pub fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as u32) as f32 * (1.0 / 16_777_216.0)
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}
