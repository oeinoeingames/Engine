mod ccd;
mod character;
mod dynamics;
mod gameplay;
mod joints;
mod legacy;
#[cfg(not(debug_assertions))]
mod performance;
mod queries;
mod traversal;
mod rolling;

use crate::{Quat, Vec3};

/// A seeded xorshift generator for repeatable scenarios.
pub(super) struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * ((self.next() >> 40) as f32 / (1u64 << 24) as f32)
    }

    pub fn vector(&mut self, extent: f32) -> Vec3 {
        Vec3(
            self.range(-extent, extent),
            self.range(-extent, extent),
            self.range(-extent, extent),
        )
    }

    pub fn rotation(&mut self) -> Quat {
        Quat::from_axis_angle(self.vector(1.0), self.range(-3.1, 3.1))
    }
}
